//! Drawing on the stage: one grammar of gestures for every kind. A kind is armed, the pointer
//! carries a ghost of what the next gesture lays with a tip that says so in words, and a click,
//! a drag or a run of clicks lays it as one step. Ctrl takes away, Shift is the whole of it, Alt
//! goes off the snap, and the wheel sets the kind's amount.

use std::sync::Arc;

use engine::core::content::{Content, ContentFile, ContentId, FolderReader};
use engine::core::ground::Hollow;
use engine::core::math::{Pos, Rect};
use engine::core::units::{Degrees, Meters, Storey};
use engine::systems::area::automatic::Skip;
use engine::systems::area::scene::{ModuleNode, SceneNode};
use engine::systems::area::{Area, AreaModule, ClimateId, LightingId};
use engine::systems::region::RegionKey;
use ui::egui;
use ui::egui::{Color32, Stroke as EStroke, Ui, Vec2};
use ui::theme;

use super::kinds::{Armed, Click, Drag, Kind};
use super::nodes::{self, SceneModule};
use super::{AreaFrame, AreaSnapshot, overlays, shapes};
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::tabs::file_title;
use crate::views::snap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawShape {
    Spot,
    Line,
    Patch,
}

/// One gesture on the stage, the same for every kind. A spot is a point, with the point it is
/// aimed at when it was dragged; a line its points; a patch one point to fill what encloses it,
/// two the corners of a box, or more an outline.
#[derive(Clone, Debug, PartialEq)]
pub struct Gesture {
    pub shape: DrawShape,
    pub points: Vec<Pos<Meters>>,
    pub storey: Storey,
    /// Shift: the whole of it (a room, a basin, the whole area).
    pub whole: bool,
    /// Ctrl: take away what the armed kind lays.
    pub take_away: bool,
    /// Alt: any point, off the snap.
    pub unsnapped: bool,
    /// Notches of the wheel since the kind was armed: a level, a height, a count of storeys.
    pub amount: i32,
    /// A height taken off the stage with the kind, which a floor lies over in place of the
    /// ground's.
    pub height: Option<Meters>,
}

impl Gesture {
    /// The box a patch of two corners or more spans.
    pub fn bounds(&self) -> Rect<Meters> {
        Rect::from_points(self.points.iter().copied())
    }

    /// The outline of a patch: the box of two corners, corner by corner, else its points.
    pub fn outline(&self) -> Vec<Pos<Meters>> {
        match self.points.as_slice() {
            [_, _] => box_outline(self.bounds()),
            points => points.to_vec(),
        }
    }
}

/// The corners of `rect`, going round it.
pub fn box_outline(rect: Rect<Meters>) -> Vec<Pos<Meters>> {
    vec![
        rect.origin,
        Pos::new(rect.max_x(), rect.min_y()),
        Pos::new(rect.max_x(), rect.max_y()),
        Pos::new(rect.min_x(), rect.max_y()),
    ]
}

/// Why a gesture lays nothing, as a sentence that names what is in the way and what to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused(pub String);

impl Refused {
    pub fn because(why: impl Into<String>) -> Refused {
        Refused(why.into())
    }
}

/// What the wheel sets while a kind is armed: what it counts, as the ghost says it, its value
/// at no notch, how much a notch moves it, and the bounds it keeps to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Amount {
    pub word: &'static str,
    pub from: f64,
    pub step: f64,
    pub least: f64,
    pub most: f64,
}

impl Amount {
    /// The value `notches` of the wheel set.
    pub fn at(&self, notches: i32) -> f64 {
        (self.from + self.step * f64::from(notches)).clamp(self.least, self.most)
    }

    /// The notches that keep the value within its bounds.
    fn kept(&self, notches: i32) -> i32 {
        let span = |bound: f64| ((bound - self.from) / self.step).round() as i32;
        notches.clamp(
            span(self.least).min(span(self.most)),
            span(self.least).max(span(self.most)),
        )
    }
}

