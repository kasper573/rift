pub mod area_fields;
pub mod automatic;
pub mod brush;
pub mod camera;
pub mod catalogue;
pub mod clipboard;
pub mod contours;
mod copy_card;
mod copy_names;
pub mod draw;
pub mod enclose;
pub mod flags;
pub mod handles;
pub mod hour;
pub mod inspect;
pub mod kinds;
pub mod lay;
pub mod life;
pub mod liquid;
pub mod modules;
pub mod nodes;
pub mod over;
pub mod overlays;
pub mod panel;
pub mod pick;
pub mod pins;
pub mod placement;
pub mod pour;
pub mod problems;
pub mod render_sync;
pub mod resize;
pub mod reuse;
pub mod scene_tree;
pub mod select;
pub mod shapes;
pub mod sky_strip;
pub mod status;
pub mod tools;
pub mod viewport;
pub mod walkable;
pub mod warps;

pub use resize::ResizeDialog;
pub use reuse::SaveForReuseDialog;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use rayon::prelude::*;
use std::iter;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use ui::controls;
use ui::egui;
use ui::face;
use ui::sheet::{self, Tab, TabSize};

use ui::theme;
use ui::words;

use bevy::math::{DVec3, Vec3Swizzles};
use bevy::prelude::UVec2;
use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use engine::core::content::media::GltfInfos;
use engine::core::content::{Content, ContentFile, FolderReader, table_of};
use engine::core::ground::{GroundHeight, GroundReader};
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::render::camera::View;
use engine::core::render::world::gpu::arena::Housed;
use engine::core::render::{WorldPlace, WorldRay, facing_rotation};
use engine::core::units::{Degrees, MeterSize, Meters, Storey};
use engine::core::work::{Work, WorkKind, WorkStep};
use engine::systems::actor::appearance::look;
use engine::systems::actor::held;
use engine::systems::actor::stance;
use engine::systems::actor::{Action, ActorModel, Motion};
use engine::systems::area::group::GroupDef;
use engine::systems::area::prop::{PropDef, PropId, PropPlacement};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::sky::Sky;
use engine::systems::area::{
    self, AreaDef, AreaId, AreaModule, AreaModuleKind, LaidModule, Picture, Pictured, Thing,
    Weather,
};
use engine::systems::npc::{NpcDef, absence};
use engine::systems::population::{Population, SpawnShare, Spawns};
use engine::systems::spawner::Stocked;
use serde::{Deserialize, Serialize};
use ui::egui::{Color32, Pos2, Rect as ERect, Sense, Ui, Vec2};
use ui::glyph::{self, Mark};

use self::brush::{Brush, HeldStroke, PaintMask, Stroke};
use self::camera::{AreaCanvas, OrbitCamera, StandingBox};
use self::flags::{SceneFlags, SceneLevel};
use self::hour::{DayPreview, ShownSky, SkyFollowing};
use self::life::PreviewPlace;
use self::overlays::{
    AreaLabels, Footing, overlay_bounds, overlay_contours, overlay_footprints, overlay_modules,
    overlay_soundscape_reach, overlay_walk,
};
use self::render_sync::StagePick;
use self::status::status_bar;
use self::viewport::{Ghost, Request, StageClip, StandingActor, StrokeTerrain, Viewports};
use crate::app::Editor;
use crate::doc::{Derived, DocModule, NodeGrid, NodeId, SceneDoc};
use crate::keymap::EditorKey;
use crate::project::{AreaCameraState, RowSelection};
use crate::shown;
use crate::tabs::{EditorPage, file_title};
use crate::user::SceneRows;
use crate::views::ViewMap;

/// The key of the view of an area or a saved group.
pub fn view_key(bundle: &str) -> String {
    format!("bundle:{bundle}")
}

#[derive(Default)]
pub struct AreaViews {
    pub views: ViewMap<AreaViewState>,
    pub viewports: Viewports,
    pub hover: Option<AreaHover>,
    pub active: Option<String>,
    /// The hour every area view is shown at.
    pub day: DayPreview,
    pub under: StagePart,
}

/// What the sky a view is shown under makes of each module of its scene that follows the sky,
/// by the module's pointer.
pub(crate) type SkyMarks = HashMap<String, SkyFollowing>;

#[derive(Clone, Debug)]
pub struct AreaHover {
    pub area: String,
    pub ground: Pos<Meters>,
}

#[derive(Clone, Debug)]
pub enum AreaAction {
    Copy,
    Duplicate,
    Delete,
    OpenSavedGroup(String),
    SaveForReuse,
    GoTo(String, Pos<Meters>),
    Unpack(String),
    ChangeForEveryCopy(String),
    Replace(String),
    ReturnDoor(String),
}

/// What the view can draw over its picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AreaOverlay {
    Walk,
    Contours,
    Footprints,
    Modules,
    /// What the engine worked out, dotted.
    Automatic,
    /// Which way liquid runs, and how fast.
    Flow,
}

#[derive(Default)]
pub struct AreaViewState {
    /// The area or the saved group the view edits.
    pub bundle: String,
    /// The spell of the area's weather the stage is shown under: its first without one.
    pub shown_spell: Option<usize>,
    pub in_place: Vec<String>,
    pub camera: OrbitCamera,
    /// The kind armed and the gesture in hand: Select mode while none is.
    pub drawing: draw::Drawing,
    /// The storey worked on.
    pub storey: Storey,
    /// The building the stage is inside of, by where it is written in the scene.
    pub inside: Option<String>,
    /// The room selected of the building the stage is inside of, with the storey it is on.
    pub room: Option<(Storey, usize)>,
    /// The point picked of the line selected alone, which the delete key takes away.
    pub picked_point: Option<usize>,
    pub catalogue: catalogue::Catalogue,
    pub overlays: HashSet<AreaOverlay>,
    pub drag: Option<AreaDrag>,
    /// What the last press on the stage found under the pointer, for the drag it may start.
    pub(crate) press: Option<StagePress>,
    pub brush: Brush,
    /// Which ground a terrain painted is laid on.
    pub paint_mask: PaintMask,
    /// Whether the picture leaves the liquid out, to show the bare bed.
    pub bare_bed: bool,
    pub stroke: Option<Stroke>,
    /// The strokes the brush has begun that wait to be laid, in order: each on the bundle as it
    /// stands once it is read again, after the stroke before it.
    pub held_strokes: VecDeque<HeldStroke>,
    /// A stroke whose files are being written, shown until they are.
    pub committing: Option<Stroke>,
    /// The ground of the last stroke written, shown until the load that reads it lands, so the
    /// ground never falls back to what the load before it read.
    pub written: Option<StrokeTerrain>,
    pub liquid: liquid::FloodGhost,
    pub listener: Option<Pos<Meters>>,
    pub paste: Option<PasteGhost>,
    pub menu: Option<modules::AreaMenuAnchor>,
    /// What worked out a click on the stage opened the menu of.
    pub worked_menu: Option<automatic::WorkedMenu>,
    pub life_previews: HashMap<String, LifePreview>,
    pub skipped: Option<String>,
    pub(crate) ground_told: status::GroundTold,
    /// Whether the ground the canvas found missing is being worked out beside the frames.
    grounding: Arc<AtomicBool>,
    /// The row shown alone for now, every other row's own flags kept as they are.
    pub show_only: Option<String>,
    pub scene: panel::ScenePanel,
    pub contours: contours::ContourCache,
    /// The row of the scene tree the pointer is over.
    pub tree_hover: Option<String>,
    /// A row held hovered as if the pointer were over it, "" the whole scene.
    pub held_hover: Option<String>,
    /// A point of the ground the stage is held hovered over while the pointer is off it, as if
    /// the pointer rested there.
    pub held_ground: Option<Pos<Meters>>,
    outlines: overlays::Outlines,
    walk_outlines: walkable::WalkOutlines,
    cache: Option<SnapshotCache>,
    /// The document of the view's scene, worked out off the frame for the bundle it is of: a
    /// big scene's takes several frames' time.
    doc_making: Option<DocMaking>,
    preview_places: HashMap<String, PreviewPlaces>,
    cast: Option<Cast>,
    /// What the sky decides of the view's cast, kept for the snapshot and the sky it was found
    /// for.
    cast_by_sky: Option<((u64, Sky), Arc<BySky>)>,
    /// The view's sky marks, kept for the scene, the content and the sky they were found under.
    by_sky: Option<((u64, u64, Sky), Arc<SkyMarks>)>,
    fitted: bool,
    /// How the camera looks at the middle once it is fitted, when asked for.
    looks_from: Option<CameraLook>,
}

/// The document of a scene being worked out off the frame, and the bundle it is of.
struct DocMaking {
    bundle: nodes::SceneBundle,
    task: Task<SceneDoc>,
}

/// How a camera looks at `at` on what it shows, its middle where none is given: from `distance`
/// off, turned to `yaw` and tilted to `pitch` where given, else as it frames the whole.
#[derive(Clone, Copy, Debug)]
pub struct CameraLook {
    pub at: Option<Pos<Meters>>,
    pub distance: Meters,
    pub yaw: Option<Degrees>,
    pub pitch: Option<Degrees>,
}

impl AreaViewState {
    /// Whether an edit made here is still on its way into the files: a stroke whose ground is
    /// still being read, or a flood still spreading.
    pub fn laying(&self) -> bool {
        self.stroke.as_ref().is_some_and(Stroke::ended)
            || self.held_strokes.iter().any(HeldStroke::ended)
    }

    fn new(bundle: &str) -> AreaViewState {
        AreaViewState {
            bundle: bundle.to_owned(),
            overlays: HashSet::from([AreaOverlay::Modules]),
            ..AreaViewState::default()
        }
    }

    /// Whether the document of its scene is being worked out off the frame, so there is nothing
    /// to show of it yet.
    pub fn making_doc(&self) -> bool {
        self.doc_making.is_some()
    }

    /// The document of `bundle`'s scene once it is worked out off the frame: none while it is.
    fn doc_of(&mut self, work: &Work, bundle: nodes::SceneBundle) -> Option<Arc<SceneDoc>> {
        if self
            .doc_making
            .as_ref()
            .is_none_or(|making| !making.bundle.same(&bundle))
        {
            let of = bundle.clone();
            let task = work.spawn(&READING_SCENE, async move { SceneDoc::of(of) });
            self.doc_making = Some(DocMaking { bundle, task });
        }
        let doc = check_ready(&mut self.doc_making.as_mut()?.task)?;
        self.doc_making = None;
        Some(Arc::new(doc))
    }

    /// The weather the view shows `area` under: the spell picked for it, else its first.
    fn weather(&self, area: &area::Area) -> Weather {
        area.weather.held(self.shown_spell.unwrap_or(0))
    }

    /// Back to Select: disarms the kind armed and drops the gesture in hand.
    pub(crate) fn select_mode(&mut self) {
        self.drawing.disarm();
        self.cancel_gesture();
    }

    /// Whether a kind is armed, so the stage draws in place of selecting.
    pub fn draws(&self) -> bool {
        self.drawing.armed().is_some()
    }

    /// Fits the camera anew, looking at the middle as `look` says.
    pub fn look_from(&mut self, look: CameraLook) {
        self.looks_from = Some(look);
        self.fitted = false;
    }

    /// The row of the scene tree hovered: the one under the pointer, else one held hovered.
    pub fn hovered_row(&self) -> Option<&str> {
        self.tree_hover.as_deref().or(self.held_hover.as_deref())
    }

    pub fn toggle(&mut self, overlay: AreaOverlay) {
        if !self.overlays.remove(&overlay) {
            self.overlays.insert(overlay);
        }
    }

