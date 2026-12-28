//! *Import heights*: the ground a height picture would make, seen on the stage before anything
//! is written, with the panel that says how high its black and white are and where it lies.
//! It holds the stage until it is imported or cancelled.

use std::sync::Arc;

use bevy::math::DVec3;
use bevy::tasks::futures::check_ready;
use engine::core::content::Content;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{MeterSize, Meters};
use engine::core::work::{WorkKind, WorkStep, WorkTask, off_frame};
use engine::systems::actor::ActorModel;
use engine::systems::area::{self, Area, AreaDef, Pictured};
use engine::systems::player;
use ui::egui::{self, Align, Color32, Layout, TextureHandle, TextureOptions, Ui, Vec2};
use ui::glyph::Mark;
use ui::input::NumberField;
use ui::{controls, form, ink, sheet, theme};

use super::camera::{AreaCanvas, OrbitCamera};
use super::heights::{
    self, HeightExtent, HeightNote, HeightPicture, HeightReview, HeightSettings, LaidHeights,
    metres,
};
use super::in_view::InTheWay;
use super::show::ShowTick;
use super::viewport::StandingActor;
use super::{AreaFrame, AreaSnapshot, SnapshotParts, area_fields, tools};
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::project::{PicturedScene, Project};

/// How far a level typed may lie from ground level.
const FARTHEST_LEVEL: f64 = 100_000.0;
/// How wide the picture shows on the panel, and how many of its pixels it shows across at most.
const THUMBNAIL: f32 = 112.0;
const THUMBNAIL_PIXELS: u32 = 224;
/// How far what stands over the stage keeps from its edges.
const EDGE: f32 = 12.0;
/// How wide the note about the slopes stands.
const NOTE_WIDTH: f32 = 264.0;

static LAYING: WorkKind = WorkKind::new("Laying a height picture", WorkStep::Refining);

/// An import under way on the stage of an area.
pub struct HeightImport {
    picture: Result<Arc<HeightPicture>, HeightNote>,
    thumbnail: Option<TextureHandle>,
    settings: HeightSettings,
    /// Where it was asked to lie about, or else about what the stage looks at.
    about: Option<Pos<Meters>>,
    /// Whether a picture lies somewhere yet, which the next one then lies at too.
    lies: bool,
    /// The ground as last worked out, which stands until the next one is.
    preview: Option<Preview>,
    working: Option<WorkTask<Preview>>,
    grabbed: Option<Grabbed>,
    person: Option<StoodPerson>,
    before: Before,
    /// Why the last *Import* was refused.
    refused: Option<String>,
    /// Once it is written, how many steps stood then: shown only until the load that reads it
    /// lands.
    written: Option<usize>,
}

/// What a preview was worked out for: the picture, how it is laid, and the snapshot of the area
/// it is laid on.
#[derive(Clone)]
struct LaidFor {
    picture: Arc<HeightPicture>,
    settings: HeightSettings,
    made: u64,
    /// The area as its files read.
    read: Arc<AreaDef>,
}

impl LaidFor {
    fn same(&self, other: &LaidFor) -> bool {
        Arc::ptr_eq(&self.picture, &other.picture)
            && self.settings == other.settings
            && self.made == other.made
            && Arc::ptr_eq(&self.read, &other.read)
    }
}

struct Preview {
    laid_for: LaidFor,
    /// What an import writes, or why it can't.
    heights: Result<LaidHeights, String>,
    review: HeightReview,
    /// The ground that changes.
    ground: Option<Rect<Meters>>,
    scene: Option<PicturedScene>,
    /// The view of the area standing on it, once shown.
    parts: Option<SnapshotParts>,
}

/// The piece held by the pointer: the height it was taken hold of at, and how far its first
/// pixel lies from there.
struct Grabbed {
    /// The area as it stood then. The camera rides on the ground it looks at, so over the ground
    /// the piece makes as it is dragged the piece would move the camera and the camera the piece.
    area: Arc<Area>,
    height: f64,
    offset: Offset<Meters>,
}

/// What the view was like before, for a cancel to leave it so.
struct Before {
    /// None until the stage first looks at the area: an import may begin while it is still read.
    camera: Option<OrbitCamera>,
    walk: bool,
}

