pub mod area_fields;
pub mod area_parts;
pub mod area_places;
pub mod area_select;
pub mod area_size;
pub mod area_start;
pub mod area_told;
pub mod automatic;
pub mod brush;
mod building_ground;
pub mod camera;
pub mod carried;
mod cast;
pub mod catalogue;
pub mod contours;
mod copy_card;
mod copy_names;
pub mod draw;
pub mod enclose;
pub mod flags;
pub mod gizmo;
mod ground_shares;
mod grounds;
pub mod handles;
pub mod height_import;
pub mod heights;
mod held_groups;
pub mod hour;
mod in_hand;
mod in_view;
pub mod inspect;
pub mod kinds;
pub mod lay;
pub mod life;
pub mod liquid;
mod mapped;
pub mod menu;
pub mod nodes;
pub mod over;
pub mod overlays;
pub mod page;
pub mod panel;
pub mod pins;
pub mod placement;
pub mod pour;
pub mod problems;
pub mod render_sync;
pub mod reuse;
pub(crate) mod scene_map;
mod scene_outline;
pub mod scene_tree;
pub mod select;
pub mod shapes;
pub mod show;
pub(crate) mod sky_marks;
pub mod status;
pub mod strip;
mod taken_out;
pub mod tools;
mod under;
pub mod viewport;
pub mod walkable;
pub mod warps;
pub(crate) mod words;

pub use page::{left, show};
pub use reuse::SaveForReuseDialog;

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet, VecDeque};

use std::ops::{Deref, Range};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;
use ui::egui;

use ui::theme;

use bevy::math::{DVec3, Vec3Swizzles};
use bevy::prelude::UVec2;
use engine::core::content::{Content, ContentFile, FolderReader};
use engine::core::ground::{GroundHeight, GroundReader, HousedIn};
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::render::WorldRay;
use engine::core::units::{Degrees, MeterSize, Meters, Radians, Storey};
use engine::core::work::{OffFrame, WorkKind, WorkStep, off_frame};
use engine::systems::area::group::GroupDef;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::sky::Sky;
use engine::systems::area::{
    self, AreaBuilding, AreaId, AreaModule, AreaModuleKind, InHand, Picture, Pictured,
    PlacedModule, Weather,
};
use engine::systems::build::Building;
use engine::systems::npc::{NpcDef, NpcId};
use ui::egui::{Color32, Pos2, Rect as ERect, Sense, Ui, Vec2};

use self::brush::{Asked, Brush, HeldStroke, PaintMask, Stroke};
use self::camera::{AreaCanvas, OrbitCamera, StandingBox, WorkedFloor};
use self::flags::SceneFlags;
use self::handles::Fitting;
use self::held_groups::HeldGroups;
use self::hour::{DayPreview, ShownSky};
use self::in_hand::AskedInHand;
use self::kinds::{Armed, Kind};
use self::overlays::{
    AreaLabels, overlay_bounds, overlay_contours, overlay_footprints, overlay_modules,
    overlay_soundscape_reach, overlay_walk,
};
use self::render_sync::StagePick;
use self::scene_map::{Footing, MapBefore, Mark, SceneMap};
use self::show::ShowTick;
use self::sky_marks::SkyMarks;
use self::viewport::{Ghost, PicturedOf, Request, StrokeTerrain, ViewClouds, Viewports};
use crate::app::Editor;
use crate::doc::{DocModule, HeldNode, HeldPlace, HeldValue, NodeId, SceneDoc, Unplaced};
use crate::keymap::EditorKey;
use crate::names::Naming;
use crate::project::history::{PickedPiece, StepVersion};
use crate::project::{
    AreaCameraState, FilesStep, NodesSince, PicturedScene, Project, RowSelection, SceneShown,
    SceneVersion, ScenesShown,
};
use crate::scene_places::NOT_THERE;
use crate::shown;
use crate::tabs::EditorPage;
use crate::user::SceneRows;
use crate::views::{ViewMap, snapping};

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
    /// The steps written that were to be taken back as they were laid, in the order they were made.
    going: Vec<GoingStep>,
    /// How many of the steps before all that is being laid are to be taken back after it.
    further_back: usize,
}

/// A step to be taken back, with what made it.
struct GoingStep {
    asked: Asked,
    step: StepVersion,
}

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
    ReturnWarp(String),
    /// Turns the scatter at this row into the things it strews.
    MakeSeparate(String),
    /// Takes the top storey off the building at this row, with what stands on it.
    RemoveTopStorey(String),
}

/// The ground of the files a stroke wrote, or a step taken back, and the change of the files that
/// wrote it.
pub struct WrittenStroke {
    pub terrain: StrokeTerrain,
    pub step: FilesStep,
}

/// The building a stage is inside of and the storey of it worked on, with what is picked there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inside {
    pub building: HeldNode,
    pub storey: Storey,
    pub picked: Option<PickedInside>,
}

/// What is picked on the storey worked on inside a building.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickedInside {
    Room(HeldPlace),
    /// A door, a window, stairs or a partition wall.
    Fitting(Fitting<HeldPlace>),
}

impl PickedInside {
    /// Whether what is picked is still on the storey `on` of `building`.
    fn stays(&mut self, building: &Building, on: Storey) -> bool {
        let Some(storey) = building.storeys.get(on.index()) else {
            return false;
        };
        match self {
            PickedInside::Room(room) => room.stays(building.rooms(on.index()).len()),
            PickedInside::Fitting(Fitting::Opening(at)) => at.stays(storey.openings.len()),
            PickedInside::Fitting(Fitting::Stairs(at)) => at.stays(storey.stairs.len()),
            PickedInside::Fitting(Fitting::Partition(at)) => at.stays(storey.partitions.len()),
        }
    }
}

/// The building the stage is inside of, by where the scene has it, and the storey of it worked on.
#[derive(Clone, Debug)]
pub(crate) struct InsideNow {
    pub building: String,
    pub storey: Storey,
}

#[derive(Default)]
pub struct AreaViewState {
    /// The area or the saved group the view edits.
    pub bundle: String,
    /// The spell of the area's weather the stage is shown under: its first without one.
    pub shown_spell: Option<HeldPlace>,
    /// The part of the selected copy of a saved group picked on the stage.
    pub copy_part: Option<placement::CopyPart>,
    pub camera: OrbitCamera,
    /// The card held and the gesture in hand: the stage selects while none is.
    pub drawing: draw::Drawing,
    pub tool: gizmo::StageTool,
    wheel_turn: Option<tools::WheelTurn>,
    /// The gestures to lay once the ground they read is at hand, in order.
    laying: VecDeque<draw::Laying>,
    /// The building the stage is inside of, on one storey of it.
    pub inside: Option<Inside>,
    /// The point picked of the line selected alone, which the delete key takes away.
    pub picked_point: Option<HeldPlace>,
    pub catalogue: catalogue::Catalogue,
    /// The ticks of *Show* that are on.
    pub show: HashSet<ShowTick>,
    /// Whether what is heard at the middle of the stage plays.
    pub listens: bool,
    /// Where the ground of the area isn't walked, as the list beside *Show* says it.
    pub surveyed: show::Surveyed,
    /// What the readout says under the stage.
    pub readout: status::Readout,
    /// How the camera was turned and tilted before the map button looked straight down.
    pub looked_from: Option<(Radians, Radians)>,
    under_pointer: Option<TakesKeys>,
    pub drag: Option<AreaDrag>,
    /// What the drag carries along, once it moved.
    carried: Option<carried::Carried>,
    /// What the last press on the stage found under the pointer, for the drag it may start.
    pub(crate) press: Option<StagePress>,
    pub brush: Brush,
    /// Which of raising, levelling and smoothing the card that shapes the ground does.
    pub shape: brush::SculptMode,
    /// Which ground a terrain painted is laid on.
    pub paint_mask: PaintMask,
    pub stroke: Option<Stroke>,
    /// The strokes the brush has begun that wait to be laid, in order: each on the bundle as it
    /// stands once it is read again, after the stroke before it.
    pub held_strokes: VecDeque<HeldStroke>,
    /// The ground of the last stroke written, shown until the load that reads it lands, so the
    /// ground never falls back to what the load before it read.
    pub written: Option<WrittenStroke>,
    /// The grounds its strokes began on and left.
    grounds: grounds::StrokedGrounds,
    /// What the files hold beyond the scene the view stands.
    /// What was in hand as the last edit was made: shown where it was laid until the edit itself
    /// is, so there is no moment that shows neither.
    laid_by_hand: (AskedInHand, Option<Ghost>),
    pub liquid: liquid::FloodGhost,
    /// Where the names of what is selected stood on the stage the last time it was drawn.
    pub(super) tags: Vec<overlays::NameTag>,
    pub menu: Option<menu::AreaMenuAnchor>,
    lying: Option<(Pos2, Vec<HeldNode>)>,
    /// Whether the next click on the stage picks where leaving a private copy comes back to,
    /// for the warp's card in hand.
    pub picks_back_to: bool,
    /// The piece the engine worked out that is selected, in place of anything placed.
    pub worked: Option<automatic::Worked>,
    /// The height picture being laid, which holds the stage until it is imported or cancelled.
    pub height_import: Option<height_import::HeightImport>,
    /// The pin picked, in place of anything placed.
    pub(crate) pin: Option<pins::PinHit>,
    pub panel: area_fields::PanelState,
    pub(crate) ground_told: status::GroundTold,
    /// Whether the ground the canvas found missing is being worked out beside the frames.
    grounding: Arc<AtomicBool>,
    pub scene: panel::ScenePanel,
    pub contours: contours::ContourCache,
    /// The row of the scene tree the pointer is over.
    pub tree_hover: Option<String>,
    /// A row held hovered as if the pointer were over it, "" the whole scene.
    pub held_hover: Option<String>,
    /// A point of the ground the stage is held hovered over while the pointer is off it, as if
    /// the pointer rested there.
    pub held_ground: Option<Pos<Meters>>,
    pub outlines: overlays::Outlines,
    walk_outlines: walkable::WalkOutlines,
    cache: Option<SnapshotCache>,
    /// Whether the view's scene was asked for since the scenes shown were last told.
    asked: bool,
    cast: cast::Cast,
    /// The previews of what is in hand to be stocked, by its place among it.
    cast_in_hand: cast::Previews<usize>,
    /// The view's sky marks, kept for the scene, the content and the sky they were found under.
    by_sky: Option<((u64, u64, Sky), Arc<SkyMarks>)>,
    fitted: bool,
    /// How the camera looks at the middle once it is fitted, when asked for.
    looks_from: Option<CameraLook>,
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

/// The parts of the page that answer the same keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TakesKeys {
    SceneList,
    Stage,
}