    pub(crate) fn cancel_gesture(&mut self) -> bool {
        self.drag.take().is_some()
            | self.drawing.drop_gesture()
            | self.stroke.take().is_some()
            | !std::mem::take(&mut self.held_strokes).is_empty()
            | self.liquid.cancel()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LifePreview {
    pub hidden: bool,
    pub seed: u64,
}

/// What a spawner's preview stands and where, kept until the content, the spawner, the
/// preview's seed or which of its shares hold change: placing them draws from the walk field, too
/// slow for a frame, so they are worked out off it.
struct PreviewPlaces {
    generation: u64,
    stocked: Stocked,
    seed: u64,
    /// Which of the spawner's shares held under the sky, when it follows the sky.
    holds: Option<Vec<bool>>,
    places: Arc<[PreviewPlace]>,
    /// Counts each time the places change.
    revision: u64,
    /// The places being worked out for what it is kept for now.
    working: Option<Task<Vec<PreviewPlace>>>,
}

/// Where a press on the stage was and what it found there. A drag starts only once the pointer has
/// moved some way from the press, by when it may have left what it pressed.
#[derive(Clone, Debug)]
pub(crate) struct StagePress {
    pub at: Pos2,
    pub ground: Pos<Meters>,
    pub hit: Option<String>,
}

#[derive(Clone, Debug)]
pub enum AreaDrag {
    Box {
        from: Pos<Meters>,
    },
    Move {
        from: Pos<Meters>,
        moved: bool,
    },
    Resize {
        part: String,
        corner: ResizeCorner,
        start: Rect<Meters>,
    },
    /// A handle of the module at `node`, taken hold of over `from`.
    Handle {
        node: String,
        handle: handles::Handle,
        from: Pos<Meters>,
    },
    Pin {
        file: String,
        pointer: String,
    },
    InitialSpawn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone)]
/// What is being pasted, following the pointer until a click places it: the nodes as they read
/// when the paste started, drawn as a ghost.
pub struct PasteGhost {
    pub clip: crate::clipboard::SceneClip,
    pub nodes: Vec<SceneNode>,
}

impl AreaViews {
    pub fn close(&mut self) {
        self.views.clear();
        self.active = None;
    }

    pub(crate) fn camera_state(&self) -> Option<AreaCameraState> {
        let bundle = self.active.as_ref()?;
        let view = self.views.get(&view_key(bundle))?;
        Some(AreaCameraState {
            bundle: bundle.clone(),
            camera: view.camera,
        })
    }

    pub(crate) fn restore_camera(&mut self, camera: &AreaCameraState) {
        if let Some(view) = self.views.get_mut(&view_key(&camera.bundle)) {
            view.camera = camera.camera;
        }
    }

    pub fn ensure_view(&mut self, bundle: &str) -> &mut AreaViewState {
        self.views
            .view_or_insert_with(&view_key(bundle), || AreaViewState::new(bundle))
    }

    pub fn view(&self, key: &str) -> &AreaViewState {
        self.views.view(key)
    }

    pub fn view_mut(&mut self, key: &str) -> &mut AreaViewState {
        self.views.view_mut(key)
    }

    /// Points what the views place at where `moved` took it.
    pub fn moved(&mut self, moved: &dyn Fn(&str) -> Option<String>) {
        for view in self.views.values_mut() {
            view.drawing.follow(moved);
        }
    }
}

/// The tab of an area or a saved group: the stage with the sky strip over it, and the inspector.
/// Its scene graph is the list panel's.
pub fn show(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    let view_key = view_key(bundle);
    editor.views.area.ensure_view(bundle);
    if !editor.lists.shows_scene() {
        panel::unshown(editor, &view_key);
    }
    ui::panel::inspector(ui, editor, "area", |editor, ui| {
        inspect::sidebar(editor, ui, &view_key)
    });
    under_stage(editor, ui, &view_key);
    show_canvas(editor, ui, &view_key);
}

/// What stands under the stage of an area or a saved group: what may be laid on it, or what is
/// heard where the designer listens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StagePart {
    #[default]
    Catalogue,
    Listening,
}

const UNDER_STAGE: f32 = 248.0;

/// How much of the ground round what a saved group holds is seen as it opens.
const ROUND_A_GROUP: Meters = Meters(4.0);

fn under_stage(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let mut parts = vec![Tab::new(StagePart::Catalogue, "Catalogue")];
    if editor.views.sound.listening.is_some() {
        parts.push(Tab::new(StagePart::Listening, "Listen"));
    } else {
        editor.views.area.under = StagePart::Catalogue;
    }
    let under = egui::Panel::bottom("under-stage")
        .exact_size(UNDER_STAGE)
        .show_separator_line(false)
        .frame(egui::Frame::NONE)
        .show(ui, |ui| {
            if parts.len() > 1 {
                let width = ui.available_width();
                sheet::tabs(
                    ui,
                    TabSize::Sub,
                    &parts,
                    &mut editor.views.area.under,
                    width,
                );
            }
            ui::panel::rest(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(ui::panel::PADDING)
                    .show(ui, |ui| {
                        ui.set_min_height(ui.available_height());
                        match editor.views.area.under {
                            StagePart::Catalogue => shelves(editor, ui, view_key),
                            StagePart::Listening => super::sound::panel(editor, ui),
                        }
                    });
            });
        });
    ui::panel::divide(ui, under.response.rect, ui::panel::Edge::Top);
}

pub fn left(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    editor.views.area.ensure_view(bundle);
    panel::show(editor, ui, &view_key(bundle));
}

fn shelves(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    if editor
        .project
        .as_ref()
        .is_none_or(|project| project.content.is_none())
    {
        ui.label(theme::muted("The folder does not load."));
        return;
    }
    let Some(snapshot) = AreaSnapshot::for_view(editor, view_key) else {
        return;
    };
    catalogue::show(editor, ui, view_key, &snapshot);
}

fn show_canvas(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let Some(snapshot) = AreaSnapshot::for_view(editor, view_key) else {
        let bundle = editor.views.area.view(view_key).bundle.clone();
        let reading = editor
            .project
            .as_ref()
            .is_some_and(|project| !nodes::read_yet(project, &bundle));
        if reading || editor.views.area.view(view_key).making_doc() {
            ui.centered_and_justified(|ui| ui.spinner());
            return;
        }
        if let Some(Err(errors)) = nodes::read_bundle(editor, &bundle) {
            crate::views::unread(editor, ui, &bundle, &errors);
            return;
        }
        let loads = editor
            .project
            .as_ref()
            .is_some_and(|project| project.content.is_some());
        let said = if loads {
            "This doesn't load; Problems says why."
        } else {
            "The folder does not load; the view waits for it."
        };
        ui.label(egui::RichText::new(said).weak());
        return;
    };
    fit_once(editor, view_key, &snapshot);
    let full = ui.available_rect_before_wrap();
    let mut canvas_ui = ui.new_child(egui::UiBuilder::new().max_rect(full));
    canvas(editor, &mut canvas_ui, view_key, snapshot);
    let under = sky_strip::show(editor, ui, view_key, full);
    sky_strip::empty_ground(editor, ui, view_key, full);
    if ui.rect_contains_pointer(full)
        && !ui.ctx().text_edit_focused()
        && !editor.views.area.day.pointed()
    {
        sky_strip::key_hints(editor, ui, view_key, full);
    }
    banners(
        editor,
        ui,
        view_key,
        ERect::from_min_max(Pos2::new(full.min.x, under - 4.0), full.max),
    );
}

fn fit_once(editor: &mut Editor, view_key: &str, snapshot: &AreaSnapshot) {
    let remembered = editor
        .remembered()
        .and_then(|game| game.cameras.get(&snapshot.bundle))
        .copied();
    let view = editor.views.area.view_mut(view_key);
    if view.fitted {
        return;
    }
    let framing = OrbitCamera::framing(snapshot.framed());
    view.camera = match view.looks_from.take() {
        Some(look) => {
            let mut camera = OrbitCamera {
                distance: look.distance,
                yaw: look.yaw.map_or(framing.yaw, Degrees::radians),
                pitch: look.pitch.map_or(framing.pitch, Degrees::radians),
                ..framing
            };
            if let Some(at) = look.at {
                camera.look_at(at);
            }
            camera
        }
        None => remembered.unwrap_or(framing),
    };
    view.fitted = true;
}

fn banners(editor: &mut Editor, ui: &mut Ui, view_key: &str, canvas_rect: ERect) {
    let Some(snapshot) = AreaSnapshot::for_view(editor, view_key) else {
        return;
    };
    let origin = canvas_rect.min + Vec2::new(8.0, 8.0);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(ERect::from_min_max(origin, canvas_rect.max))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let chip = |ui: &mut Ui, body: &mut dyn FnMut(&mut Ui)| {
        ui::slip::show(ui, |ui| {
            ui.horizontal(|ui| body(ui));
        });
        ui.add_space(4.0);
    };
    let mut done = false;
    if let Some(place) = snapshot.in_place.last() {
        let copies = placement::copy_count(&snapshot.content, &place.group);
        let label = snapshot
            .scene_node(&place_id(&snapshot.in_place))
            .and_then(|node| node.name().map(str::to_owned))
            .unwrap_or_else(|| file_title(&place.group).to_owned());
        chip(&mut child, &mut |ui| {
            glyph::show(ui, Mark::Grid, 14.0, theme::WARN);
            ui.label(
                face::mono(format!("Changing the saved group of {label} · {copies}"))
                    .size(13.0)
                    .color(theme::TEXT),
            );
            if controls::primary(ui, "Done").clicked() {
                done = true;
            }
            controls::key_hint(ui, &EditorKey::Cancel.cap());
        });
    }
    let view = editor.views.area.view(view_key);
    if let Some(only) = view.show_only.clone() {
        let name = snapshot
            .scene_node(&only)
            .map(|node| shapes::node_label(node, snapshot.reader.as_ref()))
            .unwrap_or_default();
        let mut back = false;
        chip(&mut child, &mut |ui| {
            glyph::show(ui, Mark::Eye, 13.0, theme::MUTED);
            ui.label(
                face::mono(format!("Showing only {name}"))
                    .size(13.0)
                    .color(theme::TEXT),
            );
            if controls::button(ui, "Show the rest").clicked() {
                back = true;
            }
            controls::key_hint(ui, &EditorKey::Cancel.cap());
        });
        if back {
            editor.views.area.view_mut(view_key).show_only = None;
        }
    }
    let hidden = snapshot.flags.hidden;
    if editor.play.running.is_some() && hidden > 0 {
        chip(&mut child, &mut |ui| {
            glyph::show(ui, Mark::Play, 13.0, theme::MUTED);
            ui.label(
                face::mono(format!(
                    "{hidden} hidden module{} play{} too",
                    words::plural(hidden),
                    if hidden == 1 { "s" } else { "" }
                ))
                .size(13.0)
                .color(theme::TEXT),
            );
        });
    }
    if done {
        let view = editor.views.area.view_mut(view_key);
        view.in_place.pop();
        editor.selection.parts.clear();
    }
}