/// Asks for a picture and holds the stage of the area at `bundle` with it, about `at` or else
/// what the stage looks at.
pub fn ask(editor: &mut Editor, bundle: &str, at: Option<Pos<Meters>>) {
    if let Some(picture) = heights::picked() {
        begin(editor, bundle, picture, at);
    }
}

pub fn begin(
    editor: &mut Editor,
    bundle: &str,
    picture: Result<HeightPicture, HeightNote>,
    at: Option<Pos<Meters>>,
) {
    editor.unselect_parts();
    let view = editor.views.area.ensure_view(bundle);
    view.select_mode();
    view.leave();
    view.yield_to_placed();
    let before = Before {
        camera: None,
        walk: view.show.contains(&ShowTick::Walk),
    };
    view.set_shown(ShowTick::Walk, true);
    let mut import = HeightImport {
        picture: Err(HeightNote::Outside),
        thumbnail: None,
        settings: HeightSettings::default(),
        about: at,
        lies: false,
        preview: None,
        working: None,
        grabbed: None,
        person: None,
        before,
        refused: None,
        written: None,
    };
    import.take(picture);
    view.height_import = Some(import);
}

/// Whether an import holds the stage of the view.
pub(crate) fn holds(editor: &Editor, view_key: &str) -> bool {
    let views = &editor.views.area.views;
    (views.get(view_key))
        .and_then(|view| view.height_import.as_ref())
        .is_some_and(|import| import.written.is_none())
}

/// The player's body on the stage for scale.
struct StoodPerson {
    at: Pos<Meters>,
    body: StandingActor,
    /// The camera it was last found to show to.
    shows_to: OrbitCamera,
}

/// Works out the ground as it is laid now, off the frame, and takes in what was worked out.
pub(super) fn advance(editor: &mut Editor, ctx: &egui::Context, view_key: &str) {
    let Some(import) = &editor.views.area.view(view_key).height_import else {
        return;
    };
    let bundle = editor.views.area.view(view_key).bundle.clone();
    if let Some(stood) = import.written {
        if !super::holds(editor, &bundle) {
            return;
        }
        let taken_back = steps_standing(editor) < stood;
        let view = editor.views.area.view_mut(view_key);
        if taken_back && let Some(import) = &mut view.height_import {
            import.written = None;
            view.set_shown(ShowTick::Walk, true);
        } else {
            view.height_import = None;
        }
        return;
    }
    let Some(base) = AreaSnapshot::as_loaded(editor, view_key) else {
        return;
    };
    let read = area_fields::read(editor, &bundle);
    let work = editor.work.clone();
    let view = editor.views.area.view_mut(view_key);
    let (fitted, camera) = (view.fitted, view.camera);
    let Some(import) = &mut view.height_import else {
        return;
    };
    if import.before.camera.is_none() {
        if !fitted {
            ctx.request_repaint();
            return;
        }
        import.before.camera = Some(camera);
    }
    import.lie_about(camera.target);
    if let Some(preview) = import.working.as_mut().and_then(check_ready) {
        import.working = None;
        let size = |preview: &Preview| preview.scene.as_ref().map(|laid| laid.picture.area.size);
        let stood = (import.preview.as_ref()).map_or(Some(base.area().size), size);
        let stands = size(&preview);
        if let Some(size) = stands.filter(|_| stands != stood) {
            view.camera = OrbitCamera::framing(size.bounds());
        }
        import.preview = Some(preview);
    }
    if import.working.is_some() {
        ctx.request_repaint();
        return;
    }
    let (Ok(picture), Some(read), Pictured::Area(id)) = (&import.picture, read, base.pictured)
    else {
        return;
    };
    let laid_for = LaidFor {
        picture: picture.clone(),
        settings: import.settings,
        made: base.made,
        read,
    };
    let stands = |preview: &Preview| preview.laid_for.same(&laid_for);
    if import.preview.as_ref().is_some_and(stands)
        || laid_for.settings.white.0 <= laid_for.settings.black.0
    {
        return;
    }
    import.working = Some(work.spawn(
        &LAYING,
        off_frame(move |off| {
            let LaidFor {
                picture,
                settings,
                read,
                ..
            } = &laid_for;
            let (content, reader) = (&base.content, &base.reader);
            let laid = (content.table::<AreaDef>().get(id))
                .and_then(|area| heights::laid(area, picture, settings, off))
                .and_then(|area| {
                    let keep = |path: &[&str]| base.flags.keep(path);
                    area::picture_of(content, &area, area::Kept::Only(&keep), off)
                });
            let stood = laid.as_ref().map(|laid| laid.area.whole(off));
            let review = HeightReview::of(read, (content, reader), picture, settings, (stood, off));
            Preview {
                review,
                heights: LaidHeights::of(read, picture, settings, off),
                ground: heights::ground_of(read, picture, settings),
                scene: laid.map(|laid| base.pictured_as(laid, off)),
                parts: None,
                laid_for,
            }
        }),
    ));
    ctx.request_repaint();
}