impl AreaViewState {
    /// Whether `part` has the keys this frame: it is under the pointer, or it was clicked last and
    /// the pointer is over neither, so a key is never answered twice.
    pub(super) fn takes_keys(&mut self, part: TakesKeys, hovered: bool, focused: bool) -> bool {
        if hovered {
            self.under_pointer = Some(part);
        } else if self.under_pointer == Some(part) {
            self.under_pointer = None;
        }
        hovered || focused && self.under_pointer.is_none()
    }

    /// Whether an edit made here is still on its way into the files: a stroke or a gesture whose
    /// ground is still being read, or a flood still spreading.
    pub fn laying(&self) -> bool {
        !self.laying.is_empty()
            || self.stroke.as_ref().is_some_and(Stroke::ended)
            || self.held_strokes.iter().any(HeldStroke::ended)
    }

    /// Whether the brush is making a stroke: the button that began it is still down.
    pub fn paints(&self) -> bool {
        self.stroke.as_ref().is_some_and(|stroke| !stroke.ended())
            || self.held_strokes.iter().any(|held| !held.ended())
    }

    /// Adds the brush at `at` for `seconds` to the stroke it is making.
    fn dab(&mut self, at: Pos<Meters>, seconds: f32) {
        if let Some(stroke) = self.stroke.as_mut().filter(|stroke| !stroke.ended()) {
            stroke.dab(&self.brush, at, seconds);
        } else if let Some(held) = self.held_strokes.iter_mut().find(|held| !held.ended()) {
            held.dab(&self.brush, at, seconds);
        }
    }

    /// Ends the stroke the brush is making, which is written once it is laid.
    pub(crate) fn end_stroke(&mut self) {
        if let Some(stroke) = &mut self.stroke {
            stroke.end();
        }
        self.held_strokes.iter_mut().for_each(HeldStroke::end);
    }

    /// Lets go of all that is still to be laid.
    fn drop_laying(&mut self) {
        self.laying.clear();
        self.stroke = None;
        self.held_strokes.clear();
    }

    /// The strokes and gestures still being laid.
    fn asked_for(&mut self) -> impl Iterator<Item = &mut Asked> {
        let gestures = self.laying.iter_mut().map(|laying| &mut laying.asked);
        let held = self.held_strokes.iter_mut().map(|held| &mut held.asked);
        let stroke = self.stroke.iter_mut().map(|stroke| &mut stroke.asked);
        gestures.chain(held).chain(stroke)
    }

    fn new(bundle: &str) -> AreaViewState {
        AreaViewState {
            bundle: bundle.to_owned(),
            show: HashSet::from([ShowTick::Outlines]),
            ..AreaViewState::default()
        }
    }

    /// The weather the view shows `area` under: the spell picked for it, else its first.
    fn weather(&self, area: &area::Area) -> Weather {
        area.weather
            .held(self.shown_spell.map_or(0, HeldPlace::place))
    }

    /// Puts the card down and lets go of the gesture in hand: the stage selects again.
    pub(crate) fn select_mode(&mut self) {
        self.drawing.disarm();
        self.let_go();
    }

    pub(super) fn take_tool(&mut self, tool: gizmo::StageTool) {
        if self.draws() {
            self.select_mode();
        }
        self.tool = tool;
    }

    /// Whether a card is held, so the stage draws in place of selecting.
    pub fn draws(&self) -> bool {
        self.drawing.armed().is_some()
    }

    /// The storey worked on: the one the stage is inside of, else the one a way of steps is
    /// drawn from.
    pub fn storey(&self) -> Storey {
        (self.inside.as_ref()).map_or(self.drawing.storey, |inside| inside.storey)
    }

    /// Out of the building the stage is inside of.
    pub fn leave(&mut self) {
        self.inside = None;
    }

    /// Lets go of what was picked in place of anything placed, now that something placed is
    /// selected: wherever that was done, in the scene's list, by a search or by a step taken back.
    pub(super) fn yield_to_placed(&mut self) {
        self.pin = None;
        self.worked = None;
    }

    /// Picks a room or what is set in the storey worked on, or nothing.
    pub fn pick_inside(&mut self, picked: Option<PickedInside>) {
        if let Some(inside) = &mut self.inside {
            inside.picked = picked;
        }
    }

    /// The building the stage is inside of.
    pub(super) fn inside_of(&self) -> Option<&HeldNode> {
        Some(&self.inside.as_ref()?.building)
    }

    /// Whether a part of what is selected, or something worked out, is picked in its place.
    fn picks_a_part(&self) -> bool {
        self.picked_point.is_some()
            || self.worked.is_some()
            || self.copy_part.is_some()
            || self.picked_inside().is_some()
    }

    /// What is picked on the storey worked on inside a building.
    pub fn picked_inside(&self) -> Option<PickedInside> {
        self.inside.as_ref()?.picked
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

    /// Ticks `tick` of *Show*, or takes its tick off.
    pub fn set_shown(&mut self, tick: ShowTick, on: bool) {
        if on {
            self.show.insert(tick);
        } else {
            self.show.remove(&tick);
        }
    }

    /// Lets go of the gesture in hand, as another is taken up in its place: what the brush has
    /// painted stays, and what is only shown is dropped. Whether there was anything to drop.
    pub(crate) fn let_go(&mut self) -> bool {
        self.end_stroke();
        // What the card in hand would fill is no gesture: it shows by itself wherever the pointer
        // rests.
        self.liquid.cancel();
        std::mem::take(&mut self.picks_back_to)
            | self.drag.take().is_some()
            | self.drawing.drop_gesture()
    }

    /// Drops the gesture in hand and the stroke the brush is making: whether there was one. What
    /// was laid before stays, though it may still be on its way into the files.
    pub(crate) fn cancel_gesture(&mut self) -> bool {
        let painted = self.paints();
        self.stroke.take_if(|stroke| !stroke.ended());
        self.held_strokes.retain(HeldStroke::ended);
        self.let_go() | painted
    }
}

/// Where a press on the stage was and what it found there. A drag starts only once the pointer has
/// moved some way from the press, by when it may have left what it pressed.
#[derive(Clone, Debug)]
pub(crate) struct StagePress {
    pub at: Pos2,
    pub ground: Pos<Meters>,
    pub hit: Option<HeldNode>,
}

#[derive(Clone, Debug)]
pub enum AreaDrag {
    Box {
        from: Pos<Meters>,
    },
    Move {
        from: Pos<Meters>,
        moved: bool,
        along: Option<gizmo::GroundAxis>,
    },
    Turn {
        about: Pos<Meters>,
        from: Pos<Meters>,
    },
    Scale {
        about: Pos<Meters>,
        from: Pos2,
    },
    /// A handle of the module `node`, taken hold of over `from`.
    Handle {
        node: HeldNode,
        handle: handles::Handle,
        from: Pos<Meters>,
    },
    /// The place a warp elsewhere leads to.
    Pin(HeldValue),
    InitialSpawn,
    /// A slot of the character select screen, by its place among the area's.
    Slot(usize),
}

impl AreaViews {
    pub fn close(&mut self) {
        self.views.clear();
        self.active = None;
    }

    /// Ends every stroke the brush is making.
    pub(crate) fn end_strokes(&mut self) {
        self.views.values_mut().for_each(AreaViewState::end_stroke);
    }

    /// Whether the brush is making a stroke, or a stroke or a gesture is still on its way into the files:
    /// what was done last, though no step holds it yet.
    pub(crate) fn lays(&self) -> bool {
        (self.views.values()).any(|view| view.paints() || view.laying())
    }

    /// Whether something is still being laid and all of it is to be taken back.
    fn lays_only_what_goes(&mut self) -> bool {
        let mut asked = (self.views.values_mut()).flat_map(AreaViewState::asked_for);
        asked.next().is_some_and(|first| first.goes) && asked.all(|asked| asked.goes)
    }

    /// Has the last stroke or gesture still being laid that stays be taken back once it is written, ended
    /// there; where none stays, the step before them all. Whether any is being laid.
    pub(crate) fn take_back_laid_last(&mut self) -> bool {
        if !self.lays() {
            return false;
        }
        let views = self.views.values_mut();
        let latest = |view: &mut AreaViewState| {
            let stays = view.asked_for().filter(|asked| !asked.goes);
            stays.map(|asked| asked.number).max()
        };
        let last = views.filter_map(|view| Some((latest(view)?, view)));
        let Some((number, view)) = last.max_by_key(|(number, _)| *number) else {
            self.further_back += 1;
            return true;
        };
        view.end_stroke();
        for asked in view.asked_for().filter(|asked| asked.number == number) {
            asked.goes = true;
        }
        true
    }

    /// Has what was last to be taken back as it was laid stay after all. Whether any is being laid.
    pub(crate) fn keep_laid_last(&mut self) -> bool {
        if !self.lays() {
            return false;
        }
        if self.further_back > 0 {
            self.further_back -= 1;
            return true;
        }
        let laid = (self.views.values_mut()).flat_map(AreaViewState::asked_for);
        let written = self.going.iter_mut().map(|step| &mut step.asked);
        let going = laid.chain(written).filter(|asked| asked.goes);
        if let Some(first) = going.min_by_key(|asked| asked.number) {
            first.goes = false;
        }
        self.going.retain(|step| step.asked.goes);
        true
    }

    pub(crate) fn camera_state(&self) -> Option<AreaCameraState> {
        self.camera_in(self.active.as_ref()?)
    }