/// The map of the bundle under the view's camera: on the scene page worked on with the view's
/// tools; on another page only looked around.
fn canvas(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: AreaSnapshot) {
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::CANVAS);
    let bundle = snapshot.bundle.clone();
    let shown = editor.views.area.viewports.shown(view_key);
    let camera = shown.map_or_else(
        || editor.views.area.view(view_key).camera,
        |shown| shown.camera,
    );
    if let Some(shown) = shown {
        painter.image(shown.texture, rect, crate::thumbs::FULL_UV, Color32::WHITE);
        let grade = snapshot.area().light.grade;
        if grade.strength > 0.0 {
            let [r, g, b] = grade.color.0;
            painter.rect_filled(
                rect,
                0.0,
                Color32::from_rgba_unmultiplied(r, g, b, (grade.strength * 255.0) as u8),
            );
        }
    } else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "standing the scenery…",
            egui::FontId::proportional(13.0),
            theme::MUTED,
        );
        ui.ctx().request_repaint();
    }
    let canvas = AreaCanvas::new(rect, camera, snapshot.picture.area.clone());
    let held = editor.views.area.view(view_key).held_ground;
    let hovered = response
        .hover_pos()
        .filter(|_| response.hovered())
        .or_else(|| held.map(|ground| canvas.to_screen(ground)));
    let pointer_ground = hovered.and_then(|p| canvas.to_ground(p));
    let picked = editor.views.area.viewports.picked(view_key).cloned();
    let drawn_over = editor.views.area.viewports.drawn_over(view_key);
    if let Some(ground) = pointer_ground {
        editor.views.area.hover = Some(AreaHover {
            area: bundle.clone(),
            ground,
        });
    }
    let is_area = matches!(snapshot.pictured, Pictured::Area(_));
    let frame = AreaFrame {
        snapshot,
        canvas,
        pointer: hovered,
        pointer_ground,
        picked,
        drawn_over,
        pixels_per_point: ui.ctx().pixels_per_point(),
        response: &response,
        labels: AreaLabels::default(),
    };
    if shown::probed(ui.ctx()) {
        shown::stage(
            ui.ctx(),
            shown_stage(editor, ui.ctx(), view_key, &frame, rect),
        );
    }
    let overlays_began = Instant::now();
    overlay_bounds(&painter, &frame);
    shown::overlays(ui.ctx(), overlays_began.elapsed());
    tools::input(editor, ui, &painter, view_key, &frame);
    locked_tip(editor, view_key, &frame);
    let overlays_began = Instant::now();
    if is_area {
        editor.views.area.active = Some(bundle.clone());
    }
    overlay_soundscape_reach(editor, &painter, &frame);
    show_inside(editor, &painter, view_key, &frame);
    overlay_lights_over(&painter, &frame);
    let view = editor.views.area.view(view_key);
    let shows = |overlay| view.overlays.contains(&overlay);
    let (walk, footprints, contours, modules) = (
        shows(AreaOverlay::Walk),
        shows(AreaOverlay::Footprints),
        shows(AreaOverlay::Contours),
        shows(AreaOverlay::Modules),
    );
    let flow = shows(AreaOverlay::Flow);
    let (worked, selecting) = (shows(AreaOverlay::Automatic), !view.draws());
    if walk {
        overlay_walk(editor, &painter, view_key, &frame);
    }
    if footprints {
        overlay_footprints(&painter, &frame);
    }
    if flow {
        overlays::overlay_flow(&painter, &frame);
    }
    if worked {
        automatic::overlay(&painter, &frame, selecting);
    }
    if contours {
        overlay_contours(editor, &painter, view_key, &frame);
    }
    if modules {
        let marks = sky_marks(editor, &frame);
        overlays::overlay_away(&painter, &frame, &marks);
    }
    if modules || !editor.selection.parts.is_empty() {
        overlay_modules(editor, &painter, view_key, &frame);
    } else {
        editor.views.area.view_mut(view_key).outlines = overlays::Outlines::default();
    }
    if let Some(place) = frame.in_place.last() {
        placement::overlay_in_place(editor, &painter, &frame, place);
    }
    if is_area {
        pins::draw_arrivals(editor, &painter, &frame);
    }
    tools::overlay(editor, &painter, view_key, &frame);
    frame.labels.draw(&painter);
    shown::overlays(ui.ctx(), overlays_began.elapsed());
    status_bar(editor, view_key, &frame);
    if response.hovered() && !ui.ctx().text_edit_focused() && !editor.views.area.day.pointed() {
        tools::keys(editor, ui, view_key, &frame);
        ui.input(|input| hour::keys(editor, input));
    }
    hear_again(editor, &frame);
    request_viewport(editor, ui, view_key, &frame, rect);
    ground_beside(editor, ui, view_key, &frame);
    remember_camera(editor, view_key);
}

/// Dims everything the stage shows outside the building the view is inside of, so its rooms
/// stand out from the street, and marks on the storey worked on the room selected and the sides
/// that stand open.
fn show_inside(editor: &Editor, painter: &egui::Painter, view_key: &str, frame: &AreaFrame) {
    let view = editor.views.area.view(view_key);
    let Some(inside) = view.inside.as_deref() else {
        return;
    };
    let Some(AreaModule::Building(building)) = frame.module(inside) else {
        return;
    };
    let on_screen = |corner: &engine::systems::build::Lattice| {
        frame.canvas.to_screen(building.place(corner.meters()))
    };
    let footprint: Vec<egui::Pos2> = building.rooms(0).iter().flatten().map(on_screen).collect();
    painter.add(ui::paint::wash_outside(
        painter.clip_rect(),
        &footprint,
        OUTSIDE_DIM,
    ));
    let rooms = building.rooms_laid(view.storey.index());
    for (index, room) in rooms.iter().enumerate() {
        let corners: Vec<egui::Pos2> = room.outline.iter().map(on_screen).collect();
        for &side in &room.open {
            let side = usize::from(side);
            if let (Some(from), Some(to)) = (
                corners.get(side),
                corners.get((side + 1) % corners.len().max(1)),
            ) {
                ui::paint::dashed_line(
                    painter,
                    &[*from, *to],
                    egui::Stroke::new(3.0, handles::HANDLE_INK),
                    8.0,
                    5.0,
                );
            }
        }
        if view.room == Some((view.storey, index)) {
            let mut outline = corners;
            outline.extend(outline.first().copied());
            painter.add(egui::Shape::line(
                outline,
                egui::Stroke::new(2.5, handles::HANDLE_INK),
            ));
        }
    }
}

/// Marks the block of ground under the pointer when it holds more lights than it may: its
/// ground, how many it holds, and a ring round each of them.
fn overlay_lights_over(painter: &egui::Painter, frame: &AreaFrame) {
    let Some(ground) = frame.pointer_ground.filter(|_| frame.area_id().is_some()) else {
        return;
    };
    let block = frame.area().lights_on_block(ground);
    if !block.over() {
        return;
    }
    let mut outline = frame.canvas.outline(block.ground);
    outline.extend(outline.first().copied());
    let stroke = egui::Stroke::new(2.0, ui::theme::DANGER);
    ui::paint::dashed_line(painter, &outline, stroke, 8.0, 5.0);
    for &light in &block.lights {
        let at = frame.canvas.to_screen(frame.area().lights[light].at);
        painter.circle_stroke(at, 9.0, stroke);
    }
    let top = outline
        .iter()
        .copied()
        .min_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_default();
    frame.labels.chip(
        top,
        format!(
            "{} of {} lights on this block: these make it up",
            block.lights.len(),
            block.most
        ),
        ui::theme::DANGER,
    );
}

/// How dark everything outside the building the view is inside of is drawn.
const OUTSIDE_DIM: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 110);

/// Has the ground the frame's canvas found missing worked out beside the frames, one batch at a
/// time, and the view drawn again once it is at hand.
fn ground_beside(editor: &Editor, ui: &Ui, view_key: &str, frame: &AreaFrame) {
    let ground = frame.canvas.ground();
    if !ground.missed_any() {
        return;
    }
    ui.ctx().request_repaint();
    let grounding = &editor.views.area.view(view_key).grounding;
    if grounding.swap(true, Ordering::AcqRel) {
        return;
    }
    let (ground, grounding) = (ground.clone(), grounding.clone());
    editor
        .work
        .spawn(&GROUNDING, async move {
            ground.work_out_missed();
            grounding.store(false, Ordering::Release);
        })
        .detach();
}

/// The stage as `frame` shows it in `rect`, with what it holds nearest the middle where each shows
/// and a press picks it rather than a pin over it: looked for round the ground the camera looks at,
/// which shows in the middle, a square twice as wide each time until the square holds enough or all
/// the ground the canvas shows things on.
fn shown_stage(
    editor: &Editor,
    ctx: &egui::Context,
    view_key: &str,
    frame: &AreaFrame,
    rect: ERect,
) -> shown::ShownStage {
    let middle = rect.center();
    let pins = pins::pins_shown(editor, frame);
    let whole = frame.drawn_ground();
    let looked_at = frame.canvas.camera.target;
    let heights = frame.area().heights.at_hand();
    let mut ground = heights.reader();
    let mut half = FIRST_MARKS_LOOK.0;
    let mut shown = loop {
        let around = Rect::new(
            looked_at - Offset::new(half, half),
            Size::new(2.0 * half, 2.0 * half),
        );
        let shown: Vec<(NodeId, egui::Pos2)> = frame
            .placed()
            .into_iter()
            .flat_map(|placed| placed.grid.within(around))
            .filter(|(_, _, target)| target.selectable && target.shown)
            .filter_map(|(id, bounds, _)| {
                let (at, _) = frame
                    .canvas
                    .glance_from(middle_of(&mut ground, *bounds), *bounds)?;
                let pressable = rect.contains(at) && !pins.iter().any(|(pin, _)| pin.contains(at));
                pressable.then_some((*id, at))
            })
            .collect();
        if shown.len() >= STAGE_MARKS || around.contains_rect(&whole) {
            break shown;
        }
        half *= 2.0;
    };
    let nearer = |a: &(NodeId, egui::Pos2), b: &(NodeId, egui::Pos2)| {
        a.1.distance_sq(middle).total_cmp(&b.1.distance_sq(middle))
    };
    if shown.len() > STAGE_MARKS {
        shown.select_nth_unstable_by(STAGE_MARKS, nearer);
        shown.truncate(STAGE_MARKS);
    }
    shown.sort_by(nearer);
    let marks = shown
        .into_iter()
        .filter_map(|(id, at)| Some((frame.doc.pointer(id)?.to_owned(), at)))
        .collect();
    shown::ShownStage {
        rect,
        view_proj: frame.canvas.view().view_proj(),
        camera: frame.canvas.camera,
        farthest: OrbitCamera::framing_distance(frame.canvas.area().size.bounds()),
        marks,
        picked: frame
            .response
            .hovered()
            .then(|| frame.hit_pointer())
            .flatten(),
        pointer: frame.pointer_ground,
        spots: shown::asked_spots(ctx)
            .into_iter()
            .map(|spot| Some(frame.canvas.to_screen_read(spot)).filter(|at| rect.contains(*at)))
            .collect(),
        drawing: shown_drawing(editor, ctx, view_key, frame),
    }
}

fn shown_drawing(
    editor: &Editor,
    ctx: &egui::Context,
    view_key: &str,
    frame: &AreaFrame,
) -> shown::ShownDrawing {
    let view = editor.views.area.view(view_key);
    let (tip, refused) = draw::said(editor, ctx, view_key, frame).unzip();
    shown::ShownDrawing {
        armed: view.drawing.armed().map(kinds::Armed::key),
        tip,
        refused: refused.flatten(),
        points: view.drawing.points(),
        storey: view.storey.0,
        inside: view.inside.clone(),
    }
}

/// The middle of `bounds` on the ground, where the map glances at what takes them.
fn middle_of(ground: &mut GroundReader<'_, GroundHeight>, bounds: Rect<Meters>) -> DVec3 {
    let middle = bounds.center();
    let height = ground.height_at(middle);
    DVec3::new(middle.x, height.0, middle.y)
}

/// How many of what the stage holds the probe is told of, nearest the middle first.
const STAGE_MARKS: usize = 64;
/// How far round the ground the camera looks at the stage's marks are first looked for.
const FIRST_MARKS_LOOK: Meters = Meters(16.0);

/// Whether the tiles of `bundle`'s ground differ from those the game was loaded with: a stroke
/// laid since, which the area as loaded doesn't show until the load that follows it.
fn ground_edited(editor: &Editor, bundle: &str) -> bool {
    let Some(project) = &editor.project else {
        return false;
    };
    project.changed_since_loaded().iter().any(|file| {
        crate::project::files::bundle_of(file).is_some_and(|(of, part)| {
            of == bundle
                && [area::HEIGHT, area::PAINT, area::LIQUID, area::LIQUID_MAP]
                    .iter()
                    .any(|ground| ground.matches(part))
        })
    })
}