impl HeightImport {
    fn take(&mut self, picture: Result<HeightPicture, HeightNote>) {
        self.picture = picture.map(Arc::new);
        self.thumbnail = None;
        self.refused = None;
    }

    /// Lays the first picture about where it was asked to lie, or else about `looked_at`.
    fn lie_about(&mut self, looked_at: Pos<Meters>) {
        let (Ok(picture), false) = (&self.picture, self.lies) else {
            return;
        };
        let at = self.about.unwrap_or(looked_at);
        let (width, height) = picture.size();
        let half = |pixels: u32| f64::from(pixels - 1) * self.settings.metres_per_pixel.0 / 2.0;
        let corner = Pos::new(at.x - half(width), at.y - half(height));
        self.settings.at = crate::views::snap(corner, false);
        self.lies = true;
    }

    /// What the view of `base` shows while the ground is laid on it: none until it is worked out.
    pub(super) fn stands(
        &mut self,
        project: Option<&Project>,
        base: &AreaSnapshot,
    ) -> Option<SnapshotParts> {
        let preview = self.preview.as_mut()?;
        let scene = preview.scene.as_ref()?;
        let parts = (preview.parts).get_or_insert_with(|| base.standing_in(project, scene));
        Some(parts.clone())
    }
}

/// Puts the area back on the stage as it is, the view as it was before.
fn cancel(editor: &mut Editor, view_key: &str) {
    let view = editor.views.area.view_mut(view_key);
    if let Some(import) = view.height_import.take() {
        if let Some(camera) = import.before.camera {
            view.camera = camera;
        }
        view.set_shown(ShowTick::Walk, import.before.walk);
    }
}

fn write(editor: &mut Editor, view_key: &str) {
    let view = editor.views.area.view(view_key);
    let bundle = view.bundle.clone();
    let Some(import) = &view.height_import else {
        return;
    };
    let Some(preview) = &import.preview else {
        return;
    };
    let heights = preview.heights.clone();
    let written = heights.and_then(|laid| heights::import(editor, &bundle, laid));
    let stood = steps_standing(editor);
    let view = editor.views.area.view_mut(view_key);
    let Some(import) = &mut view.height_import else {
        return;
    };
    import.written = written.is_ok().then_some(stood);
    import.refused = written.err();
    if import.written.is_some() {
        import.working = None;
        let walk = import.before.walk;
        view.set_shown(ShowTick::Walk, walk);
    }
}

fn steps_standing(editor: &Editor) -> usize {
    (editor.project.as_ref()).map_or(0, |project| project.history.applied())
}

/// The panel in place of the area's: the picture, how it is laid, what stands there, and at its
/// foot what ends the import.
pub(super) fn panel(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let foot = egui::Panel::bottom("height import answers")
        .exact_size(FOOT)
        .show_separator_line(false)
        .frame(egui::Frame::NONE)
        .show(ui, |ui| answers(editor, ui, view_key));
    ui::panel::divide(ui, foot.response.rect, ui::panel::Edge::Top);
    let bundle = editor.views.area.view(view_key).bundle.clone();
    let area = area_fields::read(editor, &bundle);
    let mut choose = false;
    ui::panel::scrolled(ui, |ui| {
        let view = editor.views.area.view_mut(view_key);
        if let (Some(import), Some(area)) = (&mut view.height_import, &area) {
            choose = fields(ui, import, area);
        }
    });
    if choose && let Some(picture) = heights::picked() {
        let view = editor.views.area.view_mut(view_key);
        if let Some(import) = &mut view.height_import {
            import.take(picture);
        }
    }
}