/// One change a gesture makes to the scene, or to the area that holds it.
#[derive(Clone)]
pub enum DrawnChange {
    Add(AreaModule),
    /// The module at a pointer of the scene as it stands otherwise.
    Set(String, AreaModule),
    Remove(String),
    Climate(ClimateId),
    Lighting(LightingId),
    /// A place the area's ground leaves out a prop it grows.
    LeaveOut(Skip),
    /// A region named from the area's land, by its key, that the land is no longer named with.
    Unname(RegionKey),
}

/// What a kind lays a gesture on: the game, the area as it stands, the modules of the scene
/// with where each is written, the turn the next thing is laid at, and the building the stage
/// is inside of.
pub struct DrawCx<'a> {
    pub reader: &'a FolderReader,
    /// The file of the scene being drawn in.
    pub bundle: &'a str,
    pub content: &'a Content,
    pub area: &'a Area,
    pub scene: &'a [SceneModule],
    pub turn: Degrees,
    pub inside: Option<&'a str>,
    /// The hollow round where the gesture fills one with liquid, once it is found.
    pub hollow: Option<&'a Hollow>,
}

impl<'a> DrawCx<'a> {
    /// The file `id` names, as the game loaded it: none when it didn't load.
    pub fn def<Row: ContentFile>(&self, id: ContentId<Row>) -> Option<&'a Row> {
        loaded(self.content, self.reader, id)
    }

    /// Every module of the scene with the pointer it is written at.
    pub fn modules(&self) -> impl Iterator<Item = (&str, &AreaModule)> {
        self.scene
            .iter()
            .map(|module| (module.pointer.as_str(), module.module()))
    }
}

/// The file `id` names among the files `reader` reads, as the game `content` loaded it: none
/// when it didn't load. The two number their files apart while the game is read again.
pub fn loaded<'a, Row: ContentFile>(
    content: &'a Content,
    reader: &FolderReader,
    id: ContentId<Row>,
) -> Option<&'a Row> {
    let path = reader.path_of(id)?;
    content.table::<Row>().get(content.by_path::<Row>(path)?)
}

/// What a kind tells the editor so that it can be armed and drawn.
pub trait Drawn {
    /// The shapes it takes: a liquid a patch and a line, a prop a spot.
    fn shapes(&self) -> &'static [DrawShape];
    /// The scene changes `gesture` makes, as one step to undo; why not, when it can't be laid.
    fn lay(&self, gesture: &Gesture, cx: &DrawCx) -> Result<Vec<DrawnChange>, Refused>;
    /// What the wheel sets while it is armed, and the word the ghost shows for it.
    fn amount(&self) -> Option<Amount>;
}

/// The kind armed in a view and the gesture in hand: the points clicked so far, where a drag
/// began and came by, the wheel's notches since the kind was armed, and the turn the next thing
/// is laid at.
#[derive(Clone, Debug, Default)]
pub struct Drawing {
    armed: Option<Armed>,
    points: Vec<Pos<Meters>>,
    press: Option<Pos<Meters>>,
    stroke: Vec<Pos<Meters>>,
    pub notches: i32,
    pub turn: Degrees,
    /// The scale the next thing is laid at, taken with a kind armed off the stage.
    pub scale: Option<f32>,
    /// The height the next floor lies over, taken with a kind armed off a floor on the stage.
    pub height: Option<Meters>,
    scrolled: f32,
}

impl Drawing {
    pub fn armed(&self) -> Option<&Armed> {
        self.armed.as_ref()
    }

    /// Arms `kind`, dropping the gesture in hand.
    pub fn arm(&mut self, kind: Armed) {
        if self.armed.as_ref() != Some(&kind) {
            *self = Drawing {
                armed: Some(kind),
                ..Drawing::default()
            };
        }
    }

    /// Back to Select.
    pub fn disarm(&mut self) {
        *self = Drawing::default();
    }