/// Asks the viewport for the picture of the next frame: the scene as it stands, the terrain as a
/// stroke shapes it, the ghost under the pointer and the cast standing where they live.
fn request_viewport(editor: &mut Editor, ui: &Ui, view_key: &str, frame: &AreaFrame, rect: ERect) {
    let pixels_per_point = ui.ctx().pixels_per_point();
    let size = [
        (rect.width() * pixels_per_point).round().max(1.0) as u32,
        (rect.height() * pixels_per_point).round().max(1.0) as u32,
    ];
    let (cast, stood) = cast(editor, view_key, frame);
    let ghost = tools::ghost(editor, view_key, frame);
    if !frame.behind && !ground_edited(editor, &frame.bundle) {
        editor.views.area.view_mut(view_key).written = None;
    }
    let view = editor.views.area.view(view_key);
    let stroke = view
        .stroke
        .as_ref()
        .or(view.committing.as_ref())
        .or(view.liquid.flood.as_ref().map(|flood| &flood.stroke))
        .map(Stroke::terrain)
        .or_else(|| view.written.clone());
    let bare_bed = view.bare_bed;
    let camera = view.camera;
    let lifted = view.inside.as_deref().and_then(|inside| {
        let AreaModule::Building(building) = frame.module(inside)? else {
            return None;
        };
        let area = frame.area();
        let stood = (0u32..)
            .map_while(|index| area.building(index))
            .position(|stood| stood.at == building.at && stood.yaw == building.turn)?;
        Some(Housed::on(stood as u32, view.storey.0))
    });
    let weather = view.weather(frame.area());
    let hour = editor.views.area.day.hour();
    let outlines = view.outlines.sets();
    let repaint = view.stroke.is_some() || ghost_moves(view);
    editor.views.area.viewports.request(Request {
        key: view_key.to_owned(),
        size,
        camera,
        transform: frame.canvas.transform(),
        picture: frame.picture.clone(),
        weather,
        hour,
        content: frame.content.clone(),
        stroke,
        bare_bed,
        ghost,
        cast,
        effect: None,
        stood,
        lifted,
        outlines,
        pointer: frame.pointer.and_then(|pointer| frame.pixel(pointer)),
    });
    if repaint {
        ui.ctx().request_repaint();
    }
}

/// The sky the view of `snapshot`'s bundle is shown under.
pub(crate) fn shown_sky(editor: &mut Editor, snapshot: &AreaSnapshot) -> ShownSky {
    let generation = editor
        .project
        .as_ref()
        .map_or(0, |project| project.generation);
    let area = snapshot.area();
    let weather = editor
        .views
        .area
        .views
        .get(&view_key(&snapshot.bundle))
        .map_or_else(|| area.weather.first(), |view| view.weather(area));
    editor
        .views
        .area
        .day
        .shown(&snapshot.content, generation, weather)
}

/// What the sky the view of `snapshot`'s bundle is shown under makes of each module of its own
/// scene that follows the sky.
pub(crate) fn sky_marks(editor: &mut Editor, snapshot: &AreaSnapshot) -> Arc<SkyMarks> {
    let sky = shown_sky(editor, snapshot);
    let generation = editor
        .project
        .as_ref()
        .map_or(0, |project| project.generation);
    let found_under = (snapshot.made, generation, sky.sky());
    let key = view_key(&snapshot.bundle);
    let kept = editor.views.area.views.get(&key).and_then(|view| {
        view.by_sky
            .as_ref()
            .filter(|(under, _)| *under == found_under)
            .map(|(_, marks)| marks.clone())
    });
    if let Some(marks) = kept {
        return marks;
    }
    let marks: Arc<SkyMarks> = Arc::new(
        snapshot
            .doc
            .modules()
            .filter_map(|module| {
                let following = sky.following(&snapshot.reader, module.module)?;
                Some((module.pointer.to_owned(), following))
            })
            .collect(),
    );
    if editor.views.area.views.contains(&key) {
        editor.views.area.view_mut(&key).by_sky = Some((found_under, marks.clone()));
    }
    marks
}

/// Hears the listening point of the area again once the sky it was heard under has moved on.
fn hear_again(editor: &mut Editor, frame: &AreaFrame) {
    let sky = shown_sky(editor, frame);
    let stale = editor
        .views
        .sound
        .listening
        .as_ref()
        .filter(|listening| listening.area == frame.bundle && listening.sky != sky.sky())
        .map(|listening| listening.at);
    if let Some(at) = stale {
        pick::hear(editor, frame, at);
    }
}

fn ghost_moves(view: &AreaViewState) -> bool {
    view.draws()
}

/// The rigs standing in the view: each resident at its spot in its pose, and the previewed places
/// of each spawner, every one in its model's idle, those in sight. A rig is made once the eye
/// comes near enough for its figure to be told, so the cast costs what the view takes in however
/// many the area holds, and the list handed on stays the same while the same rigs are in sight.
fn cast(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaFrame,
) -> (Arc<[StandingActor]>, Arc<[Ghost]>) {
    let generation = editor
        .project
        .as_ref()
        .map_or(0, |project| project.generation);
    let seen = *frame.canvas.view();
    let sky = shown_sky(editor, frame);
    let work = editor.work.clone();
    let view = editor.views.area.view_mut(view_key);
    let found_for = (frame.made, sky.sky());
    let by_sky = match &view.cast_by_sky {
        Some((made_for, by_sky)) if *made_for == found_for => by_sky.clone(),
        _ => {
            let by_sky = Arc::new(BySky::of(&sky, frame));
            view.cast_by_sky = Some((found_for, by_sky.clone()));
            by_sky
        }
    };
    let made_for = (
        frame.made,
        generation,
        view.life_previews.clone(),
        by_sky.clone(),
    );
    if view
        .cast
        .as_ref()
        .is_none_or(|cast| cast.made_for != made_for)
    {
        let spots = cast_spots(view, frame, &by_sky);
        view.cast = Some(Cast {
            made_for,
            spots,
            near: Vec::new(),
            made: HashMap::new(),
            everyone: Vec::new(),
            stood: Arc::new([]),
            in_sight: Vec::new(),
            shown: Arc::new([]),
        });
    }
    let eye = frame.canvas.origin().ground_pos(seen.eye());
    let told_within =
        |extent: Meters| extent.0 * f64::from(seen.pixels_per_meter(Meters(1.0)) / CAST_PIXELS);
    let previews = &mut view.preview_places;
    let cast = view.cast.as_mut().expect("the cast was just made");
    let mut near = Vec::new();
    for (index, spot) in cast.spots.iter().enumerate() {
        let reach = told_within(spot.extent);
        if away(spot.ground, eye) > reach {
            continue;
        }
        let CastWho::Stocked(pointer, module) = &spot.who else {
            near.push((index, 0, 0));
            continue;
        };
        let Some(stocked) = frame.picture.area.stocked(*module) else {
            continue;
        };
        let seed = cast
            .made_for
            .2
            .get(pointer)
            .map_or(0, |preview| preview.seed);
        let holds = by_sky.spawns.get(pointer);
        let kept = preview_of(
            &work, previews, frame, generation, pointer, stocked, seed, holds, &sky,
        );
        near.extend(
            (kept.places.iter().enumerate())
                .filter(|(_, place)| place.at.distance_to(eye) <= reach)
                .map(|(place, _)| (index, place, kept.revision)),
        );
    }
    let stood_anew = near != cast.near;
    if stood_anew {
        let (mut everyone, mut stood) = (Vec::new(), Vec::new());
        for &who in &near {
            let made = cast
                .made
                .entry(who)
                .or_insert_with(|| stand_spot(&cast.spots[who.0], who.1, previews, frame, &by_sky));
            match made {
                CastMade::Rig(standing) => everyone.push(standing.clone()),
                CastMade::Model(ghost) => stood.push(ghost.clone()),
                CastMade::Nothing => {}
            }
        }
        cast.everyone = everyone;
        cast.stood = stood.into();
        cast.near = near;
    }
    let in_sight: Vec<usize> = cast
        .everyone
        .iter()
        .enumerate()
        .filter(|(_, standing)| {
            in_sight(
                &seen,
                frame.canvas.origin().render_point(standing.middle),
                standing.extent,
            )
        })
        .map(|(index, _)| index)
        .collect();
    if stood_anew || in_sight != cast.in_sight {
        cast.shown = in_sight
            .iter()
            .map(|&index| cast.everyone[index].actor.clone())
            .collect();
        cast.in_sight = in_sight;
    }
    (cast.shown.clone(), cast.stood.clone())
}

/// The rigs of a view's cast, made for what the view holds, the content and its previews, and
/// those in sight last.
struct Cast {
    made_for: (u64, u64, HashMap<String, LifePreview>, Arc<BySky>),
    /// Everyone the scene may stand, wherever in the area.
    spots: Vec<CastSpot>,
    /// Who stands near enough the eye to be told: the spot, which of a preview's places, and the
    /// count of the places' changes it was stood by.
    near: Vec<(usize, usize, u64)>,
    /// What each of those stood as, since the cast was made.
    made: HashMap<(usize, usize, u64), CastMade>,
    everyone: Vec<Standing>,
    stood: Arc<[Ghost]>,
    in_sight: Vec<usize>,
    shown: Arc<[StandingActor]>,
}

/// One the scene may stand: the ground it may stand on, how far across it is at the most, and
/// who it is. Told from the scene and the content alone, so listing every one reads no ground.
struct CastSpot {
    ground: Rect<Meters>,
    extent: Meters,
    who: CastWho,
}

enum CastWho {
    /// A resident or an object, by its place among the picture's modules.
    Placed(usize),
    /// What the preview of something stocked stands, by the pointer of its node and its place
    /// among the picture's placed modules.
    Stocked(String, u32),
}

/// What one of the cast stands as: a rig, a model, or nothing where what it names doesn't load.
enum CastMade {
    Rig(Standing),
    Model(Ghost),
    Nothing,
}

/// What of a view's cast the sky it is shown under decides: which of the placed modules that
/// follow the sky are away, each by its place among them with the sign standing for it, and
/// which shares of each spawner hold.
#[derive(Clone, Default, PartialEq, Eq)]
struct BySky {
    placed: Vec<(usize, bool, Option<PropId>)>,
    spawns: HashMap<String, Vec<bool>>,
}

impl BySky {
    fn of(sky: &ShownSky, frame: &AreaFrame) -> BySky {
        BySky {
            placed: frame
                .sky_followers()
                .iter()
                .filter_map(|&index| {
                    let placed = &frame.picture.placed[index];
                    let following = sky.standing(&frame.reader, &placed.module)?;
                    Some((index, following.away, following.sign))
                })
                .collect(),
            spawns: stocked_of(frame)
                .filter(|(_, _, stocked)| {
                    let mut waves = stocked.spawner.waves();
                    waves.any(Population::follows_sky)
                })
                .map(|(pointer, _, stocked)| {
                    let shares = stocked.spawner.shares();
                    (
                        pointer.to_owned(),
                        shares.map(|share| sky.spawns(share)).collect(),
                    )
                })
                .collect(),
        }
    }
}

/// A rig of the cast, with the middle of its body and how far across it is.
#[derive(Clone)]
struct Standing {
    actor: StandingActor,
    middle: DVec3,
    extent: Meters,
}

/// Everyone the scene may stand under the sky it is shown under: each resident that is there,
/// the sign of each that is away, each object the sky shows, and each spawner whose preview
/// shows, over the ground it draws its places from.
fn cast_spots(view: &AreaViewState, frame: &AreaFrame, by_sky: &BySky) -> Vec<CastSpot> {
    let content = &frame.content;
    let figure = |npc: engine::systems::npc::NpcId| {
        let npc = frame
            .reader
            .path_of(npc)
            .and_then(|npc| content.by_path::<NpcDef>(npc))?;
        let body = ActorModel::get(content, npc.get(content).appearance(content).body).hitbox();
        Some(Meters(body.height.0.max(body.radius.0 * 2.0)))
    };
    let model = |prop: PropId| {
        let models = content.built::<GltfInfos>();
        let bounds = models
            .0
            .get(&prop.get(content).model.as_ref()?.path())?
            .bounds;
        Some(Meters(f64::from((bounds.max - bounds.min).max_element())))
    };
    let mut spots = Vec::new();
    for (index, placed) in frame.picture.placed.iter().enumerate() {
        let followed = by_sky.placed.iter().find(|(at, ..)| *at == index);
        let spot = match (&placed.module, followed) {
            (LaidModule::Resident(resident), Some((_, true, sign))) => {
                sign.and_then(model).map(|extent| (resident.at, extent))
            }
            (LaidModule::Resident(resident), _) => {
                figure(resident.npc).map(|extent| (resident.at, extent))
            }
            (LaidModule::Object(object), Some((_, false, _))) => object
                .look
                .and_then(|look| frame.reader.path_of(look))
                .and_then(|look| content.by_path::<PropDef>(look))
                .and_then(model)
                .map(|extent| (object.shape.center(), extent)),
            _ => None,
        };
        if let Some((at, extent)) = spot {
            spots.push(CastSpot {
                ground: Rect::new(at, Size::zero()),
                extent,
                who: CastWho::Placed(index),
            });
        }
    }
    for (pointer, module, stocked) in stocked_of(frame) {
        let preview = view.life_previews.get(pointer);
        if frame.flags.hidden(pointer) || preview.is_some_and(|preview| preview.hidden) {
            continue;
        }
        let extent = stocked
            .spawner
            .shares()
            .filter_map(|share| match share.what {
                Spawns::Npc { npc } => figure(npc),
                Spawns::Resource { resource } => model(resource),
            })
            .fold(Meters(0.0), |most, extent| Meters(most.0.max(extent.0)));
        spots.push(CastSpot {
            ground: stocked.ground.bounds,
            extent,
            who: CastWho::Stocked(pointer.to_owned(), module),
        });
    }
    spots
}