    pub(crate) fn camera_in(&self, bundle: &str) -> Option<AreaCameraState> {
        let view = self.views.get(&view_key(bundle))?;
        Some(AreaCameraState {
            bundle: bundle.to_owned(),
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
            view.catalogue.follow(moved);
        }
    }
}

/// Goes on laying what was begun in the views this frame didn't draw.
pub(crate) fn lay_out_of_sight(editor: &mut Editor) {
    tools::lay_out_of_sight(editor);
}

/// The scenes the views show: those drawn since this was last told, which are in sight, and those of
/// the other pages open.
pub(crate) fn scenes_shown(editor: &mut Editor) -> ScenesShown {
    let open: HashSet<&str> = editor.tabs.pages().filter_map(EditorPage::scene).collect();
    let views = editor.views.area.views.values_mut();
    let shown = views.filter_map(|view| {
        let in_sight = std::mem::take(&mut view.asked);
        (in_sight || open.contains(view.bundle.as_str())).then(|| (view.bundle.clone(), in_sight))
    });
    let shown: Vec<(String, bool)> = shown.collect();
    let shown = shown.into_iter().map(|(bundle, in_sight)| {
        let hidden = flagged_rows(editor, &bundle).hidden;
        (bundle, SceneShown { hidden, in_sight })
    });
    shown.collect()
}

/// How much of the ground round what a saved group holds is seen as it opens.
const ROUND_A_GROUP: Meters = Meters(4.0);

pub(super) fn fit_once(editor: &mut Editor, view_key: &str, snapshot: &AreaSnapshot) {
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

/// The map of the bundle under the view's camera: on the scene page worked on with the view's
/// tools; on another page only looked around.
pub(super) fn canvas(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: AreaSnapshot) {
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
    let floor = snapshot.inside(editor).and_then(|inside| {
        let building = snapshot.stood(&inside.building)?;
        WorkedFloor::of(&inside.building, building, inside.storey)
    });
    let canvas = AreaCanvas::new(rect, camera, snapshot.picture.area.clone()).on_floor(floor);
    let held = editor.views.area.view(view_key).held_ground;
    let hovered = response
        .hover_pos()
        .filter(|_| response.hovered())
        .or_else(|| held.map(|ground| canvas.to_screen(ground)));
    let pointer_ground = hovered.and_then(|p| canvas.to_ground(p));
    let picked = editor.views.area.viewports.picked(view_key);
    let picked = picked.map(|picked| StagePick {
        at: picked.at,
        node: (picked.node.as_ref()).and_then(|node| snapshot.place_of(editor, node)),
    });
    let drawn_over = editor.views.area.viewports.drawn_over(view_key);
    if let Some(ground) = pointer_ground {
        editor.views.area.hover = Some(AreaHover {
            area: bundle.clone(),
            ground,
        });
    }
    let is_area = matches!(snapshot.pictured, Pictured::Area(_));
    if response.clicked() || response.drag_started() {
        response.request_focus();
    }
    let typing = ui.ctx().text_edit_focused();
    let interrupted = typing || !editor.dialogs.is_empty() || egui::Popup::is_any_open(ui.ctx());
    let view = editor.views.area.view_mut(view_key);
    let keys = view.takes_keys(TakesKeys::Stage, response.hovered(), response.has_focus())
        && !typing
        && !editor.views.camera.flies(&response);
    let unsnapped = snapping::is_off(ui.ctx(), keys);
    // A card is put down wherever the pointer is, on the shelf it was just picked up from too.
    let view = editor.views.area.view_mut(view_key);
    let elsewhere = !keys && !interrupted && view.under_pointer.is_none();
    if elsewhere && view.draws() && ui.input(|input| EditorKey::Cancel.pressed(input)) {
        view.cancel_gesture();
        view.select_mode();
    }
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
        keys,
        unsnapped,
        in_hand: OnceCell::new(),
        would_lay: OnceCell::new(),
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
    tools::lay_strokes(editor, view_key, &frame);
    let importing = height_import::holds(editor, view_key);
    if importing {
        height_import::input(editor, ui, view_key, &frame);
    } else {
        tools::input(editor, ui, &painter, view_key, &frame);
    }
    let overlays_began = Instant::now();
    if is_area {
        editor.views.area.active = Some(bundle.clone());
    }
    overlay_soundscape_reach(editor, &painter, &frame);
    show_inside(editor, &painter, view_key, &frame);
    overlay_lights_over(&painter, &frame);
    let view = editor.views.area.view(view_key);
    let shows = |tick| view.show.contains(&tick);
    let (walk, heights, flow) = (
        shows(ShowTick::Walk),
        shows(ShowTick::Heights),
        shows(ShowTick::Flow),
    );
    if walk {
        overlay_walk(editor, &painter, view_key, &frame);
        overlay_footprints(editor, &painter, view_key, &frame);
    }
    if flow {
        overlays::overlay_flow(&painter, &frame);
    }
    if heights {
        overlay_contours(editor, &painter, view_key, &frame);
    }
    overlay_modules(editor, &painter, view_key, &frame);
    automatic::overlay(&painter, editor, view_key, &frame);
    placement::overlay_part(&painter, editor, view_key, &frame);
    if importing {
        height_import::overlay(editor, ui, &painter, view_key, &frame);
    } else {
        if is_area {
            pins::draw_pins(editor, &painter, view_key, &frame);
            area_size::draw_cut(editor, &painter, view_key, &frame);
        }
        tools::overlay(editor, &painter, view_key, &frame);
        gizmo::overlay(editor, &painter, view_key, &frame);
    }
    let tags = frame.labels.draw(&painter, |node| frame.held(&node));
    editor.views.area.view_mut(view_key).tags = tags;
    shown::overlays(ui.ctx(), overlays_began.elapsed());
    status::tell(editor, view_key, &frame);
    if frame.keys && !importing {
        tools::keys(editor, ui, view_key, &frame);
        if !frame.response.hovered() && !editor.views.area.view(view_key).draws() {
            cross(&painter, rect);
        }
    }
    if frame.keys && frame.pointer_ground.is_none() && editor.views.area.view(view_key).draws() {
        cross(&painter, rect);
    }
    show::hear(editor, view_key, &frame);
    request_viewport(editor, ui, view_key, &frame, rect);
    draw::lay_waiting(editor, view_key, &frame);
    tools::take_back_laid(editor);
    if frame.picture.area.missed_any() {
        ui.ctx().request_repaint();
    }
    ground_beside(editor, view_key, &frame);
    remember_camera(editor, view_key);
}

/// The cross in the middle of the stage, where the keys act while the pointer is elsewhere.
fn cross(painter: &egui::Painter, stage: ERect) {
    let (at, arm) = (stage.center(), 7.0);
    let stroke = egui::Stroke::new(1.5, theme::TEXT);
    painter.line_segment([at - Vec2::new(arm, 0.0), at + Vec2::new(arm, 0.0)], stroke);
    painter.line_segment([at - Vec2::new(0.0, arm), at + Vec2::new(0.0, arm)], stroke);
}

/// Dims everything the stage shows outside the building the view is inside of, so its rooms
/// stand out from the street, and marks on the storey worked on the room selected and the sides
/// that stand open.
fn show_inside(editor: &Editor, painter: &egui::Painter, view_key: &str, frame: &AreaFrame) {
    let Some(inside) = frame.inside(editor) else {
        return;
    };
    let picked = editor.views.area.view(view_key).picked_inside();
    let Some(AreaModule::Building(building)) = frame.module(&inside.building) else {
        return;
    };
    let on_screen = |corner: &engine::systems::build::Lattice| {
        frame.canvas.to_screen(building.place(corner.meters()))
    };
    let footprint: Vec<_> = (building.rooms(0).iter())
        .flat_map(|room| {
            let corners: Vec<_> = (room.iter())
                .map(|corner| building.place(corner.meters()))
                .collect();
            frame.canvas.cut_to_screen(&corners)
        })
        .collect();
    painter.add(ui::paint::wash_outside(
        painter.clip_rect(),
        &footprint,
        OUTSIDE_DIM,
    ));
    let rooms = building.rooms_laid(inside.storey.index());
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
        let is_picked =
            |picked| matches!(picked, PickedInside::Room(room) if room.place() == index);
        if picked.is_some_and(is_picked) {
            let mut outline = corners;
            outline.extend(outline.first().copied());
            painter.add(egui::Shape::line(
                outline,
                egui::Stroke::new(2.5, handles::HANDLE_INK),
            ));
        }
    }
    if let Some(PickedInside::Fitting(fitting)) = picked {
        let stroke = egui::Stroke::new(2.5, handles::HANDLE_INK);
        let points = fitting.places().points(building, inside.storey.index());
        let points: Vec<egui::Pos2> = (points.into_iter())
            .map(|at| frame.canvas.to_screen(at))
            .collect();
        match points.as_slice() {
            [at] => {
                painter.circle_stroke(*at, 12.0, stroke);
            }
            stretch => {
                painter.add(egui::Shape::line(stretch.to_vec(), stroke));
            }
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
        painter.circle_stroke(frame.canvas.to_screen(light), 9.0, stroke);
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

/// Has the ground the frame found missing worked out beside the frames, one batch at a time.
fn ground_beside(editor: &Editor, view_key: &str, frame: &AreaSnapshot) {
    let area = &frame.picture.area;
    if !area.missed_any() {
        return;
    }
    let grounding = &editor.views.area.view(view_key).grounding;
    if grounding.swap(true, Ordering::AcqRel) {
        return;
    }
    let (area, grounding) = (area.clone(), grounding.clone());
    editor
        .work
        .spawn(
            &GROUNDING,
            off_frame(move |off| {
                area.work_out_missed(off);
                grounding.store(false, Ordering::Release);
            }),
        )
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
        let shown: Vec<(NodeId, egui::Pos2)> = (frame.map.within(around))
            .filter(|(id, mark)| mark.selectable && frame.map.shows(*id))
            .filter_map(|(id, mark)| {
                let bounds = mark.footing.bounds;
                let module = frame.here(id)?;
                let (at, _) = frame
                    .canvas
                    .glance_from(middle_of(&mut ground, bounds), bounds)?;
                let pressable = rect.contains(at) && !pins.iter().any(|(pin, _)| pin.contains(at));
                pressable.then_some((module.id, at))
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
            .map(|spot| {
                let at = frame.canvas.to_screen_known(spot)?;
                rect.contains(at).then_some(at)
            })
            .collect(),
        drawing: shown_drawing(editor, view_key, frame),
        handles: handles::shown(editor, view_key, frame),
        pins: pins
            .iter()
            .map(|(rect, pin)| (pin.name(editor, &frame.names), rect.center()))
            .collect(),
        ticks: {
            use strum::VariantArray;
            let view = editor.views.area.view(view_key);
            (ShowTick::VARIANTS.iter())
                .filter(|tick| view.show.contains(tick))
                .map(|tick| tick.says())
                .collect()
        },
        hour: editor.views.area.day.hour().map(|hour| hour.0),
        spell: (editor.views.area.view(view_key).shown_spell)
            .filter(|_| frame.area_id().is_some())
            .and_then(|spell| frame.area().weather.spells.get(spell.place()))
            .map(|spell| spell.name.clone()),
        hidden: frame.flags.hidden,
        readout: editor.views.area.view(view_key).readout.said(),
    }
}

fn shown_drawing(editor: &Editor, view_key: &str, frame: &AreaFrame) -> shown::ShownDrawing {
    let view = editor.views.area.view(view_key);
    let said = draw::said(editor, view_key, frame);
    let ghost = said.as_ref().and_then(draw::GhostSaid::bounds);
    let (tip, refused) = match &said {
        Some(said) if said.refused => (None, Some(said.label.clone())),
        Some(said) => (Some(said.label.clone()), None),
        None => (None, None),
    };
    shown::ShownDrawing {
        armed: view.drawing.armed().map(Armed::key),
        tip,
        refused,
        notes: said
            .as_ref()
            .map_or_else(Vec::new, |said| said.notes.clone()),
        amount: said.as_ref().and_then(|said| said.amount),
        takes_away: said.as_ref().is_some_and(|said| said.takes_away),
        takes: said
            .as_ref()
            .map_or_else(Vec::new, |said| said.takes.clone()),
        water: said.as_ref().and_then(|said| said.water),
        ghost,
        storey: view.storey().0,
        inside: frame.inside(editor).map(|inside| inside.building),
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

/// Whether the game in hand holds the area at `bundle` as its files stand, a stroke just laid among
/// them.
fn holds(editor: &Editor, bundle: &str) -> bool {
    let project = editor.project.as_ref();
    project.is_some_and(|project| project.holds(bundle))
}

/// Asks the viewport for the picture of the next frame: the scene as it stands, the terrain as a
/// stroke shapes it, the ghost under the pointer and the cast standing where they live.
fn request_viewport(editor: &mut Editor, ui: &Ui, view_key: &str, frame: &AreaFrame, rect: ERect) {
    let pixels_per_point = ui.ctx().pixels_per_point();
    let size = [
        (rect.width() * pixels_per_point).round().max(1.0) as u32,
        (rect.height() * pixels_per_point).round().max(1.0) as u32,
    ];
    let (mut cast, mut stood) = cast::standing_in(editor, view_key, frame);
    if let Some(person) = height_import::person(editor, view_key, frame) {
        cast = cast.iter().cloned().chain([person]).collect();
    }
    let creatures = draw::ghost_creatures(editor, view_key, frame);
    if !creatures.is_empty() {
        let known = |npc: NpcId| {
            let path = frame.reader.path_of(npc)?;
            frame.content.by_path::<NpcDef>(path)
        };
        let ghosts = creatures.into_iter().filter_map(|(npc, at, facing, pose)| {
            Some(cast::standing(frame, known(npc)?, at, facing, pose).actor)
        });
        cast = cast.iter().cloned().chain(ghosts).collect();
    }
    let dragged = pins::dragged_to(editor, frame).and_then(|(pin, to)| match pin {
        pins::PinHit::Slot(slot) => Some((slot, to)),
        _ => None,
    });
    let (content, area) = (&frame.content, frame.area());
    let waiting = area_select::stand_in_slots(editor, &frame.bundle, content, area, dragged);
    if !waiting.is_empty() {
        cast = cast.iter().cloned().chain(waiting).collect();
    }
    let held = in_hand::of(editor, view_key, frame);
    let mut in_hand = AskedInHand::of(frame, held);
    let (living, growing) = cast::stocked_in_hand(editor, view_key, frame, &held.stocked);
    if !living.is_empty() {
        cast = cast.iter().cloned().chain(living).collect();
    }
    if !growing.is_empty() {
        stood = stood.iter().cloned().chain(growing).collect();
    }
    let mut ghost = tools::ghost(editor, view_key, frame);
    if !frame.behind && holds(editor, &frame.bundle) {
        editor.views.area.view_mut(view_key).written = None;
    }
    grounds::show_again(editor, view_key, frame);
    let written = editor.views.area.view(view_key).written.as_ref();
    let written = written.map(|written| written.step);
    // What a stroke wrote shows already, by the stroke itself.
    let is_shown = holds(editor, &frame.bundle)
        || written.is_some()
            && written == editor.project.as_ref().map(|project| project.files.step());
    let is_coming = frame.behind || !is_shown;
    let laid = &mut editor.views.area.view_mut(view_key).laid_by_hand;
    if is_coming {
        (in_hand, ghost) = laid.clone();
    } else {
        *laid = (in_hand.clone(), ghost.clone());
    }
    let view = editor.views.area.view(view_key);
    // A stroke shows once a dab of it is laid, and until the picture holds it. The ghost of a
    // flood shows on ground no stroke is laid over: it spreads over the ground of the picture.
    let flood = view.liquid.shown().map(|flood| &flood.stroke);
    let stroke = view.stroke.as_ref();
    let laid = stroke.filter(|stroke| stroke.has_laid());
    let stroking = match &view.written {
        Some(_) => laid,
        None => laid.or(flood).or(stroke),
    };
    let is_stroking = stroking.is_some();
    let stroke = stroking
        .map(Stroke::terrain)
        .or_else(|| Some(view.written.as_ref()?.terrain.clone()));
    let dabbed = (view.laying.back().and_then(draw::Laying::dab))
        .or_else(|| view.held_strokes.back()?.last_dab())
        .or_else(|| view.stroke.as_ref()?.last_dab())
        .or_else(|| view.written.as_ref()?.terrain.dab);
    let stroke_step = view.written.as_ref().map(|written| written.step);
    let camera = view.camera;
    let lifted = frame.inside(editor).and_then(|inside| {
        let stood = frame.stood(&inside.building)?;
        let indoors = stood.building.get(&frame.content).indoors;
        Some((HousedIn::on(stood.key, inside.storey), indoors))
    });
    let weather = view.weather(frame.area());
    let hour = editor.views.area.day.lit(&frame.content);
    let (outlines, shapes) = (view.outlines.sets(), view.outlines.shapes());
    let repaint = view.stroke.is_some() || ghost_moves(view);
    let paints = (view.drawing.armed()).and_then(|armed| match frame.kind_of(armed)? {
        Kind::Terrain(terrain) => frame.content.by_path(frame.reader.path_of(terrain)?),
        _ => None,
    });
    editor.views.area.viewports.request(Request {
        key: view_key.to_owned(),
        size,
        pixels_per_point: ui.ctx().pixels_per_point(),
        live: None,
        camera,
        transform: frame.canvas.transform(),
        picture: frame.picture.clone(),
        pictured_of: Some(PicturedOf {
            bundle: frame.bundle.clone(),
            step: frame.step,
            scene: frame.pictured_in,
        }),
        stroke_step,
        stroking: is_stroking,
        dabbed,
        weather,
        hour,
        rained: weather.rain,
        clouds: ViewClouds::AsTheyDrift,
        content: frame.content.clone(),
        stroke,
        paints,
        ghost,
        in_hand,
        cast,
        silent: false,
        effect: None,
        stood,
        lifted: lifted.map(|(housed, _)| housed),
        indoors: lifted.and_then(|(_, indoors)| indoors),
        outlines,
        shapes,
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
        .map_or(0, |project| project.content_generation);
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

/// What the sky the view of `snapshot`'s bundle is shown under makes of the modules of its own scene:
/// the same marks for as long as the scene, the content and the sky are.
pub(crate) fn sky_marks(editor: &mut Editor, snapshot: &AreaSnapshot) -> Arc<SkyMarks> {
    let sky = shown_sky(editor, snapshot);
    let generation = editor
        .project
        .as_ref()
        .map_or(0, |project| project.content_generation);
    let shown_under = (snapshot.made, generation, sky.sky());
    let view = editor.views.area.views.get_mut(&view_key(&snapshot.bundle));
    let kept = view.map(|view| &mut view.by_sky);
    match kept {
        Some(Some((under, marks))) if *under == shown_under => marks.clone(),
        kept => {
            let marks = Arc::new(SkyMarks::of(snapshot, sky));
            if let Some(kept) = kept {
                *kept = Some((shown_under, marks.clone()));
            }
            marks
        }
    }
}

/// Hears the listening point of the area again once the sky it was heard under has moved on.
fn ghost_moves(view: &AreaViewState) -> bool {
    view.draws()
}

/// What a view shows of its bundle: the scene as the editor holds it, the picture it makes with
/// what is hidden left out, and the copies being edited in place.
#[derive(Clone)]
pub struct AreaSnapshot {
    pub content: Content,
    pub bundle: String,
    parts: SnapshotParts,
    /// The step of the files that `content` and what it is pictured as hold.
    pub step: FilesStep,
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

/// A snapshot of a view, with the files and the picture it is of.
struct SnapshotCache {
    /// The step the files it was read from were at.
    read_at: FilesStep,
    scene: Arc<PicturedScene>,
    snapshot: SnapshotParts,
}

#[derive(Clone)]
pub struct SnapshotParts {
    /// Made anew only when what the snapshot holds is, so what is found from it may be kept
    /// until this changes: a number no other snapshot nor any stroke's revision has.
    pub made: u64,
    pub pictured: Pictured,
    pub picture: Arc<Picture>,
    /// The version of its scene the picture shows, where it is known.
    pictured_in: Option<SceneVersion>,
    /// What leads from the scene the picture shows to this one, and back.
    since_pictured: Arc<[NodesSince; 2]>,
    /// The bundle's scene as its files read now, its ids those of `reader`, with its version.
    pub doc: Arc<SceneDoc>,
    version: SceneVersion,
    pub reader: Arc<FolderReader>,
    pub flags: Arc<SceneFlags>,
    /// The rows of the scene its user hid.
    flagged: SceneRows,
    /// The names players read, by the path of the file that carries each.
    pub names: Arc<HashMap<String, String>>,
    /// The map of the scene as the picture shows it, which an edit reaches with the picture.
    pub(crate) map: Arc<SceneMap>,
    /// What the selection asked about last takes.
    picked: Arc<Mutex<Option<Arc<Picked>>>>,
    /// What each card asked about lays, by `reader`: finding it reads the card's file.
    kinds: Arc<Mutex<HashMap<Armed, Option<Kind>>>>,
    /// What the groups asked about hold, by `reader`.
    groups: HeldGroups,
    /// The names things take in the bundle, in lower case, once one is asked for.
    object_names: Arc<OnceLock<Arc<HashSet<String>>>>,
}

/// The names things take in a bundle, which tell a name that is free there.
pub struct ObjectNames {
    held: Arc<HashSet<String>>,
    given: HashSet<String>,
}

impl ObjectNames {
    /// `name`, or the first made of it that is free, which is taken from then on.
    pub fn take(&mut self, name: &str) -> String {
        let fresh = crate::rows::first_free(name, |name| {
            let name = name.to_ascii_lowercase();
            self.held.contains(&name) || self.given.contains(&name)
        });
        self.given.insert(fresh.to_ascii_lowercase());
        fresh
    }
}

/// What a selection takes on the map.
pub struct Picked {
    parts: HashSet<String>,
    /// The modules selected, and every visible module inside a selected folder, in tree order.
    pub modules: Arc<[String]>,
    ids: HashSet<NodeId>,
    /// The ground they lie on, when they take room.
    pub covers: Option<Rect<Meters>>,
    /// The box around what the selected folders hold on the map, with the label of the first, when
    /// a folder is selected.
    pub folder: Option<(Rect<Meters>, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bodies {
    Nearest,
    All,
}

pub struct AreaFrame<'a> {
    pub snapshot: AreaSnapshot,
    pub canvas: AreaCanvas,
    pub pointer: Option<Pos2>,
    pub pointer_ground: Option<Pos<Meters>>,
    /// What the world last found in the picture, where it looked, by where the scene has it.
    picked: Option<StagePick<String>>,
    /// The ground the viewport last drew the scene over, once it has.
    drawn_over: Option<Rect<Meters>>,
    pixels_per_point: f32,
    pub response: &'a egui::Response,
    pub labels: AreaLabels,
    /// Whether the stage has the keys: the pointer is over it or it was clicked last, and no
    /// text is being typed.
    pub keys: bool,
    pub unsnapped: bool,
    /// What the card in hand would stand, once asked for.
    in_hand: OnceCell<InHand>,
    /// What it would lay, once asked for: its gesture may be held against much of the scene.
    would_lay: OnceCell<Option<draw::Laid>>,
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
    /// waiting for the folder to load again. While a height picture is being laid it stands on the
    /// ground of that.
    pub(crate) fn for_view(editor: &mut Editor, view_key: &str) -> Option<Self> {
        let mut snapshot = Self::as_loaded(editor, view_key)?;
        let project = editor.project.as_ref();
        let laying = editor.views.area.view_mut(view_key).height_import.as_mut();
        if let Some(parts) = laying.and_then(|laying| laying.stands(project, &snapshot)) {
            snapshot.parts = parts;
        }
        Some(snapshot)
    }

    /// The snapshot of an open view on the ground its area loaded with.
    fn as_loaded(editor: &mut Editor, view_key: &str) -> Option<Self> {
        editor.views.area.views.get_mut(view_key)?.asked = true;
        let project = editor.project.as_ref()?;
        let content = project.staged()?;
        let step = project.content_step()?;
        let files = project.files.step();
        let view = editor.views.area.views.get(view_key)?;
        let bundle = view.bundle.clone();
        let Some(scene) = project.pictured(&bundle).cloned() else {
            // The content doesn't hold it yet, as one just made or renamed: nothing of it is worked
            // out until the load that does.
            editor.views.area.view_mut(view_key).cache = None;
            return None;
        };
        let read_yet = nodes::read_yet(project, &bundle);
        let cached = view.cache.as_ref();
        if cached.is_none() && !read_yet {
            return None;
        }
        let flagged = flagged_rows(editor, &bundle);
        let as_read =
            |cache: &SnapshotCache| cache.read_at == files && cache.snapshot.flagged == flagged;
        let current = cached.filter(|cache| Arc::ptr_eq(&cache.scene, &scene));
        // The bundle's files changed and it is read again off the frame; until it is, the view goes
        // on showing it as it was.
        let behind = !read_yet && !cached.is_some_and(as_read);
        let parts = match current.filter(|cache| behind || as_read(cache)) {
            Some(cache) => cache.snapshot.clone(),
            None => {
                let drawn = cached.map(|cache| (cache.read_at, cache.snapshot.clone()));
                let (read_at, reader, doc, version) = match &drawn {
                    Some((read_at, drawn)) if behind => {
                        let (reader, doc) = (drawn.reader.clone(), drawn.doc.clone());
                        (*read_at, reader, doc, drawn.version)
                    }
                    _ => {
                        let def = scene
                            .map
                            .doc()
                            .bundle()
                            .shared_by(nodes::bundle_of(editor, &bundle)?);
                        let reader = editor.reader()?;
                        let changed = drawn.as_ref().and_then(|(read_at, drawn)| {
                            let nodes = project.nodes_changed(&bundle, *read_at)?;
                            let same_ids = drawn.reader.scope().same_ids(reader.scope());
                            same_ids.then(|| Arc::new(nodes))
                        });
                        let of_same_files = drawn.as_ref().is_some_and(|(read_at, drawn)| {
                            *read_at == files && Arc::ptr_eq(&drawn.reader, &reader)
                        });
                        let doc = match drawn.as_ref().map(|(_, drawn)| &drawn.doc) {
                            Some(doc) if doc.bundle().holds(&def) => doc.clone(),
                            Some(doc) if of_same_files || doc.bundle().same_scene(&def) => {
                                Arc::new(doc.reading(def))
                            }
                            Some(doc) if let Some(nodes) = changed => {
                                Arc::new(doc.changed(def, nodes))
                            }
                            _ => Arc::new(SceneDoc::of(def)),
                        };
                        (files, reader, doc, project.files.scene_version(&bundle)?)
                    }
                };
                let read = SceneRead {
                    doc,
                    version,
                    reader,
                    flagged,
                };
                let drawn = drawn.as_ref().map(|(_, drawn)| drawn);
                let parts = SnapshotParts::read(editor, &scene, read, drawn);
                let view = editor.views.area.view_mut(view_key);
                let drawn = view.cache.replace(SnapshotCache {
                    read_at,
                    scene,
                    snapshot: parts.clone(),
                });
                crate::pools::drop_in_background(drawn);
                parts
            }
        };
        let snapshot = Self {
            content,
            bundle,
            parts,
            step,
            behind,
        };
        snapshot.settle(editor, view_key);
        Some(snapshot)
    }

    /// Has what the view holds of its scene go on to the scene this shows, and lets go of what that
    /// holds no more.
    fn settle(&self, editor: &mut Editor, view_key: &str) {
        let Some(project) = editor.project.as_ref().filter(|_| !self.behind) else {
            return;
        };
        let Some(view) = editor.views.area.views.get_mut(view_key) else {
            return;
        };
        let follow = |node: &mut HeldNode| node.follow(project, self.version);
        view.drawing.set.follow(project, self.version);
        let spells = &self.area().weather.spells;
        (view.shown_spell).take_if(|spell| !spell.stays(spells.len()));
        // The points and sides of a shape are told by their places in it.
        view.drag.take_if(|drag| match drag {
            AreaDrag::Handle { node, .. } => !node.is_unchanged(project, self.version),
            _ => false,
        });
        view.pin
            .take_if(|pin| pin.follow(project) == Err(Unplaced::Gone));
        view.copy_part.take_if(|part| {
            let group = project.files.scene_version(part.part.bundle());
            let part_stands =
                group.map_or(Err(Unplaced::Gone), |now| part.part.follow(project, now));
            [follow(&mut part.node), part_stands].contains(&Err(Unplaced::Gone))
        });
        view.inside.take_if(|inside| {
            let gone = follow(&mut inside.building) == Err(Unplaced::Gone);
            let building = self.placed(project, &inside.building);
            gone || building
                .is_some_and(|at| !matches!(self.module(&at), Some(AreaModule::Building(_))))
        });
        let picked = view.inside.as_mut().and_then(|inside| {
            let building = self.placed(project, &inside.building)?;
            let AreaModule::Building(held) = self.module(&building)? else {
                return None;
            };
            let stays = inside.picked.as_mut()?.stays(held, inside.storey);
            (!stays).then_some((inside, building))
        });
        if let Some((inside, building)) = picked {
            inside.picked = None;
            // With the building still selected, the delete key would take all of it.
            if editor.selection.parts == [building] {
                editor.unselect_parts();
            }
        }
        automatic::settle(editor, view_key, self);
        handles::settle(editor, view_key, self);
    }

    /// `node`, one of the scene as this shows it, to hold on to.
    pub fn held(&self, node: &str) -> HeldNode {
        HeldNode::new(&self.bundle, node, self.version)
    }

    fn placed(&self, project: &Project, node: &HeldNode) -> Option<String> {
        node.place(project, self.version).ok()
    }

    /// Where the scene as this shows it has `node`.
    pub(crate) fn place_of(&self, editor: &Editor, node: &HeldNode) -> Option<String> {
        self.placed(editor.project.as_ref()?, node)
    }

    /// Where the files hold `node`, one of the scene as this shows it: the files may have changed
    /// since.
    pub(crate) fn in_files(&self, editor: &Editor, node: &str) -> Option<String> {
        self.stands(editor, node).ok()
    }

    /// Where the files hold `node`, of the scene as this shows it, or why that isn't told.
    pub(crate) fn stands(&self, editor: &Editor, node: &str) -> Result<String, &'static str> {
        editor.stands(&self.held(node))
    }

    /// Where the files hold each of `nodes`, of the scene as this shows it: where they lack one, its user
    /// is told.
    pub(crate) fn filed(&self, editor: &mut Editor, nodes: &[String]) -> Option<Vec<String>> {
        let stand: Result<Vec<String>, _> = (nodes.iter())
            .map(|node| self.stands(editor, node))
            .collect();
        stand.map_err(|why| editor.warn(why)).ok()
    }

    /// Has `act`, on nodes by where this shows them, done once it is told where the files have them.
    pub(crate) fn once_told(
        &self,
        editor: &mut Editor,
        act: impl FnOnce(&mut Editor, &AreaSnapshot) + Send + Sync + 'static,
    ) {
        let listed = self.clone();
        let act = move |editor: &mut Editor| act(editor, &listed);
        editor.once_told(&self.bundle, self.version, act);
    }

    /// Has `act` done on what is selected of the scene, once it is told where this shows that. Where
    /// something else is selected by then, or nothing of it is left, its user is told instead.
    pub(crate) fn once_selected(
        &self,
        editor: &mut Editor,
        act: impl FnOnce(&mut Editor, &AreaSnapshot) + Send + Sync + 'static,
    ) {
        let parts = selected_parts_of(editor, &self.bundle);
        let Some(version) = editor.selection.of().filter(|_| !parts.is_empty()) else {
            return act(editor, self);
        };
        let held = |part: &String| HeldNode::new(&self.bundle, part, version);
        let asked: Vec<HeldNode> = parts.into_iter().map(held).collect();
        let listed = self.clone();
        editor.once_told(&self.bundle, version, move |editor| {
            let stand = asked
                .iter()
                .filter_map(|part| listed.place_of(editor, part));
            let stand: HashSet<String> = stand.collect();
            if stand.is_empty() {
                editor.warn(NOT_THERE);
            } else if stand != listed.selected(editor) {
                editor.warn("Something else is selected by now");
            } else {
                act(editor, &listed);
            }
        });
    }

    /// Whether this shows the scene as the files hold it.
    pub(crate) fn is_of_files(&self, editor: &Editor) -> bool {
        let project = editor.project.as_ref();
        let version = project.and_then(|project| project.files.scene_version(&self.bundle));
        version == Some(self.version)
    }

    /// What is selected of the scene, by where this shows it.
    pub(crate) fn selected(&self, editor: &Editor) -> HashSet<String> {
        self.selected_in_order(editor).into_iter().collect()
    }

    /// What is selected of the scene, by where this shows it, in the order it was.
    pub(crate) fn selected_in_order(&self, editor: &Editor) -> Vec<String> {
        let parts = selected_parts_of(editor, &self.bundle);
        let Some(version) = editor.selection.of().filter(|_| !parts.is_empty()) else {
            return Vec::new();
        };
        if version == self.version {
            return parts.into_iter().cloned().collect();
        }
        let held = |part: &String| HeldNode::new(&self.bundle, part, version);
        let parts = parts.into_iter().map(held);
        parts
            .filter_map(|part| self.place_of(editor, &part))
            .collect()
    }

    /// Selects `parts` of the scene, by where this shows them.
    pub(crate) fn select(&self, editor: &mut Editor, parts: Vec<String>) {
        editor.select(RowSelection::nodes(&self.bundle, parts, self.version));
    }

    /// The building the view is inside of, by where this shows it.
    pub(crate) fn inside(&self, editor: &Editor) -> Option<InsideNow> {
        let view = editor.views.area.views.get(&view_key(&self.bundle))?;
        let inside = view.inside.as_ref()?;
        Some(InsideNow {
            building: self.place_of(editor, &inside.building)?,
            storey: inside.storey,
        })
    }

    /// The snapshot of `bundle`, of which there is a view from here on.
    pub fn for_bundle(editor: &mut Editor, bundle: &str) -> Option<Self> {
        editor.views.area.ensure_view(bundle);
        Self::for_view(editor, &view_key(bundle))
    }

    /// What a view of this shows once its scene stands as in `scene` instead.
    fn standing_in(&self, project: Option<&Project>, scene: &PicturedScene) -> SnapshotParts {
        SnapshotParts {
            made: brush::next_revision(),
            pictured_in: scene.version,
            since_pictured: since_pictured(project, scene.version, self.version),
            picture: scene.picture.clone(),
            map: scene.map.clone(),
            picked: Arc::default(),
            object_names: Arc::default(),
            ..self.parts.clone()
        }
    }

    /// The scene as `picture` shows it instead.
    fn pictured_as(&self, picture: Picture, off: &OffFrame) -> PicturedScene {
        PicturedScene::shown(
            &self.content,
            (
                self.pictured,
                self.map.doc().bundle().clone(),
                self.pictured_in,
            ),
            picture,
            &self.flagged.hidden,
            Some(MapBefore {
                area: self.area(),
                map: &self.map,
                changed: None,
            }),
            off,
        )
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

    /// Whether the saved group at `path` can be laid.
    fn has_group(&self, path: &str) -> bool {
        self.content.by_path::<GroupDef>(path).is_some()
    }

    pub(crate) fn in_map(&self, ground: Pos<Meters>) -> bool {
        self.size().bounds().contains(ground)
    }

    /// The bundle's own scene, as its files read now.
    pub fn nodes(&self) -> &[SceneNode] {
        self.doc.nodes()
    }

    /// What the card `armed` lays, as its file reads: none where it doesn't.
    pub(crate) fn kind_of(&self, armed: &Armed) -> Option<Kind> {
        let mut kinds = self.kinds.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(kind) = kinds.get(armed) {
            return kind.clone();
        }
        let kind = Kind::of(armed, &self.reader);
        kinds.insert(armed.clone(), kind.clone());
        kind
    }

    /// The node of the scene a tree row stands for.
    pub(crate) fn scene_node(&self, id: &str) -> Option<&SceneNode> {
        self.doc.at(id)
    }

    /// How many modules the folder of the tree row `id` holds, however deep.
    pub(crate) fn count_inside(&self, id: &str) -> usize {
        self.doc.id(id).map_or(0, |id| self.doc.inside(id))
    }

    pub fn module(&self, pointer: &str) -> Option<&AreaModule> {
        self.doc.module_at(pointer).map(|module| module.module)
    }

    /// What `node` reads as wherever it is listed or told of.
    pub(crate) fn node_label(&self, node: &SceneNode) -> String {
        shapes::node_label(node, self.reader.as_ref(), self.names.as_ref())
    }

    /// What `module` is, said by its name or by what it names.
    pub(crate) fn label(&self, module: &AreaModule) -> String {
        shapes::label(module, self.reader.as_ref(), self.names.as_ref())
    }

    /// What the thing at `path` is called: the name players read, or its file's.
    pub(crate) fn called(&self, path: &str) -> String {
        self.names.called(path)
    }

    /// Where this has the node the scene pictured has at `pointer`.
    pub(crate) fn since_pictured(&self, pointer: &str) -> Option<String> {
        let [since, _] = &*self.since_pictured;
        since.place(pointer)
    }

    /// The places among the modules of the picture of those that are or are brought by the node at
    /// `pointer`, which the scene it shows may have elsewhere.
    pub(crate) fn placed_at(&self, pointer: &str) -> Range<u32> {
        let [_, back] = &*self.since_pictured;
        let pictured = back.place(pointer);
        pictured.map_or(0..0, |pointer| self.area().placed_by(&pointer))
    }

    /// The building at `pointer` as it stands.
    pub(crate) fn stood(&self, pointer: &str) -> Option<&AreaBuilding> {
        let area = self.area();
        self.placed_at(pointer)
            .find_map(|placed| area.building(area.key_of(placed)?.into()))
    }

    /// The modules of the picture that are or are brought by the node at `pointer`.
    fn placed_by(&self, pointer: &str) -> impl Iterator<Item = &PlacedModule> {
        let placed = self.placed_at(pointer);
        placed.map(|placed| &self.picture.placed[placed as usize])
    }

    pub fn module_bounds(&self, pointer: &str) -> Option<Rect<Meters>> {
        self.bounds_of(self.doc.module_at(pointer)?)
    }

    /// What the copy of a saved group at `pointer` covers on the ground, as the picture shows it.
    pub(crate) fn covered_by(&self, pointer: &str) -> Option<Rect<Meters>> {
        placement::covered(self.placed_by(pointer))
    }

    /// Where `module`, one of the bundle's own, takes room on the map.
    pub(crate) fn bounds_of(&self, module: DocModule) -> Option<Rect<Meters>> {
        let placed = match module.module {
            AreaModule::Group(_) => self.covered_by(module.pointer),
            _ => None,
        };
        shapes::bounds(module.module, placed)
    }

    /// Where `module`, one of the bundle's own, lies on the ground, when it takes room: as the map
    /// holds it, or worked out for one that is another than the picture shows.
    fn footing(&self, module: DocModule) -> Option<Arc<Footing>> {
        let bounds = self.bounds_of(module)?;
        let mapped = self.mark_of(module);
        let footing = mapped
            .map(|mark| mark.footing.clone())
            .filter(|footing| footing.bounds == bounds);
        Some(footing.unwrap_or_else(|| {
            let bodies = &self.area().bodies;
            let footing = Footing::of(&self.content, &self.reader, module.module, bounds, bodies);
            Arc::new(footing)
        }))
    }

    /// Whether the map draws `module`.
    pub(crate) fn shown(&self, module: DocModule) -> bool {
        !self.flags.hidden(module.pointer)
    }

    /// Every module of the bundle that takes room on the map within `reach`, in no order.
    pub(crate) fn placed_within(&self, reach: Rect<Meters>) -> impl Iterator<Item = DocModule<'_>> {
        let within = self.map.within(reach);
        within.filter_map(|(id, _)| self.here(id))
    }

    /// Whether the map lets the pointer at the module: not hidden.
    pub(crate) fn pickable(&self, pointer: &str) -> bool {
        !self.flags.hidden(pointer)
    }

    /// The module under `ground`, the smallest when several cover it.
    pub fn hit(&self, ground: Pos<Meters>) -> Option<String> {
        self.smallest_at(ground, EDGE_REACH)
    }

    /// The module the pointer at `screen` picks: the one standing the prop the picture shows there,
    /// else the nearest one whose standing body the pointer's ray passes through, else the smallest
    /// one covering the ground under it.
    fn hit_at(
        &self,
        canvas: &AreaCanvas,
        screen: Pos2,
        ground: Option<Pos<Meters>>,
        stage: Option<&StagePick<String>>,
    ) -> Option<String> {
        let shown = stage
            .and_then(|stage| stage.node.as_deref())
            .filter(|origin| self.doc.module_at(origin).is_some() && self.pickable(origin));
        if let Some(origin) = shown {
            return Some(origin.to_owned());
        }
        let standing = self.entered(canvas.origin().ray(canvas.ray(screen)));
        standing.or_else(|| self.smallest_at(ground?, edge_reach(canvas.scale())))
    }

    /// The nearest module the map shows and lets the pointer at whose standing body `ray` enters.
    fn entered(&self, ray: WorldRay) -> Option<String> {
        self.bodies_along(ray, Bodies::Nearest)
            .into_iter()
            .next()
            .map(|(_, node)| node)
    }

    /// The modules whose standing bodies `ray` enters, with how far along it: looked for a step at a
    /// time, nearest first, where the ray passes no higher over the ground than the tallest of them
    /// stands, until it is under the ground, which hides what lies farther.
    fn bodies_along(&self, ray: WorldRay, wanted: Bodies) -> Vec<(f64, String)> {
        let bounds = self.size().bounds();
        let heights = self.picture.area.heights.at_hand();
        let along = ray.direction.xz().length();
        let step = PICK_STEP.0 / along.max(1e-3);
        let Some((mut start, mut to)) = over_ground(ray, bounds) else {
            return Vec::new();
        };
        // The ground and its bodies are told from the ray's start no finer than they are drawn from
        // there, so a pick along a far ray makes no ground the view doesn't show.
        let first_under = |lowered: Meters, span| {
            let origin = ray.origin - DVec3::Y * lowered.0;
            heights.first_under_as_told(origin, ray.direction, span, PICK_FINENESS)
        };
        if let Some(lands) = first_under(Meters(0.0), (start, to)) {
            // What is set into a slope begins under the ground in front of it.
            to = to.min(lands + step);
        }
        let mut found: Vec<(f64, &str)> = Vec::new();
        while let Some(low) = first_under(self.map.tallest(), (start, to)) {
            let end = (low + step).min(to);
            let reach = Rect::from_points([ray.landing(low), ray.landing(end)]);
            let spacing = Meters(end / PICK_FINENESS);
            for (id, mark) in self.map.within(reach) {
                if !mark.selectable || mark.stands.0 <= 0.0 || !self.map.shows(id) {
                    continue;
                }
                let body = StandingBox::on(
                    |at| heights.height_at_spacing(at, spacing),
                    mark.footing.bounds,
                    mark.stands.0,
                );
                let Some(entered) = body.entered_by(ray) else {
                    continue;
                };
                if let Some(module) = self.here(id)
                    && !found.iter().any(|(_, node)| *node == module.pointer)
                {
                    found.push((entered, module.pointer));
                }
            }
            let is_enough = wanted == Bodies::Nearest && found.iter().any(|(at, _)| *at <= end);
            if is_enough || end >= to {
                break;
            }
            start = end;
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found
            .into_iter()
            .map(|(at, node)| (at, node.to_owned()))
            .collect()
    }

    fn all_under(&self, ray: WorldRay, ground: Option<Pos<Meters>>) -> Vec<String> {
        let mut under: Vec<String> = (self.bodies_along(ray, Bodies::All).into_iter())
            .map(|(_, node)| node)
            .collect();
        let mut covering: Vec<(f64, String)> = (ground.into_iter())
            .flat_map(|ground| self.map.at(ground))
            .filter(|(id, mark)| mark.selectable && self.map.shows(*id))
            .filter_map(|(id, mark)| {
                let node = self.here(id)?.pointer.to_owned();
                Some((mark.footing.bounds.area(), node))
            })
            .collect();
        covering.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, node) in covering {
            if !under.contains(&node) {
                under.push(node);
            }
        }
        under
    }

    /// The smallest module the map shows under `ground`: a place only from within `reach` of its
    /// edge, so what stands in it and the ground it covers stay in the pointer's reach.
    fn smallest_at(&self, ground: Pos<Meters>, reach: Meters) -> Option<String> {
        (self.map.at(ground))
            .filter(|(id, mark)| mark.selectable && self.map.shows(*id))
            .filter_map(|(id, mark)| Some((self.here(id)?, mark.footing.bounds)))
            .filter(|(module, _)| match module.module {
                AreaModule::Place(place) => (place.outlines.iter())
                    .any(|outline| lay::from_edge(outline, ground) <= reach.0),
                _ => true,
            })
            .min_by(|(_, a), (_, b)| a.area().total_cmp(&b.area()))
            .map(|(module, _)| module.pointer.to_owned())
    }

    /// The mark of `module` of the scene, where it is the very module that was mapped.
    fn mark_of(&self, module: DocModule) -> Option<&Mark> {
        let [_, back] = &*self.since_pictured;
        let mapped = self.map.doc().module_at(&back.place(module.pointer)?)?;
        std::ptr::eq(mapped.module, module.module)
            .then(|| self.map.mark(mapped.id))
            .flatten()
    }

    /// The module of the scene mapped that is known there as `id`, where it lies in this one as it did.
    fn here(&self, id: NodeId) -> Option<DocModule<'_>> {
        let mapped = self.map.doc();
        let now = (self.doc).module_at(&self.since_pictured(mapped.pointer(id)?)?)?;
        let was = mapped.module(id)?;
        let is_there = std::ptr::eq(was, now.module)
            || (was.kind() == now.module.kind()
                && self.bounds_of(now) == self.map.mark(id).map(|mark| mark.footing.bounds));
        is_there.then_some(now)
    }

    /// The piece of the place at `pointer` whose edge a pointer on `ground` is at, where it has
    /// several: the smaller of two that share the edge.
    fn piece_at(&self, pointer: &str, ground: Pos<Meters>, scale: f32) -> Option<PickedPiece> {
        let AreaModule::Place(place) = self.module(pointer)? else {
            return None;
        };
        let reach = edge_reach(scale).0.max(EDGE_REACH.0);
        let pieces = place.outlines.iter().enumerate();
        let near = pieces.filter(|(_, outline)| lay::from_edge(outline, ground) <= reach);
        near.min_by(|(_, a), (_, b)| {
            let far = |outline: &[Pos<Meters>]| lay::from_edge(outline, ground);
            let size = |outline: &[Pos<Meters>]| enclose::area_of(outline);
            (far(a).total_cmp(&far(b))).then(size(a).total_cmp(&size(b)))
        })
        .filter(|_| place.outlines.len() > 1)
        .and_then(|(piece, _)| PickedPiece::of(&place.outlines, piece))
    }

    /// What the selection `parts` takes on the map.
    pub fn picked(&self, parts: &HashSet<String>) -> Arc<Picked> {
        let mut last = self.picked.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(picked) = last.as_ref().filter(|picked| picked.parts == *parts) {
            return picked.clone();
        }
        let picked = Arc::new(self.picked_by(parts));
        *last = Some(picked.clone());
        picked
    }

    fn picked_by(&self, parts: &HashSet<String>) -> Picked {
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
        let bounds = taken.iter().filter_map(|module| self.bounds_of(*module));
        Picked {
            parts: parts.clone(),
            covers: bounds.reduce(|a, b| a.union(&b)),
            ids: taken.iter().map(|module| module.id).collect(),
            modules: (taken.iter())
                .map(|module| module.pointer.to_owned())
                .collect(),
            folder: self.folder_box(parts),
        }
    }

    fn folder_box(&self, parts: &HashSet<String>) -> Option<(Rect<Meters>, String)> {
        let folders: Vec<NodeId> = parts
            .iter()
            .filter_map(|part| self.doc.id(part))
            .filter(|&id| self.doc.node(id).is_some_and(nodes::is_group))
            .collect();
        let first = folders
            .iter()
            .min_by_key(|&&id| self.doc.pointer(id))
            .and_then(|&id| self.doc.node(id))?;
        let label = self.node_label(first);
        let bounds = folders
            .iter()
            .flat_map(|&folder| self.doc.modules_under(folder))
            .filter(|module| self.pickable(module.pointer) && is_selectable(module.module))
            .filter_map(|module| self.bounds_of(module))
            .reduce(|a, b| a.union(&b))?;
        Some((bounds, label))
    }

    /// The floors, buildings and ways that lie on or near the ground of `reach`, those copies bring
    /// among them, as the picture has them.
    pub(super) fn on_ground_within(
        &self,
        reach: Rect<Meters>,
    ) -> impl Iterator<Item = &PlacedModule> {
        let near = self.map.on_ground.near(&self.picture.area, reach);
        near.into_iter()
            .filter_map(|at| self.picture.placed.get(at as usize))
    }

    /// The names things take in the bundle: its own, as the editor holds them, and those its
    /// copies bring.
    pub(crate) fn object_names(&self) -> ObjectNames {
        let held = self.object_names.get_or_init(|| {
            let own = (self.doc.of_kind(AreaModuleKind::Thing)).filter_map(|module| {
                match module.module {
                    AreaModule::Thing(thing) => thing.name.as_deref(),
                    _ => None,
                }
            });
            let brought = area::objects(&self.picture.placed);
            let brought = brought.filter_map(|(_, object)| object.name.as_deref());
            Arc::new(own.chain(brought).map(str::to_ascii_lowercase).collect())
        });
        ObjectNames {
            held: held.clone(),
            given: HashSet::new(),
        }
    }
}

/// How far along the ground a pick looks at a time.
const PICK_STEP: Meters = Meters(32.0);

/// How near a place's edge the pointer picks it: on the screen, and on the ground where no screen
/// says how near that is.
const EDGE_PIXELS: f32 = 8.0;
const EDGE_REACH: Meters = Meters(0.5);

/// How many times farther along its ray than the ground's samples lie apart a pick reads the
/// ground under a body: about what a pixel takes in from there.
const PICK_FINENESS: f64 = 512.0;

/// From where to where along `ray` it runs over `bounds`: none where it never does.
fn over_ground(ray: WorldRay, bounds: Rect<Meters>) -> Option<(f64, f64)> {
    let (mut enter, mut exit) = (0.0f64, f64::INFINITY);
    for (origin, direction, min, max) in [
        (
            ray.origin.x,
            ray.direction.x,
            bounds.min_x(),
            bounds.max_x(),
        ),
        (
            ray.origin.z,
            ray.direction.z,
            bounds.min_y(),
            bounds.max_y(),
        ),
    ] {
        if direction.abs() < 1e-6 {
            if origin < min || origin > max {
                return None;
            }
            continue;
        }
        let (a, b) = ((min - origin) / direction, (max - origin) / direction);
        enter = enter.max(a.min(b));
        exit = exit.min(a.max(b));
    }
    (enter <= exit).then_some((enter, exit))
}

/// What leads from the scene in the version `pictured` to it in the version `version`, and back.
fn since_pictured(
    project: Option<&Project>,
    pictured: Option<SceneVersion>,
    version: SceneVersion,
) -> Arc<[NodesSince; 2]> {
    let ways = [(pictured, Some(version)), (Some(version), pictured)];
    Arc::new(ways.map(|(was, now)| {
        let led = project.zip(was.zip(now));
        led.map_or(NodesSince::Unknown, |(project, (was, now))| {
            project.nodes_between(was, now)
        })
    }))
}

/// The scene of a bundle as its files read, and the rows of it hidden.
struct SceneRead {
    doc: Arc<SceneDoc>,
    version: SceneVersion,
    reader: Arc<FolderReader>,
    flagged: SceneRows,
}

impl SnapshotParts {
    /// The snapshot of the scene `read` as `content` has it pictured. Of `drawn` it keeps what the
    /// scene's rows show.
    fn read(
        editor: &mut Editor,
        scene: &PicturedScene,
        read: SceneRead,
        drawn: Option<&SnapshotParts>,
    ) -> SnapshotParts {
        let SceneRead {
            doc,
            version,
            reader,
            flagged,
        } = read;
        let flags = match drawn.filter(|drawn| drawn.doc.lies_as(&doc) && drawn.flagged == flagged)
        {
            Some(drawn) => drawn.flags.clone(),
            None => Arc::new(SceneFlags::of(doc.nodes(), &flagged.hidden)),
        };
        SnapshotParts {
            made: brush::next_revision(),
            flagged,
            since_pictured: since_pictured(editor.project.as_ref(), scene.version, version),
            pictured: scene.pictured,
            pictured_in: scene.version,
            picture: scene.picture.clone(),
            doc,
            version,
            reader,
            flags,
            names: editor.shown_names(),
            map: scene.map.clone(),
            picked: Arc::default(),
            kinds: Arc::default(),
            groups: HeldGroups::default(),
            object_names: Arc::default(),
        }
    }
}

/// What the user hid in the scene of `bundle`.
fn flagged_rows(editor: &Editor, bundle: &str) -> SceneRows {
    (editor.remembered())
        .and_then(|game| game.scene_rows.get(bundle))
        .cloned()
        .unwrap_or_default()
}

impl AreaFrame<'_> {
    /// Where a key acts on the ground: under the pointer, or under the cross in the middle of
    /// the stage while the stage has the keys and the pointer is elsewhere.
    pub fn at(&self) -> Option<Pos<Meters>> {
        (self.pointer_ground).or_else(|| self.keys.then_some(self.canvas.camera.target))
    }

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

    /// Those of `mapped`, modules mapped on the ground the viewport draws with the room each takes, near
    /// enough the eye for that to be told, in the order they are given.
    fn told_in_sight(&self, mapped: impl Iterator<Item = (NodeId, Rect<Meters>)>) -> Vec<NodeId> {
        let view = self.canvas.view();
        let (told, lens, eye) = (self.canvas.origin(), view.lens(), view.eye());
        let seen = mapped
            .filter(|(_, bounds)| {
                let across = Meters(bounds.size.width.max(bounds.size.height));
                let reach = lens.shown_within(across).0;
                let middle = bounds.center();
                // Nothing is nearer the eye than it is along the ground, so the ground is read
                // only under what is near enough that way: little, and what the view shows.
                let flat = told.render_point(DVec3::new(middle.x, 0.0, middle.y));
                if f64::from(flat.xz().distance(eye.xz())) > reach {
                    return false;
                }
                let stands = DVec3::new(middle.x, self.canvas.height_at(middle).0, middle.y);
                f64::from(told.render_point(stands).distance(eye)) <= reach
            })
            .map(|(id, _)| id);
        seen.collect()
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

    /// The ground under where the button went down that began the drag starting now: a drag is
    /// known only once the pointer has moved some way from there, and it begins where it was
    /// pressed, not where it is known.
    pub(crate) fn press_ground(&self, ui: &Ui) -> Option<Pos<Meters>> {
        ui.input(|i| i.pointer.press_origin())
            .and_then(|at| self.canvas.to_ground(at))
            .or_else(|| self.drag_ground())
    }

    /// The ground under the pointer, also where a drag took it off the stage.
    pub(crate) fn drag_ground(&self) -> Option<Pos<Meters>> {
        self.pointer_ground.or_else(|| {
            // Another button let go ends what is dragged, though the one dragging is still down.
            let at = self.response.ctx.input(|i| i.pointer.interact_pos());
            at.and_then(|at| self.canvas.to_ground(at))
        })
    }

    /// The module the pointer hovers over: by its standing body, else by the ground under it.
    pub(crate) fn hit_pointer(&self) -> Option<String> {
        let screen = self.pointer?;
        self.snapshot.hit_at(
            &self.canvas,
            screen,
            self.pointer_ground,
            self.pick_near(screen),
        )
    }

    /// The module a press at `screen` picks, as [`AreaFrame::hit_pointer`] finds it.
    pub(crate) fn hit_screen(&self, screen: Pos2) -> Option<String> {
        self.snapshot.hit_at(
            &self.canvas,
            screen,
            self.canvas.to_ground(screen),
            self.pick_near(screen),
        )
    }

    pub(crate) fn all_at(&self, screen: Pos2) -> Vec<String> {
        let ray = self.canvas.origin().ray(self.canvas.ray(screen));
        self.snapshot.all_under(ray, self.canvas.to_ground(screen))
    }

    /// The pixel of the picture `screen` is over, none off the picture.
    pub(crate) fn pixel(&self, screen: Pos2) -> Option<UVec2> {
        let rect = self.canvas.screen;
        rect.contains(screen).then(|| {
            let at = (screen - rect.min) * self.pixels_per_point;
            UVec2::new(at.x as u32, at.y as u32)
        })
    }

    /// Whether the picture shows at `screen` a prop that what is written at `node` stands.
    fn shows_prop_of(&self, node: &str, screen: Pos2) -> bool {
        let shown = self.pick_near(screen).and_then(|pick| pick.node.as_deref());
        shown == Some(node)
    }

    /// What the world last found in the picture, when it looked near `screen`.
    fn pick_near(&self, screen: Pos2) -> Option<&StagePick<String>> {
        let pixel = self.pixel(screen)?;
        self.picked.as_ref().filter(|picked| {
            picked.at.as_ivec2().distance_squared(pixel.as_ivec2()) <= STAGE_SLACK * STAGE_SLACK
        })
    }
}

/// Whether a click on the map picks the module: never a life bound to no stretch of ground, nor a
/// place that covers ground every other module stands on with neither props nor fog of its own to
/// click.
fn is_selectable(module: &AreaModule) -> bool {
    match module {
        AreaModule::Life(life) => life.anchor().is_some(),
        AreaModule::Place(place) => !place.outlines.is_empty(),
        _ => true,
    }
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

/// How near an edge a pointer is at it, `scale` points of the screen to a metre.
fn edge_reach(scale: f32) -> Meters {
    Meters(f64::from(EDGE_PIXELS / scale.max(f32::EPSILON)))
}

pub(crate) fn open_area_at(editor: &mut Editor, area: &str, at: Pos<Meters>) {
    editor.open_page(EditorPage::Area {
        key: area.to_owned(),
    });
    let view = editor.views.area.ensure_view(area);
    view.camera.target = at;
    view.fitted = true;
}

pub fn run_action(editor: &mut Editor, frame: &AreaSnapshot, action: AreaAction) {
    match action {
        AreaAction::Copy => select::copy_selection(editor, frame),
        AreaAction::Duplicate => select::duplicate_selection(editor, frame),
        AreaAction::Delete => {
            tools::delete(
                editor,
                &view_key(&frame.bundle),
                frame,
                |editor, view_key, frame| {
                    taken_out::picked(editor, view_key, frame)
                        || handles::remove_piece(editor, frame)
                },
            );
        }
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
        AreaAction::ReturnWarp(node) => warps::return_warp(editor, frame, &node),
        AreaAction::MakeSeparate(node) => {
            automatic::make_separate(editor, frame, &node);
        }
        AreaAction::RemoveTopStorey(node) => {
            tools::change_amount(editor, frame, [node].into(), false);
        }
    }
}

/// How many pixels off the pointer what the world found in the picture may lie and still be taken
/// as what the pointer is over, while the pointer moves faster than the world looks.
const STAGE_SLACK: i32 = 4;

static GROUNDING: WorkKind = WorkKind::new("Working out the ground", WorkStep::Standing);