    /// Drops the gesture in hand: whether there was one.
    pub fn drop_gesture(&mut self) -> bool {
        let held = !self.points.is_empty() || self.press.is_some();
        self.points.clear();
        self.press = None;
        self.stroke.clear();
        held
    }

    /// How many points the gesture in hand holds so far.
    pub fn points(&self) -> usize {
        self.points.len()
    }

    /// Whether a gesture is in hand.
    pub fn in_hand(&self) -> bool {
        !self.points.is_empty() || self.press.is_some()
    }

    /// The kinds whose files moved to where `moved` tells stay armed.
    pub fn follow(&mut self, moved: impl Fn(&str) -> Option<String>) {
        if let Some(Armed::File(path)) = &mut self.armed
            && let Some(to) = moved(path)
        {
            *path = to;
        }
    }
}

/// How many points the wheel scrolls a notch.
const POINTS_A_NOTCH: f32 = 50.0;

/// How far apart the points of a stroke are taken, in metres.
const STROKE_STEP: f64 = 1.0;

/// The armed kind at work: the wheel sets its amount, a click and a drag lay what its grammar
/// says, and a run of clicks ended by Enter or a double click lays a line or an outline.
pub fn input(editor: &mut Editor, ui: &mut Ui, view_key: &str, frame: &AreaFrame) {
    let Some(armed) = editor.views.area.view(view_key).drawing.armed().cloned() else {
        return;
    };
    let Some(kind) = Kind::of(&armed, &frame.reader) else {
        editor.views.area.view_mut(view_key).drawing.disarm();
        editor.toast(format!(
            "{} no longer loads, so it is disarmed",
            armed.name()
        ));
        return;
    };
    if let Kind::Liquid(liquid) = kind {
        super::tools::flood_ghost(editor, ui, view_key, frame, liquid);
    }
    if kind.strokes() {
        super::tools::brush_input(editor, ui, view_key, frame, &kind);
        return;
    }
    let response = frame.response;
    let (whole, take_away, unsnapped) = ui.input(held);
    let at = |ground: Pos<Meters>| snap(ground, unsnapped);
    let primary = egui::PointerButton::Primary;
    let drawing = &mut editor.views.area.view_mut(view_key).drawing;
    let made = |shape: DrawShape, points: Vec<Pos<Meters>>, drawing: &Drawing| Gesture {
        shape,
        points,
        storey: Storey::GROUND,
        whole,
        take_away,
        unsnapped,
        amount: drawing.notches,
        height: drawing.height,
    };
    let mut laid = None;
    if response.drag_started_by(primary)
        && let Some(ground) = frame.press_ground(ui)
    {
        drawing.press = Some(at(ground));
        drawing.stroke = vec![at(ground)];
    } else if response.dragged_by(primary)
        && let Some(ground) = frame.drag_ground()
        && drawing.press.is_some()
        && drawing
            .stroke
            .last()
            .is_none_or(|last| last.distance_to(ground) >= STROKE_STEP)
    {
        drawing.stroke.push(ground);
    }
    if response.drag_stopped_by(primary)
        && let Some(from) = drawing.press.take()
    {
        let to = frame.drag_ground().map_or(from, at);
        let stroke = std::mem::take(&mut drawing.stroke);
        match kind.drag(whole) {
            Drag::Aims => laid = Some(made(DrawShape::Spot, vec![from, to], drawing)),
            Drag::Boxes => laid = Some(made(DrawShape::Patch, vec![from, to], drawing)),
            Drag::Draws if !drawing.points.is_empty() => drawing.points.push(to),
            Drag::Draws => laid = Some(made(DrawShape::Line, vec![from, to], drawing)),
            Drag::Strokes => {
                let mut points = stroke;
                points.push(to);
                laid = Some(made(DrawShape::Line, points, drawing));
            }
            Drag::Nothing => {}
        }
    } else if response.double_clicked() {
        if let Click::Points(shape) = kind.click(whole)
            && drawing.points.len() >= least_points(shape)
        {
            laid = Some(made(shape, std::mem::take(&mut drawing.points), drawing));
        }
    } else if response.clicked()
        && let Some(ground) = frame.pointer_ground
    {
        match kind.click(whole) {
            Click::Lays(shape) => laid = Some(made(shape, vec![at(ground)], drawing)),
            Click::Points(_) => drawing.points.push(at(ground)),
            Click::Nothing => {}
        }
    }
    let (confirm, take_back) = ui.input_mut(|input| {
        (
            EditorKey::Confirm.pressed(input),
            EditorKey::TakeBack.consume(input),
        )
    });
    if take_back {
        drawing.points.pop();
    }
    if confirm
        && let Click::Points(shape) = kind.click(whole)
        && drawing.points.len() >= least_points(shape)
    {
        laid = Some(made(shape, std::mem::take(&mut drawing.points), drawing));
    }
    let Some(mut gesture) = laid else {
        return;
    };
    gesture.storey = editor.views.area.view(view_key).storey;
    lay(editor, view_key, frame, &armed, &kind, &gesture);
}