/// What `spot` stands: a resident at its spot in its pose or the sign of one that is away, an
/// object as the prop it looks like, or what a spawner's preview stands on its place `place`.
fn stand_spot(
    spot: &CastSpot,
    place: usize,
    previews: &HashMap<String, PreviewPlaces>,
    frame: &AreaFrame,
    by_sky: &BySky,
) -> CastMade {
    let content = &frame.content;
    let area = frame.area();
    let resolve = |npc: engine::systems::npc::NpcId| {
        frame
            .reader
            .path_of(npc)
            .and_then(|npc| content.by_path::<NpcDef>(npc))
    };
    let stand = |npc: engine::systems::npc::NpcId, at: Pos<Meters>, facing: Degrees, pose| {
        let def = npc.get(content);
        let model = ActorModel::get(content, def.appearance(content).body);
        let ground = area.heights.height_at(at);
        let body = model.hitbox();
        let hands = held::listed(content, model.hands().len(), &def.held).hands;
        let stance = stance::of_hands(content, &hands);
        let clip = StageClip::played(
            model.rig(),
            model.standing_clip(stance, &Motion::Action(Action::Idle), pose),
        );
        Standing {
            middle: DVec3::new(at.x, ground.0 + body.height.0 / 2.0, at.y),
            extent: Meters(body.height.0.max(body.radius.0 * 2.0)),
            actor: StandingActor {
                body: model.dressed(&look(content, &def.appearance(content), &BTreeMap::new())),
                clip: Some(clip),
                place: WorldPlace {
                    rotation: facing_rotation(facing.radians()),
                    ..WorldPlace::at(at, ground)
                },
                held: None,
                crossed: Vec::new(),
                props: super::stage::props(content, model, model.hands(), &hands),
                layers: None,
            },
        }
    };
    let stand_prop = |prop: PropId, at: Pos<Meters>, yaw: Degrees| Ghost {
        prop,
        place: area.snap_surfaces.stand(
            (&area.heights, &area.liquid),
            &PropPlacement {
                prop,
                at,
                yaw,
                scale: 1.0,
                rise: Meters::default(),
            },
        ),
    };
    let rig = |standing: Option<Standing>| standing.map_or(CastMade::Nothing, CastMade::Rig);
    let model = |ghost: Option<Ghost>| ghost.map_or(CastMade::Nothing, CastMade::Model);
    match &spot.who {
        CastWho::Placed(index) => {
            let followed = by_sky.placed.iter().find(|(at, ..)| at == index);
            match (&frame.picture.placed[*index].module, followed) {
                (LaidModule::Resident(resident), Some((_, true, sign))) => {
                    model(sign.map(|sign| {
                        stand_prop(sign, resident.at, absence::sign_yaw(resident.facing))
                    }))
                }
                (LaidModule::Resident(resident), _) => rig(resolve(resident.npc)
                    .map(|npc| stand(npc, resident.at, resident.facing, resident.pose))),
                (LaidModule::Object(object), Some((_, false, _))) => model(
                    object
                        .look
                        .and_then(|look| frame.reader.path_of(look))
                        .and_then(|look| content.by_path::<PropDef>(look))
                        .map(|look| stand_prop(look, object.shape.center(), object.yaw)),
                ),
                _ => CastMade::Nothing,
            }
        }
        CastWho::Stocked(pointer, _) => {
            let stands = previews
                .get(pointer)
                .and_then(|kept| kept.places.get(place));
            match stands {
                Some(&PreviewPlace {
                    what: Spawns::Npc { npc },
                    at,
                }) => rig(resolve(npc).map(|npc| {
                    stand(
                        npc,
                        at,
                        Degrees(((at.x * 37.0 + at.y * 91.0) % 360.0).abs() as f32),
                        engine::systems::actor::Pose::Idle,
                    )
                })),
                Some(&PreviewPlace {
                    what: Spawns::Resource { resource },
                    at,
                }) => CastMade::Model(Ghost {
                    prop: resource,
                    place: WorldPlace::at(at, area.heights.height_at(at)),
                }),
                None => CastMade::Nothing,
            }
        }
    }
}

/// The places the preview of `spawner` at `pointer` stands on, as last worked out. Where what
/// they were worked out for changed they are worked out anew off the frame, the last ones
/// standing until the new ones are in.
#[expect(
    clippy::too_many_arguments,
    reason = "what a preview's places are told by"
)]
fn preview_of<'a>(
    work: &Work,
    previews: &'a mut HashMap<String, PreviewPlaces>,
    frame: &AreaFrame,
    generation: u64,
    pointer: &str,
    stocked: &Stocked,
    seed: u64,
    holds: Option<&Vec<bool>>,
    sky: &ShownSky,
) -> &'a PreviewPlaces {
    let fresh = previews.get(pointer).is_some_and(|kept| {
        (
            kept.generation,
            &kept.stocked,
            kept.seed,
            kept.holds.as_ref(),
        ) == (generation, stocked, seed, holds)
    });
    if !fresh {
        let (area, drawn) = (frame.picture.area.clone(), stocked.clone());
        let holding: Vec<SpawnShare> = stocked
            .spawner
            .shares()
            .filter(|share| sky.spawns(share))
            .cloned()
            .collect();
        let working = work.spawn(&PREVIEWING, async move {
            life::preview_places(&area, &drawn, seed, |share| holding.contains(share))
        });
        let stood = previews.remove(pointer);
        previews.insert(
            pointer.to_owned(),
            PreviewPlaces {
                generation,
                stocked: stocked.clone(),
                seed,
                holds: holds.cloned(),
                places: stood
                    .as_ref()
                    .map_or_else(|| Arc::new([]) as Arc<[_]>, |stood| stood.places.clone()),
                revision: stood.map_or(0, |stood| stood.revision),
                working: Some(working),
            },
        );
    }
    let kept = previews
        .get_mut(pointer)
        .expect("the preview was just kept");
    if let Some(places) = kept.working.as_mut().and_then(check_ready) {
        kept.places = places.into();
        kept.revision += 1;
        kept.working = None;
    }
    kept
}

/// Everything the scene of the frame's picture keeps stocked itself, rather than through a
/// copy: each by the pointer of its node and its place among the placed modules.
fn stocked_of<'a>(frame: &'a AreaFrame) -> impl Iterator<Item = (&'a str, u32, &'a Stocked)> + 'a {
    frame
        .picture
        .area
        .all_stocked()
        .filter_map(|(module, stocked)| {
            let placed = frame.picture.placed.get(module as usize)?;
            placed
                .chain
                .is_empty()
                .then_some((placed.origin.as_str(), module, stocked))
        })
}

/// How far `at` lies from `ground`, nothing inside it.
fn away(ground: Rect<Meters>, at: Pos<Meters>) -> f64 {
    let (least, most) = (ground.min(), ground.max());
    let outside = |at: f64, least: f64, most: f64| (least - at).max(at - most).max(0.0);
    outside(at.x, least.x, most.x).hypot(outside(at.y, least.y, most.y))
}

/// Whether a body `extent` across with its middle at `middle` shows in `view` tall enough to make
/// out as a figure: one smaller is left unstood, as the rigs a cast animates cost alike however
/// few pixels they cover.
fn in_sight(view: &View, middle: bevy::math::Vec3, extent: Meters) -> bool {
    let across =
        extent.0 as f32 * view.pixels_per_meter(Meters(f64::from(middle.distance(view.eye()))));
    let viewport = view.viewport();
    let reach = across / 2.0;
    across >= CAST_PIXELS
        && view.project(middle).is_some_and(|window| {
            (-reach..=viewport.x + reach).contains(&window.x)
                && (-reach..=viewport.y + reach).contains(&window.y)
        })
}

/// How many pixels tall the cast's figures must show to stand in the view.
const CAST_PIXELS: f32 = 16.0;

/// Says what locks the module under the pointer, since a click passes through it.
fn locked_tip(editor: &Editor, view_key: &str, frame: &AreaFrame) {
    if editor.views.area.view(view_key).draws() {
        return;
    }
    let Some(locked) = frame.locked_hit() else {
        return;
    };
    let by = std::iter::successors(Some(locked.clone()), |id| {
        Some(scene_tree::parent_id(id)).filter(|parent| !parent.is_empty())
    })
    .find(|id| frame.flags.row(id).locked == flags::Flag::Own)
    .filter(|id| *id != locked)
    .and_then(|id| {
        frame
            .scene_node(&id)
            .map(|node| shapes::node_label(node, frame.reader.as_ref()))
    });
    let what = frame
        .module(&locked)
        .map(|module| shapes::label(module, frame.reader.as_ref()))
        .unwrap_or_default();
    let text = match by {
        Some(folder) => format!("{what} is locked by {folder}: a click selects what's under it"),
        None => format!("{what} is locked: a click selects what's under it"),
    };
    frame.response.clone().on_hover_text_at_pointer(text);
}

/// What a view shows of its bundle: the scene as the editor holds it, the picture it makes with
/// what is hidden left out, and the copies being edited in place.
#[derive(Clone)]
pub struct AreaSnapshot {
    pub content: Content,
    pub bundle: String,
    parts: SnapshotParts,
    /// Whether the bundle's files changed since and are being read again: an edit begun on it
    /// waits until they are read.
    pub behind: bool,
}

impl Deref for AreaSnapshot {
    type Target = SnapshotParts;

    fn deref(&self) -> &SnapshotParts {
        &self.parts
    }
}

#[derive(Clone)]
struct SnapshotCache {
    generation: u64,
    revision: u64,
    show_only: Option<String>,
    in_place: Vec<String>,
    snapshot: SnapshotParts,
}

#[derive(Clone)]
pub struct SnapshotParts {
    /// Made anew only when what the snapshot holds is, so what is found from it may be kept
    /// until this changes: a number no other snapshot nor any stroke's revision has.
    pub made: u64,
    pub pictured: Pictured,
    pub picture: Arc<Picture>,
    /// The bundle's scene as its files read now, its ids those of `reader`.
    pub doc: Arc<SceneDoc>,
    pub reader: Arc<FolderReader>,
    pub flags: Arc<SceneFlags>,
    /// The rows hidden and locked in each scene of the tree: the bundle's own, then that of each
    /// copy edited in place.
    flagged: Vec<SceneRows>,
    /// The row asked to show alone, when one is.
    shown_only: Option<String>,
    pub in_place: Arc<[placement::PlacedCopy]>,
    pub copy_bounds: Arc<HashMap<String, Rect<Meters>>>,
    mapped: Arc<Mapped>,
}

/// What the map works out of the bundle's modules as it first asks: where each lies on the
/// ground, and every module that takes room filed by where it does, with how the pointer finds it.
struct Mapped {
    work: Work,
    content: Content,
    footings: Derived<Option<Footing>>,
    placed: OnceLock<Placed>,
    /// Whether `placed` is being worked out off the frame.
    placing: AtomicBool,
    /// The places among the picture's modules of its residents and objects, which may follow
    /// the sky.
    sky_followers: OnceLock<Vec<usize>>,
}

