pub mod area_fields;
pub mod area_parts;
pub mod area_places;
pub mod area_select;
pub mod area_size;
pub mod area_start;
mod area_told;
pub mod automatic;
pub mod brush;
mod building_ground;
pub mod camera;
pub mod catalogue;
pub mod contours;
mod copy_card;
mod copy_names;
pub mod draw;
pub mod enclose;
pub mod flags;
mod ground_shares;
pub mod handles;
pub mod height_import;
pub mod heights;
pub mod hour;
mod in_hand;
mod in_view;
pub mod inspect;
pub mod kinds;
pub mod lay;
pub mod life;
pub mod liquid;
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
mod scene_outline;
pub mod scene_tree;
pub mod select;
pub mod shapes;
pub mod show;
mod shown_hours;
mod since_loaded;
pub mod status;
pub mod strip;
mod taken_out;
pub mod tools;
pub mod viewport;
pub mod walkable;
pub mod warps;
pub(crate) mod words;

pub use page::{left, show};
pub use reuse::SaveForReuseDialog;

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use rayon::prelude::*;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;
use ui::egui;

use ui::theme;

use bevy::math::{DVec3, Vec3Swizzles};
use bevy::prelude::UVec2;
use bevy::tasks::futures::check_ready;
use engine::core::content::media::GltfInfos;
use engine::core::content::{Content, ContentFile, FolderReader, table_of};
use engine::core::ground::{GroundHeight, GroundReader};
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::render::camera::View;
use engine::core::render::world::gpu::arena::Housed;
use engine::core::render::{WorldPlace, WorldRay, facing_rotation};
use engine::core::units::{Degrees, MeterSize, Meters, Radians, Storey, StoreyPos};
use engine::core::work::{Work, WorkKind, WorkStep, WorkTask};
use engine::systems::actor::Pose;
use engine::systems::actor::appearance::look;
use engine::systems::actor::held;
use engine::systems::actor::stance;
use engine::systems::actor::{Action, ActorModel, Motion};
use engine::systems::area::group::GroupDef;
use engine::systems::area::prop::{PropDef, PropId, PropPlacement};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::sky::Sky;
use engine::systems::area::{
    self, AreaBuilding, AreaDef, AreaId, AreaModule, AreaModuleKind, InHand, LaidModule, Picture,
    Pictured, Thing, Weather,
};
use engine::systems::npc::{NpcDef, NpcId, absence};
use engine::systems::population::{Population, SpawnShare, Spawns};
use engine::systems::spawner::Stocked;
use ui::egui::{Color32, Pos2, Rect as ERect, Sense, Ui, Vec2};

use self::brush::{Brush, HeldStroke, PaintMask, Stroke};
use self::camera::{AreaCanvas, OrbitCamera, StandingBox, WorkedFloor};
use self::flags::SceneFlags;
use self::hour::{DayPreview, ShownSky, SkyFollowing};
use self::in_hand::AskedInHand;
use self::kinds::{Armed, Kind};
use self::life::PreviewPlace;
use self::overlays::{
    AreaLabels, Footing, overlay_bounds, overlay_contours, overlay_footprints, overlay_modules,
    overlay_soundscape_reach, overlay_walk,
};
use self::render_sync::StagePick;
use self::show::ShowTick;
use self::since_loaded::SinceLoaded;
use self::viewport::{
    AlwaysShows, Ghost, Request, StageClip, StandingActor, StrokeTerrain, Viewports,
};
use crate::app::Editor;
use crate::doc::{Derived, DocModule, NodeGrid, NodeId, SceneDoc};
use crate::keymap::EditorKey;
use crate::names::Naming;
use crate::project::{AreaCameraState, RowSelection};
use crate::shown;
use crate::tabs::EditorPage;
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
    ReturnDoor(String),
    /// Turns the scatter at this row into the things it strews.
    MakeSeparate(String),
    /// Takes the top storey off the building at this row, with what stands on it.
    RemoveTopStorey(String),
}

/// The building a stage is inside of, by where it is written in the scene, and the storey of
/// it worked on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inside {
    pub building: String,
    pub storey: Storey,
}