/// The fewest points a run of clicks lays a shape from.
fn least_points(shape: DrawShape) -> usize {
    match shape {
        DrawShape::Spot => 1,
        DrawShape::Line => 2,
        DrawShape::Patch => 3,
    }
}

/// Whether Shift, Ctrl and Alt are held: the whole of it, taking away, and off the snap.
fn held(input: &egui::InputState) -> (bool, bool, bool) {
    (
        EditorKey::ExtendSelection.held(input),
        EditorKey::ToggleSelection.held(input),
        EditorKey::Unsnapped.held(input),
    )
}

/// The wheel over the stage sets the armed kind's amount, unless the zoom key gives it to the
/// camera.
pub fn wheel(editor: &mut Editor, ui: &mut Ui, view_key: &str, frame: &AreaFrame) {
    let armed = editor.views.area.view(view_key).drawing.armed();
    let Some(amount) = armed
        .and_then(|armed| Kind::of(armed, &frame.reader))
        .and_then(|kind| kind.amount())
    else {
        return;
    };
    if !frame.response.hovered() || ui.input(|input| EditorKey::Zoom.held(input)) {
        return;
    }
    let scrolled = ui.input_mut(|input| std::mem::take(&mut input.smooth_scroll_delta).y);
    let drawing = &mut editor.views.area.view_mut(view_key).drawing;
    drawing.scrolled += scrolled;
    let notches = (drawing.scrolled / POINTS_A_NOTCH).trunc();
    drawing.scrolled -= notches * POINTS_A_NOTCH;
    drawing.notches = amount.kept(drawing.notches + notches as i32);
}

/// Lays `gesture` of `kind` as one step, saying why at the pointer when it can't be laid, and
/// keeps the kind on the hotbar.
pub fn lay(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaSnapshot,
    armed: &Armed,
    kind: &Kind,
    gesture: &Gesture,
) {
    if let Some(action) = kind.action(gesture) {
        super::land::act(editor, view_key, action);
        return;
    }
    let scene = nodes::modules(frame.doc.bundle().nodes());
    let mut view = editor.views.area.views.get_mut(view_key);
    let (turn, inside) = view.as_ref().map_or((Degrees::default(), None), |view| {
        (view.drawing.turn, view.inside.clone())
    });
    let heights = &frame.area().heights;
    let hollow = fills(kind, gesture).map(|at| match &mut view {
        Some(view) => view.liquid.hollow_now(frame.made, heights, at),
        None => Arc::new(Hollow::round(heights, at)),
    });
    let changes = kind.lay(
        gesture,
        &DrawCx {
            reader: &frame.reader,
            bundle: &frame.bundle,
            content: &frame.content,
            area: frame.area(),
            scene: &scene,
            turn,
            inside: inside.as_deref(),
            hollow: hollow.as_deref(),
        },
    );
    match changes {
        Ok(changes) if changes.is_empty() => {}
        Ok(changes) => {
            let label = format!(
                "{} {} in {}",
                if gesture.take_away {
                    "Take away"
                } else {
                    "Lay"
                },
                kind.name(&frame.reader),
                file_title(&frame.bundle)
            );
            if apply(editor, &frame.bundle, changes, &label) {
                super::catalogue::used(editor, armed.clone());
            }
        }
        Err(Refused(why)) => editor.toast(why),
    }
}