/// The modules that take room on the map, filed by the room they take, and the heights between
/// which their bodies stand.
struct Placed {
    grid: NodeGrid<MapTarget>,
    /// Those of them the map draws whether or not anything asks for them.
    drawn_unasked: NodeGrid<()>,
    floor: f64,
    ceiling: f64,
}

/// How the pointer finds a module on the map. It holds nothing of the ground the module stands
/// on: that is read where a pick or the view comes to it, so filing a scene's modules reads no
/// ground, however much of it they lie on.
struct MapTarget {
    /// Whether the pointer may pick it at all.
    selectable: bool,
    /// How high it stands over the ground under its bounds, for a pick to catch it above the
    /// ground: nothing for what lies flat.
    stands: f64,
    shown: bool,
    locked: bool,
}

pub struct AreaFrame<'a> {
    pub snapshot: AreaSnapshot,
    pub canvas: AreaCanvas,
    pub pointer: Option<Pos2>,
    pub pointer_ground: Option<Pos<Meters>>,
    /// What the world last found in the picture, where it looked.
    picked: Option<StagePick>,
    /// The ground the viewport last drew the scene over, once it has.
    drawn_over: Option<Rect<Meters>>,
    pixels_per_point: f32,
    pub response: &'a egui::Response,
    pub labels: AreaLabels,
}

impl Deref for AreaFrame<'_> {
    type Target = AreaSnapshot;

    fn deref(&self) -> &AreaSnapshot {
        &self.snapshot
    }
}

impl AreaSnapshot {
    /// The snapshot of an open view, made again when the files, the content or the view's flags
    /// change. Its picture is drawn again only when the content or what's hidden changes, and its
    /// scene read again only when its own file changes, so a change to the scene shows without
    /// waiting for the folder to load again.
    pub(crate) fn for_view(editor: &mut Editor, view_key: &str) -> Option<Self> {
        let project = editor.project.as_ref()?;
        let content = project.content.clone()?;
        let generation = project.generation;
        let revision = project.files.revision();
        let view = editor.views.area.views.get(view_key)?;
        let bundle = view.bundle.clone();
        if view.cache.is_none() && !nodes::read_yet(project, &bundle) {
            return None;
        }
        let alike = view
            .cache
            .as_ref()
            .filter(|cache| cache.show_only == view.show_only && cache.in_place == view.in_place);
        let current = alike.filter(|cache| cache.generation == generation);
        let mut behind = false;
        let as_flagged =
            |parts: &SnapshotParts| parts.flagged == flagged_rows(editor, &bundle, &parts.in_place);
        let parts = match current
            .filter(|cache| cache.revision == revision && as_flagged(&cache.snapshot))
        {
            Some(cache) => cache.snapshot.clone(),
            // The bundle's files changed and it is read again off the frame; until it is, the
            // view goes on showing it as it was.
            None if !nodes::read_yet(project, &bundle)
                && let Some(cache) = &view.cache =>
            {
                behind = true;
                cache.snapshot.clone()
            }
            None => {
                let drawn = alike.map(|cache| Drawn {
                    parts: cache.snapshot.clone(),
                    same_content: cache.generation == generation,
                });
                let show_only = view.show_only.clone();
                let path = view.in_place.clone();
                let def = nodes::bundle_of(editor, &bundle)?;
                let drawn_doc = drawn.as_ref().map(|drawn| &drawn.parts.doc);
                let doc = match drawn_doc {
                    Some(doc) if doc.bundle().same(&def) => doc.clone(),
                    Some(doc) if doc.bundle().same_scene(&def) => Arc::new(doc.reading(def)),
                    _ => match editor
                        .views
                        .area
                        .view_mut(view_key)
                        .doc_of(&editor.work, def)
                    {
                        Some(doc) => doc,
                        // Until the document is worked out, the view goes on showing the scene
                        // as it was.
                        None => {
                            let cache = editor.views.area.view(view_key).cache.as_ref()?;
                            let parts = cache.snapshot.clone();
                            return Some(Self::from_parts(content, bundle, parts, true));
                        }
                    },
                };
                let made = SnapshotParts::read(
                    editor,
                    &content,
                    &bundle,
                    (&path, show_only.as_deref()),
                    doc,
                    drawn.as_ref(),
                );
                let view = editor.views.area.view_mut(view_key);
                let Some(parts) = made else {
                    view.in_place.clear();
                    view.cache = None;
                    return None;
                };
                if parts.in_place.len() != path.len() {
                    view.in_place.truncate(parts.in_place.len());
                }
                let drawn = view.cache.replace(SnapshotCache {
                    generation,
                    revision,
                    show_only,
                    in_place: view.in_place.clone(),
                    snapshot: parts.clone(),
                });
                crate::project::drop_in_background(drawn);
                parts
            }
        };
        Some(Self::from_parts(content, bundle, parts, behind))
    }

    /// The snapshot of `bundle`, through its view when one is open.
    pub fn for_bundle(editor: &mut Editor, bundle: &str) -> Option<Self> {
        let key = view_key(bundle);
        if editor.views.area.views.contains(&key) {
            return Self::for_view(editor, &key);
        }
        let content = editor.project.as_ref()?.content.clone()?;
        let doc = Arc::new(SceneDoc::of(nodes::bundle_of(editor, bundle)?));
        let parts = SnapshotParts::read(editor, &content, bundle, (&[], None), doc, None)?;
        Some(Self::from_parts(content, bundle.to_owned(), parts, false))
    }

    fn from_parts(content: Content, bundle: String, parts: SnapshotParts, behind: bool) -> Self {
        Self {
            content,
            bundle,
            parts,
            behind,
        }
    }

    pub fn area(&self) -> &area::Area {
        &self.picture.area
    }

    /// The area this is the view of, when it is one.
    pub fn area_id(&self) -> Option<AreaId> {
        match self.pictured {
            Pictured::Area(id) => Some(id),
            _ => None,
        }
    }

    pub fn size(&self) -> Size<Meters> {
        self.area().size
    }

    /// What the view opens on: the whole of an area, and what a saved group holds, which lies in
    /// the middle of ground far wider than it.
    fn framed(&self) -> Rect<Meters> {
        let whole = self.size().bounds();
        if !matches!(self.pictured, Pictured::Group(_)) {
            return whole;
        }
        let held = (self
            .doc
            .modules()
            .filter_map(|module| self.bounds_of(module)))
        .reduce(|one, other| one.union(&other));
        held.unwrap_or(Rect::new(area::GROUP_FOOT, Size::zero()))
            .inflate(ROUND_A_GROUP.0, ROUND_A_GROUP.0)
    }

    pub(crate) fn in_map(&self, ground: Pos<Meters>) -> bool {
        self.size().bounds().contains(ground)
    }

    /// The bundle's own scene, as its files read now.
    pub fn nodes(&self) -> &[SceneNode] {
        self.doc.nodes()
    }

    /// The node of the scene a tree row stands for, through the copies edited in place.
    pub(crate) fn scene_node(&self, id: &str) -> Option<&SceneNode> {
        let mut levels = id.split("/in/");
        let top = levels.next()?;
        let mut node = self.doc.at(top)?;
        for (pointer, place) in levels.zip(self.in_place.iter()) {
            node = nodes::node(&place.def.children, &format!("/{pointer}"))?;
        }
        Some(node)
    }

    /// How many modules the folder of the tree row `id` holds, however deep.
    pub(crate) fn count_inside(&self, id: &str) -> usize {
        if !id.contains("/in/") {
            return self.doc.id(id).map_or(0, |id| self.doc.inside(id));
        }
        let mut count = 0;
        if let Some(node) = self.scene_node(id) {
            nodes::walk(node.children(), &mut |_, child| {
                count += usize::from(!nodes::is_group(child));
            });
        }
        count
    }

    pub fn module(&self, pointer: &str) -> Option<&AreaModule> {
        self.doc.module_at(pointer).map(|module| module.module)
    }

    pub fn module_bounds(&self, pointer: &str) -> Option<Rect<Meters>> {
        self.bounds_of(self.doc.module_at(pointer)?)
    }

    /// Where `module`, one of the bundle's own, takes room on the map.
    pub(crate) fn bounds_of(&self, module: DocModule) -> Option<Rect<Meters>> {
        let placed = match module.module {
            AreaModule::Group(_) => self.copy_bounds.get(module.pointer).copied(),
            _ => None,
        };
        shapes::bounds(module.module, placed)
    }

    /// Where `module`, one of the bundle's own, lies on the ground, when it takes room.
    pub(crate) fn footing(&self, module: DocModule) -> Option<&Footing> {
        let mapped = &self.mapped;
        mapped
            .footings
            .get(module.id, || {
                let bounds = self.bounds_of(module)?;
                Some(Footing::of(
                    &mapped.content,
                    &self.reader,
                    module.module,
                    bounds,
                ))
            })
            .and_then(Option::as_ref)
    }

    /// The places among the picture's modules of its residents and objects.
    fn sky_followers(&self) -> &[usize] {
        self.mapped.sky_followers.get_or_init(|| {
            self.picture
                .placed
                .iter()
                .enumerate()
                .filter(|(_, placed)| {
                    matches!(
                        placed.module,
                        LaidModule::Resident(_) | LaidModule::Object(_)
                    )
                })
                .map(|(index, _)| index)
                .collect()
        })
    }

    /// Whether the map draws `module`.
    pub(crate) fn shown(&self, module: DocModule) -> bool {
        !self.flags.hidden(module.pointer)
    }