#[derive(Default)]
pub struct AreaViewState {
    /// The area or the saved group the view edits.
    pub bundle: String,
    /// The spell of the area's weather the stage is shown under: its first without one.
    pub shown_spell: Option<usize>,
    /// The part of the selected copy of a saved group picked on the stage.
    pub copy_part: Option<placement::CopyPart>,
    pub camera: OrbitCamera,
    /// The card held and the gesture in hand: the stage selects while none is.
    pub drawing: draw::Drawing,
    /// The building the stage is inside of, on one storey of it.
    pub inside: Option<Inside>,
    /// The room selected of the building the stage is inside of, with the storey it is on.
    pub room: Option<(Storey, usize)>,
    /// The door, window, stairs or partition wall selected there in place of a room.
    pub fitting: Option<(Storey, handles::Fitting)>,
    /// The point picked of the line selected alone, which the delete key takes away.
    pub picked_point: Option<usize>,
    pub catalogue: catalogue::Catalogue,
    /// The ticks of *Show* that are on.
    pub show: HashSet<ShowTick>,
    /// Where the ground of the area isn't walked, as the list beside *Show* says it.
    pub surveyed: show::Surveyed,
    /// What the readout says under the stage.
    pub readout: status::Readout,
    /// How the camera was turned and tilted before the map button looked straight down.
    pub looked_from: Option<(Radians, Radians)>,
    under_pointer: Option<TakesKeys>,
    pub drag: Option<AreaDrag>,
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
    /// A stroke whose files are being written, shown until they are.
    pub committing: Option<Stroke>,
    /// The ground of the last stroke written, shown until the load that reads it lands, so the
    /// ground never falls back to what the load before it read.
    pub written: Option<StrokeTerrain>,
    pub liquid: liquid::FloodGhost,
    /// Where the names of what is selected stood on the stage the last time it was drawn.
    pub(super) tags: Vec<overlays::NameTag>,
    pub menu: Option<menu::AreaMenuAnchor>,
    /// Whether the next click on the stage picks where leaving a private copy comes back to,
    /// for the door's card in hand.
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
    task: WorkTask<SceneDoc>,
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

    /// Whether an edit made here is still on its way into the files: a stroke whose ground is
    /// still being read, or a flood still spreading.
    pub fn laying(&self) -> bool {
        self.stroke.as_ref().is_some_and(Stroke::ended)
            || self.held_strokes.iter().any(HeldStroke::ended)
    }