/// Makes `changes` to `bundle` as one step labelled `label`: whether the game took it.
pub fn apply(editor: &mut Editor, bundle: &str, changes: Vec<DrawnChange>, label: &str) -> bool {
    let Some(reader) = editor.reader() else {
        return false;
    };
    let folder = nodes::insertion_folder(editor, bundle);
    let mut area_changes = Vec::new();
    let mut added = Vec::new();
    let mut scene_changes = Vec::new();
    for change in changes {
        match change {
            DrawnChange::Climate(_)
            | DrawnChange::Lighting(_)
            | DrawnChange::LeaveOut(_)
            | DrawnChange::Unname(_) => area_changes.push(change),
            other => scene_changes.push(other),
        }
    }
    let mut applied = true;
    if !scene_changes.is_empty() {
        applied = nodes::change_scene(editor, bundle, |scene| {
            let mut removed = Vec::new();
            let mut new = Vec::new();
            for change in scene_changes {
                match change {
                    DrawnChange::Add(module) => {
                        new.push(SceneNode::module(ModuleNode::new(module)));
                    }
                    DrawnChange::Set(pointer, module) => {
                        scene.module_mut(&pointer)?.module = module;
                    }
                    DrawnChange::Remove(pointer) => removed.push(pointer),
                    DrawnChange::Climate(_)
                    | DrawnChange::Lighting(_)
                    | DrawnChange::LeaveOut(_)
                    | DrawnChange::Unname(_) => {}
                }
            }
            nodes::label_placements(scene.nodes(), &folder, &mut new, &reader);
            let mut tree = nodes::SceneTree::new(scene);
            if !new.is_empty() {
                added = tree.append(&folder, new);
            }
            if !removed.is_empty() {
                tree.remove(&removed);
            }
            Some(label.to_owned())
        });
    }
    if !area_changes.is_empty()
        && let Some(nodes::SceneBundle::Area(area)) = nodes::bundle_of(editor, bundle)
    {
        let mut area = (*area).clone();
        for change in area_changes {
            match change {
                DrawnChange::Climate(climate) => area.climate = climate,
                DrawnChange::Lighting(lighting) => area.lighting = lighting,
                DrawnChange::LeaveOut(skip) => area.skips.push(skip),
                DrawnChange::Unname(key) => area.unnamed.push(key),
                _ => {}
            }
        }
        applied &= editor.write_fields(label, bundle, nodes::SceneBundle::Area(Arc::new(area)));
    }
    if applied && !added.is_empty() {
        nodes::select(editor, bundle, added);
    }
    applied
}