    /// Every module of the bundle that takes room on the map within `reach`, in no order.
    pub(crate) fn placed_within(&self, reach: Rect<Meters>) -> impl Iterator<Item = DocModule<'_>> {
        self.placed_now()
            .grid
            .within(reach)
            .filter_map(|(id, _, _)| self.doc.doc_module(*id))
    }

    /// Every module of the bundle within `reach` the map draws whether or not anything asks for
    /// it, in no order.
    pub(crate) fn drawn_unasked_within(
        &self,
        reach: Rect<Meters>,
    ) -> impl Iterator<Item = DocModule<'_>> {
        self.placed()
            .into_iter()
            .flat_map(move |placed| placed.drawn_unasked.within(reach))
            .filter_map(|(id, _, _)| self.doc.doc_module(*id))
    }

    /// Whether the map lets the pointer at the module: not hidden, not locked, and not outside the
    /// placement edited in place.
    pub(crate) fn pickable(&self, pointer: &str) -> bool {
        !self.flags.hidden(pointer) && !self.flags.locked(pointer) && self.in_place.is_empty()
    }

    /// The module under `ground`, the smallest when several cover it.
    pub fn hit(&self, ground: Pos<Meters>) -> Option<String> {
        if !self.in_place.is_empty() {
            return None;
        }
        self.smallest_at(self.placed_now(), ground, false)
    }

    /// The module the pointer at `screen` picks: the one standing the prop the picture shows there,
    /// else the nearest one whose standing body the pointer's ray passes through, else the smallest
    /// one covering the ground under it.
    fn hit_at<'a>(
        &'a self,
        placed: impl FnOnce() -> Option<&'a Placed>,
        canvas: &AreaCanvas,
        screen: Pos2,
        ground: Option<Pos<Meters>>,
        stage: Option<&StagePick>,
    ) -> Option<String> {
        if !self.in_place.is_empty() {
            return None;
        }
        let shown = stage
            .and_then(|stage| stage.origin.as_deref())
            .filter(|origin| self.doc.module_at(origin).is_some() && self.pickable(origin));
        if let Some(origin) = shown {
            return Some(origin.to_owned());
        }
        let placed = placed()?;
        let standing = self.entered(placed, canvas.origin().ray(canvas.ray(screen)));
        standing.or_else(|| self.smallest_at(placed, ground?, false))
    }

    /// The nearest module the map shows and lets the pointer at whose standing body `ray` enters:
    /// looked for along where the ray passes over the ground between the highest any body stands
    /// and the lowest ground, a step at a time, nearest first.
    fn entered(&self, placed: &Placed, ray: WorldRay) -> Option<String> {
        let bounds = self.size().bounds();
        let (from, to) = slab_span(
            ray,
            DVec3::new(bounds.min_x(), placed.floor, bounds.min_y()),
            DVec3::new(bounds.max_x(), placed.ceiling, bounds.max_y()),
        )?;
        let along = ray.direction.xz().length();
        let step = if along < 1e-3 {
            to - from
        } else {
            PICK_STEP.0 / along
        };
        let ground_at = |t: f64| ray.landing(t);
        let heights = self.picture.area.heights.at_hand();
        let mut best: Option<(f64, NodeId)> = None;
        let mut start = from;
        while start <= to {
            let end = (start + step).min(to);
            let (a, b) = (ground_at(start), ground_at(end));
            let reach = Rect::from_points([a, b]);
            // A body is told from the ray's start no finer than the ground under it is drawn
            // from there, so a pick along a far ray makes no ground the view doesn't show.
            let spacing = Meters(end / PICK_FINENESS);
            for (id, bounds, target) in placed.grid.within(reach) {
                if !target.selectable || !target.shown || target.locked || target.stands <= 0.0 {
                    continue;
                }
                let body = StandingBox::on(
                    |at| heights.height_at_spacing(at, spacing),
                    *bounds,
                    target.stands,
                );
                let Some(entered) = body.entered_by(ray) else {
                    continue;
                };
                if best.is_none_or(|(nearest, _)| entered < nearest) {
                    best = Some((entered, *id));
                }
            }
            if best.is_some_and(|(nearest, _)| nearest <= end) || end >= to {
                break;
            }
            start = end;
        }
        best.and_then(|(_, id)| self.doc.pointer(id))
            .map(str::to_owned)
    }

    /// The smallest module the map shows under `ground`, among the locked ones or the others.
    fn smallest_at(&self, placed: &Placed, ground: Pos<Meters>, locked: bool) -> Option<String> {
        placed
            .grid
            .at(ground)
            .filter(|(_, _, target)| target.selectable && target.shown && target.locked == locked)
            .min_by(|a, b| a.1.area().total_cmp(&b.1.area()))
            .and_then(|(id, _, _)| self.doc.pointer(*id))
            .map(str::to_owned)
    }

    /// The modules the selection `parts` takes on the map: those selected, and every visible,
    /// unlocked module inside a selected folder, in tree order.
    pub fn selected_modules(&self, parts: &HashSet<String>) -> Vec<String> {
        let mut taken: Vec<DocModule> = Vec::new();
        for part in parts {
            let Some(id) = self.doc.id(part) else {
                continue;
            };
            match self.doc.doc_module(id) {
                Some(module) => taken.push(module),
                None => taken.extend(
                    self.doc
                        .modules_under(id)
                        .filter(|module| self.pickable(module.pointer)),
                ),
            }
        }
        taken.sort_by_key(|module| module.id);
        taken.dedup_by_key(|module| module.id);
        taken
            .into_iter()
            .map(|module| module.pointer.to_owned())
            .collect()
    }

    /// The box around what the selected folders of `parts` hold on the map, with the label of the
    /// first, when a folder is selected.
    pub fn folder_box(&self, parts: &HashSet<String>) -> Option<(Rect<Meters>, String)> {
        let folders: Vec<NodeId> = parts
            .iter()
            .filter_map(|part| self.doc.id(part))
            .filter(|&id| self.doc.node(id).is_some_and(nodes::is_group))
            .collect();
        let first = folders
            .iter()
            .min_by_key(|&&id| self.doc.pointer(id))
            .and_then(|&id| self.doc.node(id))?;
        let label = shapes::node_label(first, self.reader.as_ref());
        let bounds = folders
            .iter()
            .flat_map(|&folder| self.doc.modules_under(folder))
            .filter(|module| self.pickable(module.pointer) && is_selectable(module.module))
            .filter_map(|module| self.bounds_of(module))
            .reduce(|a, b| a.union(&b))?;
        Some((bounds, label))
    }

    /// The names things take in the bundle: its own, as the editor holds them, and those its
    /// copies bring.
    pub(crate) fn object_names(&self) -> HashSet<String> {
        let own = self
            .doc
            .of_kind(AreaModuleKind::Thing)
            .filter_map(|module| match module.module {
                AreaModule::Thing(thing) => thing.name.clone(),
                _ => None,
            });
        own.chain(warps::object_names(&self.picture.placed))
            .collect()
    }

    /// Whether the map of the scene is worked out: until it is, off the frame, the stage marks
    /// and picks nothing of it.
    pub fn mapped(&self) -> bool {
        self.placed().is_some()
    }

    /// The locked module under `ground` a click passes through, for the tip that says what locks
    /// it; none until the map is worked out.
    pub(crate) fn locked_hit_at(&self, ground: Pos<Meters>) -> Option<String> {
        self.smallest_at(self.placed()?, ground, true)
    }

    /// What the map finds where, once it is worked out: none until then, while it is worked out
    /// off the frame, so a frame never waits on mapping a scene that just changed.
    fn placed(&self) -> Option<&Placed> {
        if let Some(placed) = self.mapped.placed.get() {
            return Some(placed);
        }
        if !self.mapped.placing.swap(true, Ordering::AcqRel) {
            let parts = self.clone();
            self.mapped
                .work
                .spawn(&MAPPING, async move {
                    parts.placed_now();
                })
                .detach();
        }
        None
    }

    /// What the map finds where, worked out now if it isn't yet: for an act that must know.
    fn placed_now(&self) -> &Placed {
        self.mapped.placed.get_or_init(|| {
            let area = &self.picture.area;
            let modules: Vec<DocModule> = self.doc.modules().collect();
            let placed: Vec<(DocModule, Rect<Meters>)> = modules
                .par_iter()
                .filter_map(|&module| Some((module, self.bounds_of(module)?)))
                .collect();
            let targets: Vec<(NodeId, Rect<Meters>, MapTarget)> = placed
                .par_iter()
                .map(|&(module, bounds)| {
                    let target = MapTarget {
                        selectable: is_selectable(module.module),
                        stands: standing_height(&self.mapped.content, &self.reader, module.module),
                        shown: !self.flags.hidden(module.pointer),
                        locked: self.flags.locked(module.pointer),
                    };
                    (module.id, bounds, target)
                })
                .collect();
            let grid = NodeGrid::new(targets);
            let drawn_unasked = NodeGrid::new(
                placed
                    .iter()
                    .filter(|(module, _)| {
                        !self.flags.hidden(module.pointer)
                            && overlays::drawn_unasked(self, module.module)
                    })
                    .map(|&(module, bounds)| (module.id, bounds, ())),
            );
            let range = area.heights.relief();
            let tallest = grid
                .iter()
                .map(|(_, _, target)| target.stands)
                .fold(0.0, f64::max);
            Placed {
                grid,
                drawn_unasked,
                floor: range.lowest.0,
                ceiling: range.highest.0 + tallest,
            }
        })
    }
}

/// How far along the ground a pick looks at a time.
const PICK_STEP: Meters = Meters(32.0);

/// How many times farther along its ray than the ground's samples lie apart a pick reads the
/// ground under a body: about what a pixel takes in from there.
const PICK_FINENESS: f64 = 512.0;

/// Where along `ray` it is within the box from `min` to `max`: from where it enters, or its start
/// when it starts inside, to where it leaves.
fn slab_span(ray: WorldRay, min: DVec3, max: DVec3) -> Option<(f64, f64)> {
    let (mut enter, mut exit) = (0.0f64, f64::INFINITY);
    for axis in 0..3 {
        let (origin, direction) = (ray.origin[axis], ray.direction[axis]);
        if direction.abs() < 1e-6 {
            if origin < min[axis] || origin > max[axis] {
                return None;
            }
            continue;
        }
        let t1 = (min[axis] - origin) / direction;
        let t2 = (max[axis] - origin) / direction;
        enter = enter.max(t1.min(t2));
        exit = exit.min(t1.max(t2));
    }
    (enter <= exit).then_some((enter, exit))
}

impl SnapshotParts {
    /// The snapshot of `bundle` as its files read now, its scene's document `doc`, entered at
    /// `in_place` and showing `show_only` alone. Of `drawn`, made with the same rows asked to
    /// show alone, it keeps what the scene's rows show, and, made from the same content, the
    /// picture when the same rows are hidden and what the map worked out when it keeps both.
    fn read(
        editor: &Editor,
        content: &Content,
        bundle: &str,
        (in_place, show_only): (&[String], Option<&str>),
        doc: Arc<SceneDoc>,
        drawn: Option<&Drawn>,
    ) -> Option<SnapshotParts> {
        let same_content = drawn.is_some_and(|drawn| drawn.same_content);
        let drawn = drawn.map(|drawn| &drawn.parts);
        let pictured = match table_of(bundle)? {
            AreaDef::TABLE => Pictured::Area(content.by_path::<AreaDef>(bundle)?),
            GroupDef::TABLE => Pictured::Group(content.by_path::<GroupDef>(bundle)?),
            _ => return None,
        };
        let reader = editor.reader()?;
        let in_place: Arc<[placement::PlacedCopy]> =
            placement::resolve_in_place(editor, doc.nodes(), in_place)
                .unwrap_or_default()
                .into();
        let flagged = flagged_rows(editor, bundle, &in_place);
        let flags = match drawn.filter(|drawn| {
            drawn.doc.reads_as(&doc)
                && drawn.flagged == flagged
                && drawn.shown_only.as_deref() == show_only
                && same_places(&drawn.in_place, &in_place)
        }) {
            Some(drawn) => drawn.flags.clone(),
            None => {
                let copies = in_place.iter().enumerate().map(|(depth, place)| {
                    let under = place_id(&in_place[..=depth]);
                    (under, place.def.children.as_slice())
                });
                let levels: Vec<SceneLevel> = iter::once((String::new(), doc.nodes()))
                    .chain(copies)
                    .zip(flagged.iter().cloned())
                    .map(|((under, scene), flagged)| SceneLevel {
                        under,
                        scene,
                        flagged,
                    })
                    .collect();
                Arc::new(SceneFlags::of(&levels, show_only))
            }
        };
        let drawn_alike = drawn.filter(|drawn| same_content && drawn.flags.hides_alike(&flags));
        let (picture, copy_bounds) = match drawn_alike {
            Some(drawn) => (drawn.picture.clone(), drawn.copy_bounds.clone()),
            None => {
                let keep = |path: &[&str]| flags.keep(path);
                let kept = if flags.any_hidden() {
                    area::Kept::Only(&keep)
                } else {
                    area::Kept::All
                };
                let picture = Arc::new(area::picture(content, pictured, kept)?);
                let copy_bounds = Arc::new(placement::copy_bounds(&picture.placed));
                (picture, copy_bounds)
            }
        };
        let mapped = match drawn_alike
            .filter(|drawn| Arc::ptr_eq(&drawn.doc, &doc) && Arc::ptr_eq(&drawn.picture, &picture))
        {
            Some(drawn) => drawn.mapped.clone(),
            None => Arc::new(Mapped {
                work: editor.work.clone(),
                content: content.clone(),
                footings: Derived::of(&doc),
                placed: OnceLock::new(),
                placing: AtomicBool::new(false),
                sky_followers: OnceLock::new(),
            }),
        };
        Some(SnapshotParts {
            made: brush::next_revision(),
            flagged,
            pictured,
            picture,
            doc,
            reader,
            flags,
            shown_only: show_only.map(str::to_owned),
            in_place,
            copy_bounds,
            mapped,
        })
    }
}

/// A snapshot drawn before, and whether it was made from the content loaded now.
struct Drawn {
    parts: SnapshotParts,
    same_content: bool,
}

/// What the user hid and locked in the scene of `bundle`, then in that of each copy edited in place.
fn flagged_rows(
    editor: &Editor,
    bundle: &str,
    in_place: &[placement::PlacedCopy],
) -> Vec<SceneRows> {
    let rows = editor.remembered().map(|game| &game.scene_rows);
    iter::once(bundle)
        .chain(in_place.iter().map(|place| place.group.as_str()))
        .map(|scene| rows.and_then(|rows| rows.get(scene)).cloned())
        .map(Option::unwrap_or_default)
        .collect()
}