/// How high the foot of the panel stands.
const FOOT: f32 = 48.0;

fn answers(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let view = editor.views.area.view(view_key);
    let read = area_fields::read(editor, &view.bundle);
    let ready = (view.height_import.as_ref().zip(read))
        .is_some_and(|(import, read)| import.may_be_written(&read));
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add_space(EDGE);
        let import = ui.add_enabled_ui(ready, |ui| controls::primary(ui, "Import"));
        if import.inner.clicked() {
            write(editor, view_key);
            return;
        }
        let answers = editor.dialogs.is_empty() && !egui::Popup::is_any_open(ui.ctx());
        let cap = EditorKey::Cancel.cap();
        let clicked = controls::keyed(ui, crate::modal::CANCEL, answers.then_some(&cap), true);
        if clicked.clicked() || (answers && ui.input_mut(|input| EditorKey::Cancel.consume(input)))
        {
            cancel(editor, view_key);
        }
    });
}

impl HeightImport {
    /// Whether the ground shown is the one the settings ask for on the area as its files `read`, and
    /// nothing keeps it from being written.
    fn may_be_written(&self, read: &Arc<AreaDef>) -> bool {
        let (Ok(picture), Some(preview)) = (&self.picture, &self.preview) else {
            return false;
        };
        Arc::ptr_eq(picture, &preview.laid_for.picture)
            && self.settings == preview.laid_for.settings
            && Arc::ptr_eq(read, &preview.laid_for.read)
            && !(preview.review.notes.iter()).any(|note| note.stops(&self.settings))
    }
}

/// The picture and how it is laid: whether another one is asked for.
fn fields(ui: &mut Ui, import: &mut HeightImport, area: &AreaDef) -> bool {
    sheet::section(ui, "Import heights");
    let picture = import.picture.clone();
    let mut choose = false;
    ui.horizontal_top(|ui| {
        if let Ok(picture) = &picture {
            let shown = (import.thumbnail).get_or_insert_with(|| thumbnail(ui.ctx(), picture));
            ui.add(egui::Image::new((shown.id(), fitted(shown.size_vec2()))));
        }
        ui.vertical(|ui| {
            if let Ok(picture) = &picture {
                ui.add(egui::Label::new(picture.name()).truncate());
                let (width, height) = picture.size();
                let pixels = |count: u32| ui::words::thousands(count as usize);
                ui.label(theme::muted(format!(
                    "{} × {}, {}-bit",
                    pixels(width),
                    pixels(height),
                    picture.depth().bits()
                )));
                ui.label(theme::muted(format!(
                    "{} heights",
                    ui::words::thousands(picture.heights())
                )));
            }
            choose = controls::marked(ui, Mark::Folder, "Choose…").clicked();
        });
    });
    ui.add_space(6.0);
    let picture = match picture {
        Ok(picture) => picture,
        Err(refusal) => {
            said(ui, &refusal);
            return choose;
        }
    };
    let extent = HeightExtent::of(area, &picture, &import.settings);
    let settings = &mut import.settings;
    let level = |ui: &mut Ui, name: &str, value: &mut f64, range| {
        form::kv(ui, name, |ui| {
            (NumberField::new(name, value).range(range).unit("m"))
                .width(120.0)
                .show(ui);
        });
    };
    let pitch = &mut settings.metres_per_pixel.0;
    level(ui, "Metres per pixel", pitch, 0.01..=1000.0);
    let odd = |note: &&HeightNote| matches!(note, HeightNote::OddSize { .. });
    let covers = extent.notes.iter().find(odd).map_or_else(
        || {
            format!(
                "covers {} × {} m",
                metres(extent.covers.width),
                metres(extent.covers.height)
            )
        },
        HeightNote::says,
    );
    form::kv(ui, "", |ui| wrapped(ui, &covers));
    let levels = -FARTHEST_LEVEL..=FARTHEST_LEVEL;
    level(ui, "Black is", &mut settings.black.0, levels.clone());
    level(ui, "White is", &mut settings.white.0, levels);
    let (low, high) = extent.uses;
    let uses = format!("the picture uses {} to {} m", metres(low.0), metres(high.0));
    form::kv(ui, "", |ui| wrapped(ui, &uses));
    for note in &extent.notes {
        match note {
            HeightNote::OddSize { .. } => {}
            HeightNote::EightBit { .. } => {
                said(ui, note);
                controls::check(ui, &mut settings.use_it_anyway, "Use it anyway");
            }
            note => said(ui, note),
        }
    }
    if !extent.fills {
        form::kv(ui, "Where", |ui| {
            ui.label(Mark::Move.text(14.0));
            ui.label("Drag it on the stage");
        });
    }
    if let Some(review) = import.preview.as_ref().map(|preview| &preview.review)
        && (review.things > 0 || review.over_water)
    {
        ui.add_space(8.0);
        sheet::section(ui, "What stands there");
        match review.things {
            0 => {}
            1 => {
                ui.label("1 thing moves with the ground.");
            }
            things => {
                let things = ui::words::thousands(things);
                ui.label(format!("{things} things move with the ground."));
            }
        }
        if review.over_water {
            ui.label(if settings.move_water {
                "Water here moves with the ground."
            } else {
                "Water here will be buried."
            });
            controls::check(ui, &mut settings.move_water, "Move water with the ground");
        }
    }
    if let Some(refused) = &import.refused {
        ui.add_space(6.0);
        ui.colored_label(theme::DANGER, refused);
    }
    choose
}