/// The gesture in hand, or the next one from under the pointer, of the kind armed in a view.
fn pending(editor: &Editor, view_key: &str, frame: &AreaFrame) -> Option<(Kind, Option<Gesture>)> {
    let view = editor.views.area.view(view_key);
    let drawing = &view.drawing;
    let kind = Kind::of(drawing.armed()?, &frame.reader)?;
    if kind.strokes() {
        return Some((kind, None));
    }
    let (whole, take_away, unsnapped) = frame.response.ctx.input(held);
    let Some(pointer) = frame.pointer_ground.map(|ground| snap(ground, unsnapped)) else {
        return Some((kind, None));
    };
    let made = |shape: DrawShape, points: Vec<Pos<Meters>>| Gesture {
        shape,
        points,
        storey: view.storey,
        whole,
        take_away,
        unsnapped,
        amount: drawing.notches,
        height: drawing.height,
    };
    let gesture = match (drawing.press, kind.drag(whole), kind.click(whole)) {
        (Some(from), Drag::Aims, _) => Some(made(DrawShape::Spot, vec![from, pointer])),
        (Some(from), Drag::Boxes, _) => Some(made(DrawShape::Patch, vec![from, pointer])),
        (Some(from), Drag::Draws, _) => Some(made(DrawShape::Line, vec![from, pointer])),
        (Some(_), Drag::Strokes, _) => {
            let mut points = drawing.stroke.clone();
            points.push(pointer);
            Some(made(DrawShape::Line, points))
        }
        (_, _, Click::Points(shape)) if !drawing.points.is_empty() => {
            let mut points = drawing.points.clone();
            points.push(pointer);
            (points.len() >= least_points(shape).min(2)).then(|| made(shape, points))
        }
        (None, _, Click::Lays(shape)) => Some(made(shape, vec![pointer])),
        _ => None,
    };
    Some((kind, gesture))
}

/// What the gesture in hand, or the next one from under the pointer, would lay: none where no
/// kind is armed, the pointer is off the ground, or the gesture changes nothing of the scene.
pub fn would_lay(
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
) -> Option<Result<Vec<DrawnChange>, Refused>> {
    let (kind, gesture) = pending(editor, view_key, frame)?;
    let gesture = gesture?;
    if kind.action(&gesture).is_some() {
        return None;
    }
    let view = editor.views.area.view(view_key);
    let scene = nodes::modules(frame.doc.bundle().nodes());
    let hollow = fills(&kind, &gesture).and_then(|at| {
        view.liquid
            .hollow_found(frame.made, &frame.area().heights, at)
    });
    Some(kind.lay(
        &gesture,
        &DrawCx {
            reader: &frame.reader,
            bundle: &frame.bundle,
            content: &frame.content,
            area: frame.area(),
            scene: &scene,
            turn: view.drawing.turn,
            inside: view.inside.as_deref(),
            hollow: hollow.as_deref(),
        },
    ))
}

/// Where `gesture` of `kind` fills a hollow with a body of liquid.
fn fills(kind: &Kind, gesture: &Gesture) -> Option<Pos<Meters>> {
    (matches!(kind, Kind::Liquid(_)) && gesture.shape == DrawShape::Patch && !gesture.take_away)
        .then(|| gesture.points.first().copied())
        .flatten()
}