    fn new(bundle: &str) -> AreaViewState {
        AreaViewState {
            bundle: bundle.to_owned(),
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

    /// Puts the card down and drops the gesture in hand: the stage selects again.
    pub(crate) fn select_mode(&mut self) {
        self.drawing.disarm();
        self.cancel_gesture();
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
        self.pick_inside(None, None);
    }

    /// Lets go of what was picked in place of anything placed, now that something placed is
    /// selected: wherever that was done, in the scene's list, by a search or by a step taken back.
    pub(super) fn yield_to_placed(&mut self) {
        self.pin = None;
        self.worked = None;
    }

    /// Selects a room or what is set in the storey worked on, or neither.
    pub fn pick_inside(&mut self, room: Option<usize>, fitting: Option<handles::Fitting>) {
        let storey = self.storey();
        self.room = room.map(|room| (storey, room));
        self.fitting = fitting.map(|fitting| (storey, fitting));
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

    pub(crate) fn cancel_gesture(&mut self) -> bool {
        // What the card in hand would fill is no gesture: it shows by itself wherever the pointer
        // rests.
        self.liquid.cancel();
        std::mem::take(&mut self.picks_back_to)
            | self.drag.take().is_some()
            | self.drawing.drop_gesture()
            | self.stroke.take().is_some()
            | !std::mem::take(&mut self.held_strokes).is_empty()
    }
}

/// What a spawner's preview stands and where, kept until the content, the spawner or which of
/// its shares hold change: placing them draws from the walk field, too slow for a frame, so they
/// are worked out off it.
struct PreviewPlaces {
    generation: u64,
    stocked: Stocked,
    /// Which of the spawner's shares held under the sky, when it follows the sky.
    holds: Option<Vec<bool>>,
    places: Arc<[PreviewPlace]>,
    /// Counts each time the places change.
    revision: u64,
    /// The places being worked out for what it is kept for now.
    working: Option<WorkTask<Vec<PreviewPlace>>>,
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
    /// A slot of the character select screen, by its place among the area's.
    Slot(usize),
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
    let view = editor.views.area.view(view_key);
    let floor = view.inside.as_ref().and_then(|inside| {
        let (_, building) = snapshot.stood(&inside.building)?;
        WorkedFloor::of(&inside.building, building, inside.storey)
    });
    let canvas = AreaCanvas::new(rect, camera, snapshot.picture.area.clone()).on_floor(floor);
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
    if response.clicked() || response.drag_started() {
        response.request_focus();
    }
    let typing = ui.ctx().text_edit_focused();
    let interrupted = typing || !editor.dialogs.is_empty() || egui::Popup::is_any_open(ui.ctx());
    let view = editor.views.area.view_mut(view_key);
    let keys =
        view.takes_keys(TakesKeys::Stage, response.hovered(), response.has_focus()) && !typing;
    // A card is put down wherever the pointer is, on the shelf it was just picked up from too.
    let elsewhere = !keys && !interrupted && view.under_pointer.is_none();
    if elsewhere && view.draws() && ui.input(|input| EditorKey::Cancel.pressed(input)) {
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
        in_hand: OnceCell::new(),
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
        overlay_footprints(&painter, &frame);
    }
    if flow {
        overlays::overlay_flow(&painter, &frame);
    }
    if heights {
        overlay_contours(editor, &painter, view_key, &frame);
    }
    let marks = sky_marks(editor, &frame);
    overlays::overlay_away(&painter, &frame, &marks);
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
    }
    let tags = frame.labels.draw(&painter);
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
    ground_beside(editor, ui, view_key, &frame);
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
    let view = editor.views.area.view(view_key);
    let Some(inside) = view.inside.as_ref() else {
        return;
    };
    let Some(AreaModule::Building(building)) = frame.module(&inside.building) else {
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
        if view.room == Some((inside.storey, index)) {
            let mut outline = corners;
            outline.extend(outline.first().copied());
            painter.add(egui::Shape::line(
                outline,
                egui::Stroke::new(2.5, handles::HANDLE_INK),
            ));
        }
    }
    if let Some((storey, fitting)) = view.fitting.filter(|(storey, _)| *storey == inside.storey) {
        let stroke = egui::Stroke::new(2.5, handles::HANDLE_INK);
        let points: Vec<egui::Pos2> = (fitting.points(building, storey.index()).into_iter())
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
            .and_then(|spell| frame.area().weather.spells.get(spell))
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
        inside: view.inside.as_ref().map(|inside| inside.building.clone()),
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
    let (mut cast, mut stood) = cast(editor, view_key, frame);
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
            Some(standing(frame, known(npc)?, at, facing, pose).actor)
        });
        cast = cast.iter().cloned().chain(ghosts).collect();
    }
    let residents: Vec<StandingActor> = (frame.since.laid())
        .filter_map(|module| match module {
            AreaModule::Life(life) => {
                let (npc, at) = shapes::standing(life)?;
                let stands = StoreyPos::new(at, life.storey);
                Some(standing(frame, npc, stands, life.facing, life.pose).actor)
            }
            _ => None,
        })
        .collect();
    if !residents.is_empty() {
        cast = cast.iter().cloned().chain(residents).collect();
    }
    let held = in_hand::of(editor, view_key, frame);
    let in_hand = AskedInHand::of(frame, held);
    let since = frame.since.stands(&frame.content, &frame.picture);
    let stocked: Vec<Stocked> = (held.stocked.iter().chain(&since.stocked))
        .cloned()
        .collect();
    let (living, growing) = stocked_in_hand(editor, view_key, frame, &stocked);
    if !living.is_empty() {
        cast = cast.iter().cloned().chain(living).collect();
    }
    if !growing.is_empty() {
        stood = stood.iter().cloned().chain(growing).collect();
    }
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
    let camera = view.camera;
    let lifted = view.inside.as_ref().and_then(|inside| {
        let (index, stood) = frame.stood(&inside.building)?;
        let indoors = stood.building.get(&frame.content).indoors;
        Some((Housed::on(index, inside.storey.0), indoors))
    });
    let weather = view.weather(frame.area());
    let hour = editor.views.area.day.lit(&frame.content);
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
        rained: weather.rain,
        content: frame.content.clone(),
        stroke,
        ghost,
        in_hand,
        since_loaded: AskedInHand::of(frame, since),
        cast,
        effect: None,
        stood,
        lifted: lifted.map(|(housed, _)| housed),
        indoors: lifted.and_then(|(_, indoors)| indoors),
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
fn ghost_moves(view: &AreaViewState) -> bool {
    view.draws()
}

/// Who would live on the ground in hand, or lives on ground the game has yet to load with, where
/// the preview of `stocked` stands them once it is loaded: the creatures, and what is harvested.
fn stocked_in_hand(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaFrame,
    stocked: &[Stocked],
) -> (Vec<StandingActor>, Vec<Ghost>) {
    let key = |nth: usize| format!("in hand {nth}");
    let work = editor.work.clone();
    let (mut living, mut growing) = (Vec::new(), Vec::new());
    if !stocked.is_empty() {
        let generation = (editor.project.as_ref()).map_or(0, |project| project.generation);
        let sky = shown_sky(editor, frame);
        let previews = &mut editor.views.area.view_mut(view_key).preview_places;
        for (nth, stocked) in stocked.iter().enumerate() {
            let kept = preview_of(
                &work,
                previews,
                frame,
                generation,
                &key(nth),
                stocked,
                None,
                &sky,
            );
            for place in kept.places.iter().take(draw::MOST_GHOSTS) {
                match stand_previewed(frame, place) {
                    CastMade::Rig(standing) => living.push(standing.actor),
                    CastMade::Model(ghost) => growing.push(ghost),
                    CastMade::Nothing => {}
                }
            }
        }
    }
    let previews = &mut editor.views.area.view_mut(view_key).preview_places;
    let mut left = stocked.len();
    while previews.remove(&key(left)).is_some() {
        left += 1;
    }
    (living, growing)
}

/// The rigs standing in the view: each resident at its spot in its pose, and the previewed places
/// of each spawner, every one in its model's idle, those in sight. A rig is made once the eye
/// comes near enough for its body to show, so the cast costs what the view takes in however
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
    let made_for = (frame.made, generation, by_sky.clone());
    if view
        .cast
        .as_ref()
        .is_none_or(|cast| cast.made_for != made_for)
    {
        let spots = cast_spots(frame, &by_sky);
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
    let previews = &mut view.preview_places;
    let cast = view.cast.as_mut().expect("the cast was just made");
    let mut near = Vec::new();
    for (index, spot) in cast.spots.iter().enumerate() {
        let reach = seen.lens().shown_within(spot.extent).0;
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
        let holds = by_sky.spawns.get(pointer);
        let kept = preview_of(
            &work, previews, frame, generation, pointer, stocked, holds, &sky,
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
                CastMade::Rig(standing) => everyone.push((**standing).clone()),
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
    made_for: (u64, u64, Arc<BySky>),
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
    Rig(Box<Standing>),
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
fn cast_spots(frame: &AreaFrame, by_sky: &BySky) -> Vec<CastSpot> {
    let content = &frame.content;
    let figure = |npc: NpcId| {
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
            (LaidModule::Object(_), Some((_, true, _))) => None,
            (LaidModule::Object(object), _) => object
                .look
                .and_then(|look| frame.reader.path_of(look))
                .and_then(|look| content.by_path::<PropDef>(look))
                .and_then(model)
                .map(|extent| {
                    let extent = Meters(extent.0 * f64::from(object.scale));
                    (object.shape.center(), extent)
                }),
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
        if frame.flags.hidden(pointer) {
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
    let resolve = |npc: NpcId| {
        frame
            .reader
            .path_of(npc)
            .and_then(|npc| content.by_path::<NpcDef>(npc))
    };
    let stand = |npc, at, facing, pose| standing(frame, npc, at, facing, pose);
    let stand_prop = |placed: PropPlacement| Ghost {
        prop: placed.prop,
        place: (area.snap_surfaces).stand((&area.heights, &area.liquid), &placed),
    };
    let rig = |standing: Option<Standing>| {
        standing.map_or(CastMade::Nothing, |standing| {
            CastMade::Rig(Box::new(standing))
        })
    };
    let model = |ghost: Option<Ghost>| ghost.map_or(CastMade::Nothing, CastMade::Model);
    match &spot.who {
        CastWho::Placed(index) => {
            let followed = by_sky.placed.iter().find(|(at, ..)| at == index);
            match (&frame.picture.placed[*index].module, followed) {
                (LaidModule::Resident(resident), Some((_, true, sign))) => {
                    model(sign.map(|sign| {
                        stand_prop(PropPlacement {
                            prop: sign,
                            at: resident.at,
                            yaw: absence::sign_yaw(resident.facing),
                            scale: 1.0,
                            rise: Meters::default(),
                        })
                    }))
                }
                (LaidModule::Resident(resident), _) => rig(resolve(resident.npc)
                    .map(|npc| stand(npc, resident.stands(), resident.facing, resident.pose))),
                (LaidModule::Object(_), Some((_, true, _))) => CastMade::Nothing,
                (LaidModule::Object(object), _) => model(
                    object
                        .look
                        .and_then(|look| frame.reader.path_of(look))
                        .and_then(|look| content.by_path::<PropDef>(look))
                        .map(|look| {
                            stand_prop(PropPlacement {
                                prop: look,
                                at: object.shape.center(),
                                yaw: object.yaw,
                                scale: object.scale,
                                rise: object.rise,
                            })
                        }),
                ),
                _ => CastMade::Nothing,
            }
        }
        CastWho::Stocked(pointer, _) => {
            let stands = previews
                .get(pointer)
                .and_then(|kept| kept.places.get(place));
            stands.map_or(CastMade::Nothing, |place| stand_previewed(frame, place))
        }
    }
}

/// What stands at `place` of a preview.
fn stand_previewed(frame: &AreaFrame, place: &PreviewPlace) -> CastMade {
    let (content, at) = (&frame.content, place.at);
    match place.what {
        Spawns::Npc { npc } => {
            let known = (frame.reader.path_of(npc)).and_then(|npc| content.by_path::<NpcDef>(npc));
            let facing = Degrees(((at.x * 37.0 + at.y * 91.0) % 360.0).abs() as f32);
            known.map_or(CastMade::Nothing, |npc| {
                let stands = StoreyPos::new(at, Storey::GROUND);
                CastMade::Rig(Box::new(standing(frame, npc, stands, facing, Pose::Idle)))
            })
        }
        Spawns::Resource { resource } => CastMade::Model(Ghost {
            prop: resource,
            place: WorldPlace::at(at, frame.area().heights.height_at(at)),
        }),
    }
}

/// The creature `npc` as it stands at `at` with nothing to do.
fn standing(
    frame: &AreaFrame,
    npc: NpcId,
    stands: StoreyPos,
    facing: Degrees,
    pose: Pose,
) -> Standing {
    let at = stands.pos;
    let (content, area) = (&frame.content, frame.area());
    let def = npc.get(content);
    let model = ActorModel::get(content, def.appearance(content).body);
    let ground = area.height_at(at, stands.storey);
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
            shows: AlwaysShows::of(model),
        },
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
    holds: Option<&Vec<bool>>,
    sky: &ShownSky,
) -> &'a PreviewPlaces {
    let fresh = previews.get(pointer).is_some_and(|kept| {
        (kept.generation, &kept.stocked, kept.holds.as_ref()) == (generation, stocked, holds)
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
            life::preview_places(&area, &drawn, |share| holding.contains(share))
        });
        let stood = previews.remove(pointer);
        previews.insert(
            pointer.to_owned(),
            PreviewPlaces {
                generation,
                stocked: stocked.clone(),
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

/// Whether a body `extent` across with its middle at `middle` shows in `view`, from as far off as
/// anything else of the scene that size is drawn.
fn in_sight(view: &View, middle: bevy::math::Vec3, extent: Meters) -> bool {
    let away = Meters(f64::from(middle.distance(view.eye())));
    let reach = extent.0 as f32 * view.pixels_per_meter(away) / 2.0;
    let viewport = view.viewport();
    away.0 <= view.lens().shown_within(extent).0
        && view.project(middle).is_some_and(|window| {
            (-reach..=viewport.x + reach).contains(&window.x)
                && (-reach..=viewport.y + reach).contains(&window.y)
        })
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
    /// The rows of the scene its user hid.
    flagged: SceneRows,
    /// The names players read, by the path of the file that carries each.
    pub names: Arc<HashMap<String, String>>,
    pub copy_bounds: Arc<HashMap<String, Rect<Meters>>>,
    /// What the scene holds that the game has yet to load with, and the picture to show.
    since: Arc<SinceLoaded>,
    mapped: Arc<Mapped>,
    /// What each card asked about lays, by `reader`: finding it reads the card's file.
    kinds: Arc<Mutex<HashMap<Armed, Option<Kind>>>>,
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

impl Mapped {
    fn of(work: Work, content: Content, doc: &Arc<SceneDoc>) -> Mapped {
        Mapped {
            work,
            content,
            footings: Derived::of(doc),
            placed: OnceLock::new(),
            placing: AtomicBool::new(false),
            sky_followers: OnceLock::new(),
        }
    }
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
    /// Whether the pointer picks it at its edge alone: a place, which other things stand in.
    edged: bool,
    /// How high it stands over the ground under its bounds, for a pick to catch it above the
    /// ground: nothing for what lies flat.
    stands: f64,
    shown: bool,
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
    /// Whether the stage has the keys: the pointer is over it or it was clicked last, and no
    /// text is being typed.
    pub keys: bool,
    /// What the card in hand would stand, once asked for.
    in_hand: OnceCell<InHand>,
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
        let laying = &mut editor.views.area.view_mut(view_key).height_import;
        if let Some(parts) = laying.as_mut().and_then(|laying| laying.stands(&snapshot)) {
            snapshot.parts = parts;
        }
        Some(snapshot)
    }

    /// The snapshot of an open view on the ground its area loaded with.
    fn as_loaded(editor: &mut Editor, view_key: &str) -> Option<Self> {
        let project = editor.project.as_ref()?;
        let content = project.content.clone()?;
        let generation = project.generation;
        let revision = project.files.revision();
        let view = editor.views.area.views.get(view_key)?;
        let bundle = view.bundle.clone();
        if pictured(&content, &bundle).is_none() {
            // The content doesn't hold it yet, as one just made or renamed: nothing of it is worked
            // out until the load that does.
            editor.views.area.view_mut(view_key).cache = None;
            return None;
        }
        if view.cache.is_none() && !nodes::read_yet(project, &bundle) {
            return None;
        }
        let alike = view.cache.as_ref();
        let current = alike.filter(|cache| cache.generation == generation);
        let mut behind = false;
        let as_flagged = |parts: &SnapshotParts| parts.flagged == flagged_rows(editor, &bundle);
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
                let names = editor.shown_names();
                let made =
                    SnapshotParts::read(editor, &content, &bundle, names, doc, drawn.as_ref());
                let view = editor.views.area.view_mut(view_key);
                let Some(parts) = made else {
                    view.cache = None;
                    return None;
                };
                let drawn = view.cache.replace(SnapshotCache {
                    generation,
                    revision,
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
        Self::read_now(editor, bundle)
    }

    /// The snapshot of `bundle` as its files stand now, read here and now: for what decides by the
    /// scene before it writes, which a view may show a change late.
    pub fn read_now(editor: &mut Editor, bundle: &str) -> Option<Self> {
        let content = editor.project.as_ref()?.content.clone()?;
        let doc = Arc::new(SceneDoc::of(nodes::bundle_of(editor, bundle)?));
        let names = editor.shown_names();
        let parts = SnapshotParts::read(editor, &content, bundle, names, doc, None)?;
        Some(Self::from_parts(content, bundle.to_owned(), parts, false))
    }

    /// What a view of this shows once its scene stands in `picture` instead.
    fn standing_on(&self, picture: Arc<Picture>) -> SnapshotParts {
        SnapshotParts {
            made: brush::next_revision(),
            copy_bounds: Arc::new(placement::copy_bounds(&picture.placed)),
            picture,
            mapped: Arc::new(Mapped::of(
                self.mapped.work.clone(),
                self.content.clone(),
                &self.doc,
            )),
            ..self.parts.clone()
        }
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

    /// Whether the saved group at `path` can be laid: the game loaded it, or has yet to load with
    /// its file, which reads.
    fn has_group(&self, path: &str) -> bool {
        self.content.by_path::<GroupDef>(path).is_some() || self.since.holds_group(path)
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

    /// The building at `pointer` as it stands, with its place among the area's.
    pub(crate) fn stood(&self, pointer: &str) -> Option<(u32, &AreaBuilding)> {
        (0u32..)
            .map_while(|index| Some((index, self.picture.area.building(index)?)))
            .find(|(_, stood)| {
                let placed = self.picture.placed.get(stood.module as usize);
                placed.is_some_and(|placed| placed.origin == pointer)
            })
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

    /// Whether the map lets the pointer at the module: not hidden.
    pub(crate) fn pickable(&self, pointer: &str) -> bool {
        !self.flags.hidden(pointer)
    }

    /// The module under `ground`, the smallest when several cover it.
    pub fn hit(&self, ground: Pos<Meters>) -> Option<String> {
        self.smallest_at(self.placed_now(), ground, EDGE_REACH)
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
        let shown = stage
            .and_then(|stage| stage.origin.as_deref())
            .filter(|origin| self.doc.module_at(origin).is_some() && self.pickable(origin));
        if let Some(origin) = shown {
            return Some(origin.to_owned());
        }
        let placed = placed()?;
        let standing = self.entered(placed, canvas.origin().ray(canvas.ray(screen)));
        standing.or_else(|| self.smallest_at(placed, ground?, edge_reach(canvas.scale())))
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
                if !target.selectable || !target.shown || target.stands <= 0.0 {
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

    /// The smallest module the map shows under `ground`: a place only from within `reach` of its
    /// edge, so what stands in it and the ground it covers stay in the pointer's reach.
    fn smallest_at(&self, placed: &Placed, ground: Pos<Meters>, reach: Meters) -> Option<String> {
        placed
            .grid
            .at(ground)
            .filter(|(_, _, target)| target.selectable && target.shown)
            .filter(|(id, _, target)| !target.edged || self.at_edge(*id, ground, reach))
            .min_by(|a, b| a.1.area().total_cmp(&b.1.area()))
            .and_then(|(id, _, _)| self.doc.pointer(*id))
            .map(str::to_owned)
    }

    /// Whether `ground` lies within `reach` of a side of the place at `id`.
    fn at_edge(&self, id: NodeId, ground: Pos<Meters>, reach: Meters) -> bool {
        self.doc
            .doc_module(id)
            .is_some_and(|module| match module.module {
                AreaModule::Place(place) => (place.outlines.iter())
                    .any(|outline| lay::from_edge(outline, ground) <= reach.0),
                _ => true,
            })
    }

    /// The piece of the place at `pointer` whose edge a pointer on `ground` is at, where it has
    /// several: the smaller of two that share the edge.
    fn piece_at(&self, pointer: &str, ground: Pos<Meters>, scale: f32) -> Option<usize> {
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
        .map(|(piece, _)| piece)
        .filter(|_| place.outlines.len() > 1)
    }

    /// The modules the selection `parts` takes on the map: those selected, and every visible
    /// module inside a selected folder, in tree order.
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
        let label = self.node_label(first);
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
                        edged: matches!(module.module, AreaModule::Place(_)),
                        stands: standing_height(&self.mapped.content, &self.reader, module.module),
                        shown: !self.flags.hidden(module.pointer),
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

/// How near a place's edge the pointer picks it: on the screen, and on the ground where no screen
/// says how near that is.
const EDGE_PIXELS: f32 = 8.0;
const EDGE_REACH: Meters = Meters(0.5);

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

/// The area or the saved group at `bundle`, where `content` holds it.
fn pictured(content: &Content, bundle: &str) -> Option<Pictured> {
    match table_of(bundle)? {
        AreaDef::TABLE => content.by_path::<AreaDef>(bundle).map(Pictured::Area),
        GroupDef::TABLE => content.by_path::<GroupDef>(bundle).map(Pictured::Group),
        _ => None,
    }
}

impl SnapshotParts {
    /// The snapshot of `bundle` as its files read now, its scene's document `doc`. Of `drawn` it
    /// keeps what the scene's rows show, and, made from the same content, the picture when the
    /// same rows are hidden and what the map worked out when it keeps both.
    fn read(
        editor: &Editor,
        content: &Content,
        bundle: &str,
        names: Arc<HashMap<String, String>>,
        doc: Arc<SceneDoc>,
        drawn: Option<&Drawn>,
    ) -> Option<SnapshotParts> {
        let same_content = drawn.is_some_and(|drawn| drawn.same_content);
        let drawn = drawn.map(|drawn| &drawn.parts);
        let pictured = pictured(content, bundle)?;
        let reader = editor.reader()?;
        let flagged = flagged_rows(editor, bundle);
        let flags = match drawn.filter(|drawn| drawn.doc.reads_as(&doc) && drawn.flagged == flagged)
        {
            Some(drawn) => drawn.flags.clone(),
            None => Arc::new(SceneFlags::of(doc.nodes(), &flagged.hidden)),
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
        let project = editor.project.as_ref()?;
        let since = SinceLoaded::of(project, content, pictured, (&reader, doc.nodes()));
        let mut copy_bounds = copy_bounds;
        if !since.copies().is_empty() {
            Arc::make_mut(&mut copy_bounds).extend(since.copies().iter().cloned());
        }
        let mapped = match drawn_alike
            .filter(|drawn| Arc::ptr_eq(&drawn.doc, &doc) && Arc::ptr_eq(&drawn.picture, &picture))
        {
            Some(drawn) => drawn.mapped.clone(),
            None => Arc::new(Mapped::of(editor.work.clone(), content.clone(), &doc)),
        };
        Some(SnapshotParts {
            made: brush::next_revision(),
            flagged,
            pictured,
            picture,
            doc,
            reader,
            flags,
            names,
            copy_bounds,
            since: Arc::new(since),
            mapped,
            kinds: Arc::default(),
        })
    }
}

/// A snapshot drawn before, and whether it was made from the content loaded now.
struct Drawn {
    parts: SnapshotParts,
    same_content: bool,
}

/// What the user hid in the scene of `bundle`.
fn flagged_rows(editor: &Editor, bundle: &str) -> SceneRows {
    (editor.remembered())
        .and_then(|game| game.scene_rows.get(bundle))
        .cloned()
        .unwrap_or_default()
}

/// How high the model of `prop` stands, in metres: none of a prop without one.
fn model_height(content: &Content, prop: PropId) -> Option<f64> {
    let infos = content.built::<GltfInfos>();
    let bounds = infos
        .0
        .get(&prop.get(content).model.as_ref()?.path())?
        .bounds;
    Some(f64::from(bounds.max.y - bounds.min.y))
}

/// How tall a module stands over the ground, for picking it by its body: one who stands somewhere by
/// the hitbox of its npc, a thing that is used by its prop; nothing for the flat ones, nor for props, which the
/// picture itself picks.
fn standing_height(content: &Content, reader: &FolderReader, module: &AreaModule) -> f64 {
    let height_of = |prop: &str| model_height(content, content.by_path::<PropDef>(prop)?);
    match module {
        AreaModule::Thing(Thing {
            used: Some(_),
            prop,
            ..
        }) => prop
            .and_then(|prop| reader.path_of(prop))
            .and_then(height_of)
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
    Some(format!(
        "{} changed on disk: {what}",
        editor.name_of(&bundle)
    ))
}

pub fn run_action(editor: &mut Editor, frame: &AreaSnapshot, action: AreaAction) {
    match action {
        AreaAction::Copy => select::copy_selection(editor, frame),
        AreaAction::Duplicate => select::duplicate_selection(editor, frame),
        AreaAction::Delete => {
            if !taken_out::picked(editor, &view_key(&frame.bundle), frame)
                && !handles::remove_piece(editor, frame)
            {
                select::delete_selection(editor, frame);
            }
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
        AreaAction::ReturnDoor(node) => warps::return_door(editor, frame, &node),
        AreaAction::MakeSeparate(node) => {
            automatic::make_separate(editor, frame, &node);
        }
        AreaAction::RemoveTopStorey(node) => {
            tools::change_amount(editor, frame, &[node], false);
        }
    }
}

/// How many pixels off the pointer what the world found in the picture may lie and still be taken
/// as what the pointer is over, while the pointer moves faster than the world looks.
const STAGE_SLACK: i32 = 4;

static READING_SCENE: WorkKind = WorkKind::new("Reading the scene", WorkStep::Loading);
static GROUNDING: WorkKind = WorkKind::new("Working out the ground", WorkStep::Standing);
static PREVIEWING: WorkKind = WorkKind::new("Placing spawns", WorkStep::Refining);
static MAPPING: WorkKind = WorkKind::new("Mapping the scene", WorkStep::Refining);