fn wrapped(ui: &mut Ui, words: &str) {
    ui.add(egui::Label::new(theme::muted(words).size(12.5)).wrap());
}

fn said(ui: &mut Ui, note: &HeightNote) {
    ui.add(egui::Label::new(egui::RichText::new(note.says()).color(theme::DANGER)).wrap());
}

fn thumbnail(ctx: &egui::Context, picture: &HeightPicture) -> TextureHandle {
    let (width, height) = picture.size();
    let step = width.max(height).div_ceil(THUMBNAIL_PIXELS);
    let (columns, rows) = (width.div_ceil(step), height.div_ceil(step));
    let pixels = (0..rows).flat_map(|row| {
        (0..columns)
            .map(move |column| Color32::from_gray(picture.light_at(column * step, row * step)))
    });
    let image = egui::ColorImage::new([columns as usize, rows as usize], pixels.collect());
    ctx.load_texture("height picture", image, TextureOptions::LINEAR)
}

fn fitted(size: Vec2) -> Vec2 {
    size * (THUMBNAIL / size.max_elem())
}

/// Moves the piece the pointer drags over the stage, and the camera: nothing else of the stage
/// answers while the import holds it.
pub(super) fn input(editor: &mut Editor, ui: &mut Ui, view_key: &str, frame: &AreaFrame) {
    let looks = tools::navigate(editor, ui, view_key, frame);
    let Some(import) = &mut editor.views.area.view_mut(view_key).height_import else {
        return;
    };
    let laid = import.laid_at();
    if frame.response.drag_stopped() || looks || laid.is_none() {
        import.grabbed = None;
        return;
    }
    let (Some(ground), Some(pointer)) = (laid, frame.response.interact_pointer_pos()) else {
        if let (Some(ground), Some(at)) = (laid, frame.pointer_ground)
            && ground.contains(at)
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        return;
    };
    if frame.response.drag_started_by(egui::PointerButton::Primary)
        && let Some(pressed) = ui.input(|input| input.pointer.press_origin())
        && let Some(at) = (frame.canvas.to_ground(pressed)).filter(|at| ground.contains(*at))
    {
        import.grabbed = Some(Grabbed {
            area: frame.canvas.area().clone(),
            height: frame.area().heights.at_hand().height_at(at).0,
            offset: import.settings.at - at,
        });
    }
    let Some(grabbed) = &import.grabbed else {
        return;
    };
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    let canvas = &frame.canvas;
    let stood = AreaCanvas::new(canvas.screen, canvas.camera, grabbed.area.clone());
    if let Some(at) = level_under(&stood, pointer, grabbed.height) {
        let unsnapped = ui.input(|input| EditorKey::Unsnapped.held(input));
        let corner = crate::views::snap(at + grabbed.offset, unsnapped);
        import.settings.at = kept_on(frame.size(), ground.size, corner);
    }
}