/// The ghost of the armed kind: what the gesture in hand, or the next one from under the
/// pointer, would lay, outlined dashed with a tip that says what a click and a drag do; or a
/// hatch and a sentence where it is refused.
pub fn overlay(editor: &Editor, painter: &egui::Painter, view_key: &str, frame: &AreaFrame) {
    let view = editor.views.area.view(view_key);
    let drawing = &view.drawing;
    let Some((kind, _)) = pending(editor, view_key, frame) else {
        return;
    };
    if kind.strokes() {
        super::tools::brush_overlay(editor, painter, view_key, frame, &kind);
        return;
    }
    let (whole, take_away, unsnapped) = painter.ctx().input(held);
    let Some(pointer) = frame.pointer_ground.map(|ground| snap(ground, unsnapped)) else {
        return;
    };
    let canvas = &frame.canvas;
    let ink = kind.ink();
    if let Kind::Land(recipe) = &kind {
        super::land::kept_overlay(painter, frame, *recipe, ink);
    }
    let at = canvas.to_screen(pointer);
    let tip_at = at + Vec2::new(14.0, -10.0);
    if !drawing.points.is_empty() {
        let mut line = canvas.polyline(&drawing.points);
        line.push(at);
        ui::paint::dashed_line(painter, &line, EStroke::new(1.5, ink), 6.0, 4.0);
        for point in &drawing.points {
            painter.circle_filled(canvas.to_screen(*point), 3.0, ink);
        }
    }
    let tip = tip_of(editor, view_key, frame, &kind, whole, take_away);
    if matches!(kind, Kind::Liquid(_)) && !take_away {
        rim_mark(editor, painter, view_key, frame, ink);
    }
    match would_lay(editor, view_key, frame) {
        None => {
            painter.circle_stroke(at, 5.0, EStroke::new(1.5, ink));
            frame.labels.chip(tip_at, tip, ink);
        }
        Some(Ok(changes)) => {
            for change in &changes {
                match change {
                    DrawnChange::Add(module) | DrawnChange::Set(_, module) => {
                        ghost_of(painter, frame, module, ink);
                    }
                    DrawnChange::Remove(pointer) => {
                        if let Some(bounds) = frame.module_bounds(pointer) {
                            let corners = canvas.outline(bounds);
                            let stroke = EStroke::new(2.0, theme::DANGER);
                            painter.add(egui::Shape::closed_line(corners.clone(), stroke));
                            painter.line_segment([corners[0], corners[2]], stroke);
                        }
                    }
                    DrawnChange::Climate(_)
                    | DrawnChange::Lighting(_)
                    | DrawnChange::LeaveOut(_)
                    | DrawnChange::Unname(_) => {}
                }
            }
            frame.labels.chip(tip_at, tip, ink);
        }
        Some(Err(Refused(why))) => {
            hatch(painter, at);
            frame.labels.chip(tip_at, why, theme::DANGER);
        }
    }
}

/// What the ghost of `kind` says the next click and drag do.
fn tip_of(
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
    kind: &Kind,
    whole: bool,
    take_away: bool,
) -> String {
    let view = editor.views.area.view(view_key);
    if let Some((_, said)) = super::tools::ring_said(editor, view_key, frame, kind, take_away) {
        return said;
    }
    let tip = kind.tip(&frame.reader, &view.drawing, whole, take_away);
    match (kind, &view.liquid.flood) {
        (Kind::Liquid(_), Some(flood)) if !take_away => {
            let rim = hollow_under(editor, view_key, frame).and_then(|hollow| hollow.rim());
            format!("{tip} · {}", super::tools::flood_said(flood, rim))
        }
        _ => tip,
    }
}

/// The hollow round the ground under the pointer, where the armed liquid's ghost has found it.
fn hollow_under(editor: &Editor, view_key: &str, frame: &AreaFrame) -> Option<Arc<Hollow>> {
    let (_, _, unsnapped) = frame.response.ctx.input(held);
    let at = snap(frame.pointer_ground?, unsnapped);
    let view = editor.views.area.view(view_key);
    view.liquid
        .hollow_found(frame.made, &frame.area().heights, at)
}

/// Marks the lowest point of the rim of the hollow an armed liquid would fill: where it spills
/// over once its level passes that.
fn rim_mark(
    editor: &Editor,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
    ink: Color32,
) {
    let Some(hollow) = hollow_under(editor, view_key, frame) else {
        return;
    };
    let Some(spill) = hollow.spill.filter(|spill| spill.level > hollow.ground) else {
        return;
    };
    let at = frame.canvas.to_screen(spill.over);
    painter.circle_stroke(at, 4.0, EStroke::new(1.5, ink));
    frame.labels.chip(
        at + Vec2::new(10.0, -8.0),
        format!("rim · {} m", crate::forms::metres(spill.level.0)),
        ink,
    );
}