/// Whether the copies edited in place along `a` and `b` are the same ones, each of the same read
/// of its saved group.
fn same_places(a: &[placement::PlacedCopy], b: &[placement::PlacedCopy]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.node == b.node && Arc::ptr_eq(&a.def, &b.def))
}

/// The tree row of the copy edited in place at the end of `chain`.
pub(super) fn place_id(chain: &[placement::PlacedCopy]) -> String {
    chain
        .iter()
        .map(|place| place.node.as_str())
        .collect::<Vec<_>>()
        .join("/in")
}

/// How tall a module stands over the ground, for picking it by its body: one who stands somewhere by
/// the hitbox of its npc, a thing that is used by its prop; nothing for the flat ones, nor for props, which the
/// picture itself picks.
fn standing_height(content: &Content, reader: &FolderReader, module: &AreaModule) -> f64 {
    let model_height = |prop: &str| {
        let prop = content.by_path::<PropDef>(prop)?;
        let bounds = content
            .built::<GltfInfos>()
            .0
            .get(&prop.get(content).model.as_ref()?.path())?
            .bounds;
        Some(f64::from(bounds.max.y - bounds.min.y))
    };
    match module {
        AreaModule::Thing(Thing {
            used: Some(_),
            prop,
            ..
        }) => prop
            .and_then(|prop| reader.path_of(prop))
            .and_then(model_height)
            .unwrap_or(0.0),
        AreaModule::Life(life) => shapes::standing(life)
            .and_then(|(npc, _)| reader.path_of(npc))
            .and_then(|npc| content.by_path::<NpcDef>(npc))
            .map_or(0.0, |npc| {
                ActorModel::get(content, npc.get(content).appearance(content).body)
                    .hitbox()
                    .height
                    .0
            }),
        _ => 0.0,
    }
}

impl AreaFrame<'_> {
    /// The ground the canvas may show, as far as the map goes: what lies between the eye and where
    /// the rays through the canvas's corners come down to the lowest ground, or the whole map when
    /// one of them never does.
    pub(crate) fn seen_ground(&self) -> Rect<Meters> {
        let map = self.size().bounds();
        let floor = self.area().heights.relief().lowest.0;
        let screen = self.canvas.screen;
        let told = self.canvas.origin();
        let mut seen = vec![told.ground_pos(self.canvas.view().eye())];
        for corner in [
            screen.left_top(),
            screen.right_top(),
            screen.left_bottom(),
            screen.right_bottom(),
        ] {
            let ray = told.ray(self.canvas.ray(corner));
            let (origin, direction) = (ray.origin, ray.direction);
            let along = (floor - origin.y) / direction.y;
            if direction.y > -1e-4 || along < 0.0 {
                return map;
            }
            let down = origin + direction * along;
            seen.push(Pos::new(down.x, down.z));
        }
        Rect::from_points(seen)
            .intersection(&map)
            .unwrap_or_else(|| Rect::new(map.min(), Size::new(0.0, 0.0)))
    }

    /// Every module that takes room on the map within the ground the viewport draws, near enough
    /// the eye for the room it takes to be told, in the order of their ids: none until the map
    /// has filed them. What the map works out of its modules a frame, it works out of these.
    pub(crate) fn told_in_sight(&self) -> Vec<DocModule<'_>> {
        let Some(placed) = self.placed() else {
            return Vec::new();
        };
        let view = self.canvas.view();
        let (told, lens, eye) = (self.canvas.origin(), view.lens(), view.eye());
        let mut ground = self.canvas.ground().reader();
        let mut seen: Vec<DocModule> = placed
            .grid
            .within(self.drawn_ground())
            .filter(|(_, bounds, _)| {
                let across = Meters(bounds.size.width.max(bounds.size.height));
                let reach = lens.shown_within(across).0;
                let middle = bounds.center();
                // Nothing is nearer the eye than it is along the ground, so the ground is read
                // only under what is near enough that way: little, and what the view shows.
                let flat = told.render_point(DVec3::new(middle.x, 0.0, middle.y));
                if f64::from(flat.xz().distance(eye.xz())) > reach {
                    return false;
                }
                let stands = DVec3::new(middle.x, ground.height_at(middle).0, middle.y);
                f64::from(told.render_point(stands).distance(eye)) <= reach
            })
            .filter_map(|(id, _, _)| self.doc.doc_module(*id))
            .collect();
        seen.sort_by_key(|module| module.id);
        seen
    }

    /// The ground the canvas shows things standing on: what it may show, as far as the viewport
    /// draws the scene.
    pub(crate) fn drawn_ground(&self) -> Rect<Meters> {
        let seen = self.seen_ground();
        match self.drawn_over {
            Some(drawn) => seen
                .intersection(&drawn)
                .unwrap_or_else(|| Rect::new(seen.origin, Size::zero())),
            None => seen,
        }
    }

    /// Where the scene being edited stands on the map, and how it is turned: the copy edited
    /// in place, or the bundle's own origin.
    pub fn origin(&self) -> (Pos<Meters>, Degrees) {
        match self.in_place.last() {
            Some(place) => (place.at, place.turn),
            None => (Pos::new(0.0, 0.0), Degrees::default()),
        }
    }

    /// The ground under where the button went down that began the drag starting now: a drag is
    /// known only once the pointer has moved some way from there, and it begins where it was
    /// pressed, not where it is known.
    pub(crate) fn press_ground(&self, ui: &Ui) -> Option<Pos<Meters>> {
        ui.input(|i| i.pointer.press_origin())
            .and_then(|at| self.canvas.to_ground(at))
            .or_else(|| self.drag_ground())
    }

    /// The ground under the pointer, or under where a drag began when the pointer has left the
    /// ground.
    pub(crate) fn drag_ground(&self) -> Option<Pos<Meters>> {
        self.pointer_ground.or_else(|| {
            self.response
                .interact_pointer_pos()
                .and_then(|p| self.canvas.to_ground(p))
        })
    }

    /// The module the pointer hovers over: by its standing body, else by the ground under it;
    /// none while the map of a scene that just changed is still being worked out.
    pub(crate) fn hit_pointer(&self) -> Option<String> {
        let screen = self.pointer?;
        self.snapshot.hit_at(
            || self.snapshot.placed(),
            &self.canvas,
            screen,
            self.pointer_ground,
            self.pick_near(screen),
        )
    }

    /// The module a press at `screen` picks, as [`AreaFrame::hit_pointer`] finds it, the map
    /// worked out first if need be.
    pub(crate) fn hit_screen(&self, screen: Pos2) -> Option<String> {
        self.snapshot.hit_at(
            || Some(self.snapshot.placed_now()),
            &self.canvas,
            screen,
            self.canvas.to_ground(screen),
            self.pick_near(screen),
        )
    }

    /// The pixel of the picture `screen` is over, none off the picture.
    pub(crate) fn pixel(&self, screen: Pos2) -> Option<UVec2> {
        let rect = self.canvas.screen;
        rect.contains(screen).then(|| {
            let at = (screen - rect.min) * self.pixels_per_point;
            UVec2::new(at.x as u32, at.y as u32)
        })
    }

    /// What the world last found in the picture, when it looked near `screen`.
    fn pick_near(&self, screen: Pos2) -> Option<&StagePick> {
        let pixel = self.pixel(screen)?;
        self.picked.as_ref().filter(|picked| {
            picked.at.as_ivec2().distance_squared(pixel.as_ivec2()) <= STAGE_SLACK * STAGE_SLACK
        })
    }

    /// The locked module a click under the pointer passes through.
    fn locked_hit(&self) -> Option<String> {
        self.snapshot.locked_hit_at(self.pointer_ground?)
    }
}

/// Whether a click on the map picks the module: never a life bound to no stretch of ground, nor a
/// place that covers ground every other module stands on with neither props nor fog of its own to
/// click.
fn is_selectable(module: &AreaModule) -> bool {
    match module {
        AreaModule::Life(life) => life.anchor().is_some(),
        AreaModule::Place(place) => {
            !place.outlines.is_empty() && (place.scatter.is_some() || place.fog.is_some())
        }
        _ => true,
    }
}

pub(crate) fn selected_parts(editor: &Editor, bundle: &str) -> HashSet<String> {
    selected_parts_of(editor, bundle)
        .into_iter()
        .cloned()
        .collect()
}

fn selected_parts_of<'a>(editor: &'a Editor, bundle: &str) -> Vec<&'a String> {
    if editor.selection.keys.iter().any(|k| k == bundle) {
        editor.selection.parts.iter().collect()
    } else {
        Vec::new()
    }
}

fn remember_camera(editor: &mut Editor, view_key: &str) {
    let view = editor.views.area.view(view_key);
    let (bundle, camera) = (view.bundle.clone(), view.camera);
    if let Some(game) = editor.remembered_mut() {
        game.cameras.insert(bundle, camera);
    }
}

pub(crate) fn open_area_at(editor: &mut Editor, area: &str, at: Pos<Meters>) {
    editor.open_page(EditorPage::Area {
        key: area.to_owned(),
    });
    let view = editor.views.area.ensure_view(area);
    view.camera.target = at;
    view.fitted = true;
}

/// Drops the selected nodes a change on disk took away; answers what was dropped, as the line says it.
pub fn drop_gone(editor: &mut Editor) -> Option<String> {
    let bundle = editor.selection.keys.first()?.clone();
    if !matches!(table_of(&bundle), Some(AreaDef::TABLE | GroupDef::TABLE)) {
        return None;
    }
    let read = nodes::bundle_of(editor, &bundle);
    let before = editor.selection.parts.len();
    editor.selection.parts.retain(|part| {
        read.as_ref()
            .is_some_and(|read| nodes::node(read.nodes(), part).is_some())
    });
    let gone = before - editor.selection.parts.len();
    let what = match (gone, editor.selection.parts.is_empty()) {
        (0, _) => return None,
        (1, true) => "the selected node is gone, so the selection was cleared".to_owned(),
        (n, true) => format!("the {n} selected nodes are gone, so the selection was cleared"),
        (n, false) => format!(
            "{n} selected node{} gone and left the selection",
            if n == 1 { " is" } else { "s are" }
        ),
    };
    Some(format!("{} changed on disk: {what}", file_title(&bundle)))
}

pub fn run_action(editor: &mut Editor, frame: &AreaSnapshot, action: AreaAction) {
    match action {
        AreaAction::Copy => select::copy_selection(editor, frame),
        AreaAction::Duplicate => select::duplicate_selection(editor, frame),
        AreaAction::Delete => select::delete_selection(editor, frame),
        AreaAction::OpenSavedGroup(key) => {
            editor.select(RowSelection::row(GroupDef::TABLE, &key));
            editor.open_page(EditorPage::Group { key });
        }
        AreaAction::SaveForReuse => reuse::ask(editor, frame),
        AreaAction::GoTo(area, at) => open_area_at(editor, &area, at),
        AreaAction::Unpack(node) => placement::unpack(editor, frame, &node),
        AreaAction::ChangeForEveryCopy(node) => {
            placement::change_for_every_copy(editor, frame, &node);
        }
        AreaAction::Replace(node) => placement::replace_dialog(editor, frame, &node),
        AreaAction::ReturnDoor(node) => warps::return_door(editor, frame, &node),
    }
}

/// How many pixels off the pointer what the world found in the picture may lie and still be taken
/// as what the pointer is over, while the pointer moves faster than the world looks.
const STAGE_SLACK: i32 = 4;

static READING_SCENE: WorkKind = WorkKind::new("Reading the scene", WorkStep::Loading);
static GROUNDING: WorkKind = WorkKind::new("Working out the ground", WorkStep::Standing);
static PREVIEWING: WorkKind = WorkKind::new("Placing spawns", WorkStep::Refining);
static MAPPING: WorkKind = WorkKind::new("Mapping the scene", WorkStep::Refining);