/// Where the ray through `pointer` comes to `height`, so a piece whose ground rises and falls as
/// it is dragged stays under the pointer.
fn level_under(canvas: &AreaCanvas, pointer: egui::Pos2, height: f64) -> Option<Pos<Meters>> {
    let ray = canvas.origin().ray(canvas.ray(pointer));
    let along = (height - ray.origin.y) / ray.direction.y;
    let at: DVec3 = ray.origin + ray.direction * along;
    (along.is_finite() && along > 0.0).then(|| Pos::new(at.x, at.z))
}

/// `corner` moved as little as keeps a metre of a piece of `size` on an area of `area`.
fn kept_on(area: Size<Meters>, size: Size<Meters>, corner: Pos<Meters>) -> Pos<Meters> {
    let bounds = area.bounds();
    Pos::new(
        corner
            .x
            .clamp(bounds.min_x() + 1.0 - size.width, bounds.max_x() - 1.0),
        corner
            .y
            .clamp(bounds.min_y() + 1.0 - size.height, bounds.max_y() - 1.0),
    )
}

impl HeightImport {
    /// The ground the picture covers as it is laid now, where it lies somewhere of its own.
    fn laid_at(&self) -> Option<Rect<Meters>> {
        let picture = self.picture.as_ref().ok()?;
        let preview = self.preview.as_ref()?;
        if preview.review.extent.fills {
            return None;
        }
        let (width, height) = picture.size();
        let across = |pixels: u32| f64::from(pixels - 1) * self.settings.metres_per_pixel.0;
        Some(Rect::new(
            self.settings.at,
            Size::new(across(width), across(height)),
        ))
    }
}

/// The player's body standing on the new ground for scale: where it stood while it shows there,
/// else in the open near the middle of the stage, where nothing hides it if there is such a spot.
pub(super) fn person(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaFrame,
) -> Option<StandingActor> {
    let tall = person_height(&frame.content);
    let view = editor.views.area.view_mut(view_key);
    let camera = view.camera;
    let import = view
        .height_import
        .as_mut()
        .filter(|import| import.written.is_none())?;
    let ground = import.preview.as_ref()?.ground?;
    let on_stage = |at: Pos<Meters>| {
        ground.contains(at) && frame.canvas.sees(Rect::new(at, Size::new(0.0, 0.0)))
    };
    let in_the_way = |at: Pos<Meters>, reach: f64| {
        let near = Rect::new(at, Size::new(0.0, 0.0)).inflate(reach, reach);
        InTheWay::of(&frame.canvas, &frame.content, frame.area(), near)
    };
    let stood = import.person.take();
    let stays = stood.as_ref().map(|stood| stood.at).filter(|at| {
        let looked = stood.as_ref().is_some_and(|stood| stood.shows_to == camera);
        on_stage(*at) && (looked || !in_the_way(*at, 0.0).hides(*at, tall))
    });
    let in_the_open = || {
        let target = Pos::new(
            camera.target.x.clamp(ground.min_x(), ground.max_x()),
            camera.target.y.clamp(ground.min_y(), ground.max_y()),
        );
        let hidden = in_the_way(target, f64::from(NEAR));
        frame.area().known(|on| {
            let walk = on.walk();
            let mut open = round(target)
                .filter(|at| on_stage(*at) && walk.walkable(*at) && !on.area().covered(*at))
                .peekable();
            let nearest = open.peek().copied();
            open.find(|at| !hidden.hides(*at, tall))
                .or(nearest)
                .unwrap_or(target)
        })
    };
    let at = stays.or_else(in_the_open)?;
    let mut body = stood.map_or_else(
        || crate::views::stage::person(&frame.content, Meters(0.0)),
        |stood| stood.body,
    );
    body.place.at = at;
    body.place.foot = frame.area().heights.at_hand().height_at(at);
    import.person = Some(StoodPerson {
        at,
        body: body.clone(),
        shows_to: camera,
    });
    Some(body)
}