/// What the ghost says where the pointer is, and why the gesture is refused there when it
/// is: nothing with no kind armed or the pointer off the stage.
pub fn said(
    editor: &Editor,
    ctx: &egui::Context,
    view_key: &str,
    frame: &AreaFrame,
) -> Option<(String, Option<String>)> {
    let (kind, _) = pending(editor, view_key, frame)?;
    frame.pointer_ground?;
    let (whole, take_away, _) = ctx.input(held);
    let tip = tip_of(editor, view_key, frame, &kind, whole, take_away);
    let refused = match would_lay(editor, view_key, frame) {
        Some(Err(Refused(why))) => Some(why),
        _ => None,
    };
    Some((tip, refused))
}

/// The outline of what `module` lays, dashed.
fn ghost_of(painter: &egui::Painter, frame: &AreaFrame, module: &AreaModule, ink: Color32) {
    let canvas = &frame.canvas;
    let stroke = EStroke::new(1.5, ink);
    let outline = match module {
        AreaModule::Floor(floor) => Some((canvas.closed(&floor.outline), true)),
        AreaModule::Roof(roof) => Some((canvas.closed(&roof.corners()), true)),
        AreaModule::Region(region) => Some((canvas.closed(&region.border), true)),
        AreaModule::Strewn(strewn) => Some((canvas.closed(&strewn.outline), true)),
        AreaModule::Wall(run) => Some((canvas.polyline(&run.points), false)),
        AreaModule::Way(way) => Some((canvas.polyline(&way.points), false)),
        AreaModule::Climb(climb) => Some((canvas.polyline(&[climb.foot, climb.top]), false)),
        AreaModule::Liquid(laid) => Some((canvas.polyline(&laid.points()), false)),
        AreaModule::Building(building) => {
            let corners: Vec<Pos<Meters>> = building
                .storeys
                .first()
                .into_iter()
                .flat_map(|storey| &storey.rooms)
                .flat_map(|room| &room.outline)
                .map(|corner| building.place(corner.meters()))
                .collect();
            for room in building
                .storeys
                .first()
                .into_iter()
                .flat_map(|storey| &storey.rooms)
            {
                let mut outline: Vec<egui::Pos2> = room
                    .outline
                    .iter()
                    .map(|corner| canvas.to_screen(building.place(corner.meters())))
                    .collect();
                if let Some(first) = outline.first().copied() {
                    outline.push(first);
                }
                ui::paint::dashed_line(painter, &outline, stroke, 6.0, 4.0);
            }
            (!corners.is_empty()).then(|| (Vec::new(), false))
        }
        _ => None,
    };
    match outline {
        Some((mut points, closed)) => {
            if closed && let Some(first) = points.first().copied() {
                points.push(first);
            }
            ui::paint::dashed_line(painter, &points, stroke, 6.0, 4.0);
        }
        None => {
            if let Some(bounds) = shapes::bounds(module, None) {
                let mut corners = canvas.outline(bounds);
                corners.push(corners[0]);
                ui::paint::dashed_line(painter, &corners, stroke, 6.0, 4.0);
            }
        }
    }
    if let AreaModule::Prop(placed) = module
        && let Some(def) = loaded(&frame.content, &frame.reader, placed.prop)
    {
        shapes::draw_footprint(
            painter,
            canvas,
            &def.footprint,
            placed.at,
            placed.yaw,
            placed.scale,
            EStroke::new(1.5, overlays::module_color(module.kind())),
        );
    }
}

/// A refusal's mark at the pointer: a ring hatched across, so it is never told by colour alone.
fn hatch(painter: &egui::Painter, at: egui::Pos2) {
    const RING: f32 = 14.0;
    let stroke = EStroke::new(1.5, theme::DANGER);
    painter.circle_stroke(at, RING, stroke);
    for step in -2..=2 {
        let off = step as f32 * RING / 2.5;
        let half = (RING * RING - off * off).max(0.0).sqrt() * std::f32::consts::FRAC_1_SQRT_2;
        let middle = at + Vec2::new(off, -off) * std::f32::consts::FRAC_1_SQRT_2;
        painter.line_segment(
            [middle - Vec2::splat(half), middle + Vec2::splat(half)],
            stroke,
        );
    }
}