fn person_height(content: &Content) -> Meters {
    let class = player::def(content).first_class().get(content);
    let body = class.look.resolve(content).body;
    ActorModel::get(content, body).hitbox().height
}

/// The points a metre apart round `middle`, the nearest rings first, as far as a person is still
/// near it.
fn round(middle: Pos<Meters>) -> impl Iterator<Item = Pos<Meters>> {
    (0..=NEAR).flat_map(move |ring: i32| {
        let along = move |side: i32| (-ring..=ring).map(move |step| (side, step));
        let edges = (-ring..=ring).filter(move |side| side.abs() == ring);
        let rows = edges.flat_map(along);
        rows.flat_map(|(side, step)| [(side, step), (step, side)])
            .map(move |(x, y)| middle + Offset::new(f64::from(x), f64::from(y)))
    })
}

/// How many metres from the middle of the stage the person is stood at most.
const NEAR: i32 = 12;

/// What stands over the stage: the edge of the piece, how tall the person is, that this ground
/// is a preview, and how much of it is walked on.
pub(super) fn overlay(
    editor: &Editor,
    ui: &Ui,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
) {
    let Some(import) = &editor.views.area.view(view_key).height_import else {
        return;
    };
    if let Some(ground) = import.laid_at() {
        let mut outline = frame.canvas.outline(ground);
        outline.extend(outline.first().copied());
        let stroke = egui::Stroke::new(2.0, super::handles::HANDLE_INK);
        ui::paint::dashed_line(painter, &outline, stroke, 8.0, 5.0);
    }
    let Some(preview) = &import.preview else {
        return;
    };
    if let Some(StoodPerson { at, .. }) = &import.person {
        let tall = person_height(&frame.content);
        let foot = frame.canvas.to_screen(*at) + Vec2::new(0.0, 26.0);
        let text = format!("A person, {} m", crate::forms::metres(tall.0));
        frame.labels.chip(foot, text, theme::TEXT);
    }
    let stage = frame.canvas.screen.shrink(EDGE);
    let above = (stage.left_top(), egui::Align2::LEFT_TOP);
    over_stage(ui, (view_key, "new ground"), above, |ui| {
        ui.label("New ground: a preview");
    });
    let below = (stage.left_bottom(), egui::Align2::LEFT_BOTTOM);
    over_stage(ui, (view_key, "slopes"), below, |ui| {
        ui.set_width(NOTE_WIDTH);
        slopes(ui, &preview.review);
    });
}

fn slopes(ui: &mut Ui, review: &HeightReview) {
    let share = match review.too_steep * 100.0 {
        share if share > 0.0 && share < 1.0 => "under 1 %".to_owned(),
        share => format!("{share:.0} %"),
    };
    let head = format!("Steepest {:.0}°, {share} too steep", review.steepest.0);
    let steep = |note: &&HeightNote| matches!(note, HeightNote::TooSteep { .. });
    match review.notes.iter().find(steep) {
        Some(note) => {
            ui.horizontal(|ui| {
                ui.label(Mark::Warning.text(16.0).color(theme::DANGER));
                ui.label(theme::strong(head).color(theme::DANGER));
            });
            let why = format!("{}. Are Black and White right?", note.says());
            ui.add(egui::Label::new(egui::RichText::new(why).color(ink::INK2)).wrap());
        }
        None => {
            ui.label(theme::strong(head));
            form::hint(
                ui,
                if review.too_steep > 0.0 {
                    "Players can walk on the rest of it."
                } else {
                    "Players can walk on all of it."
                },
            );
        }
    }
}

/// A note over the stage with its `corner` at `at`.
fn over_stage(
    ui: &Ui,
    id: (&str, &str),
    (at, corner): (egui::Pos2, egui::Align2),
    add: impl FnOnce(&mut Ui),
) {
    egui::Area::new(egui::Id::new(id))
        .pivot(corner)
        .fixed_pos(at)
        .interactable(false)
        .show(ui.ctx(), |ui| {
            sheet::note(ui, egui::Margin::symmetric(16, 12), add);
        });
}
