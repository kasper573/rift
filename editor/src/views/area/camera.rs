//! The editor's view of an area: a camera orbiting a point of the ground, and the projection that
//! puts ground points on the viewport and the pointer back on the ground, as the game's own camera
//! projects.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bevy::math::{DVec2, DVec3};
use bevy::prelude::{Ray3d, Transform, Vec2, Vec3};
use engine::core::geometry::inside_outline;
use engine::core::ground::{
    FINEST_STEP, GroundHeight, GroundReader, GroundSize, HeightReads, TileKey,
};
use engine::core::math::{Offset, Pos, Rect};
use engine::core::render::camera::{Orbit, Shot, View, ground_hit_through};
use engine::core::render::{RenderOrigin, WorldRay};
use engine::core::units::{Degrees, MeterPos, MeterSize, Meters, Radians, Storey};
use engine::systems::area::{Area, AreaBuilding};
use serde::{Deserialize, Serialize};
use ui::egui::{self, PointerButton, Pos2, Rect as ERect, Response, Ui};

use super::shapes::ring;
use crate::keymap::EditorKey;

/// The most tiles of the ground one view takes in at once, however much of the ground it sees.
pub const MOST_SEEN_TILES: usize = 256;

/// How much of the area the editor's camera takes in, top to bottom.
pub const LENS: Degrees = Degrees(32.0);
/// How far down the camera looks as it frames an area.
pub const PITCH: Degrees = Degrees(55.0);
/// How close the camera may come to its target, and how far a stage's may draw back.
const NEAREST: Meters = Meters(3.0);
/// How many times the stretch a shape's side comes before the camera in is halved to find where.
const CUT_HALVINGS: usize = 24;
pub const STAGE_FARTHEST: Meters = Meters(400.0);
/// How far down the camera looks when it looks straight down.
const TOP_DOWN: Degrees = Degrees(89.0);
const FARTHEST_UP: Degrees = Degrees(-89.0);
/// The lowest an orbit goes, unless it stood lower already: from under that the ground hides what
/// it goes round.
const LOWEST_ORBIT: Degrees = Degrees(5.0);
/// Degrees of turn and tilt a pixel of drag gives.
const ORBIT_PER_PIXEL: f32 = 0.4;
pub const LOOK_PER_PIXEL: f32 = 0.15;
const ZOOM_PIXELS: f32 = 240.0;
/// How much of the frame an area fills when the camera frames it.
const FRAME_MARGIN: f64 = 1.15;
/// How far apart the points of a ground line are, so it bends with the terrain: no closer on
/// the ground than the terrain bends, and no closer on the screen than the bend still shows.
const LINE_STEP: f64 = 0.5;
const LINE_STEP_PIXELS: f32 = 12.0;
/// How long a ground line must show before it bends: a shorter one runs straight between its ends,
/// as the terrain under it bends it by less than shows.
const BEND_PIXELS: f32 = 32.0;
/// How long a stretch of a ground line bends at once: a longer one is halved, so a line mostly out
/// of view bends only where it shows.
const SEEN_STRETCH: f64 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrbitCamera {
    pub target: Pos<Meters>,
    pub yaw: Radians,
    pub pitch: Radians,
    pub distance: Meters,
    #[serde(default)]
    pub lift: Meters,
    /// The origin its views last told positions from, kept while the target stays within its
    /// reach, so a target roaming to and fro where two origins meet moves it once.
    #[serde(skip)]
    pub origin: RenderOrigin,
    #[serde(skip)]
    pub through: Option<Degrees>,
}

impl Default for OrbitCamera {
    fn default() -> OrbitCamera {
        OrbitCamera {
            target: Pos::new(0.0, 0.0),
            yaw: Radians(0.0),
            pitch: PITCH.radians(),
            distance: Meters(30.0),
            lift: Meters(0.0),
            origin: RenderOrigin::CORNER,
            through: None,
        }
    }
}

impl OrbitCamera {
    /// A camera at the editor's pitch with `bounds` in frame.
    pub fn framing(bounds: Rect<Meters>) -> OrbitCamera {
        let mut camera = OrbitCamera::default();
        camera.frame(bounds);
        camera
    }

    /// Looks at the middle of `bounds` from far enough to see all of it.
    pub fn frame(&mut self, bounds: Rect<Meters>) {
        let center = bounds.center();
        self.look_at(Pos::new(center.x, center.y));
        self.lift = Meters(0.0);
        self.distance = OrbitCamera::framing_distance(bounds);
    }

    /// Looks at `at` from where it stands off it.
    pub fn look_at(&mut self, at: Pos<Meters>) {
        self.through = None;
        self.target = at;
        self.origin = self.origin();
    }

    /// How far off the camera sees all of `bounds`.
    pub fn framing_distance(bounds: Rect<Meters>) -> Meters {
        let span = bounds.size.width.max(bounds.size.height).max(1.0);
        let half_fov = f64::from(LENS.radians().0) / 2.0;
        Meters((span * FRAME_MARGIN / 2.0 / half_fov.tan()).max(NEAREST.0))
    }

    /// Looks straight down from north.
    pub fn top_down(&mut self) {
        self.yaw = Radians(0.0);
        self.pitch = TOP_DOWN.radians();
    }

    pub fn orbit(&mut self, delta: Vec2) {
        let lowest = LOWEST_ORBIT.radians().0.min(self.pitch.0);
        self.turn(delta * ORBIT_PER_PIXEL, Radians(lowest));
    }

    pub fn look_around(&mut self, heights: HeightReads<'_>, delta: Vec2) {
        let eye = self.stand_clear(heights);
        self.turn(delta * LOOK_PER_PIXEL, FARTHEST_UP.radians());
        self.look_ahead_from(heights, eye);
    }

    /// Goes `by` across, up and ahead. How high of the world it then stands.
    fn fly(&mut self, heights: HeightReads<'_>, by: DVec3) -> f64 {
        self.through = None;
        let eye = self.stand_clear(heights);
        let ahead = -self.back();
        let (sin, cos) = f64::from(self.yaw.0).sin_cos();
        let right = DVec3::new(cos, 0.0, -sin);
        self.look_ahead_from(heights, eye + right * by.x + DVec3::Y * by.y + ahead * by.z);
        self.stand_clear(heights).y
    }

    fn settle_on_ground(&mut self, area: &Area) {
        let heights = area.heights.at_hand();
        let eye = self.stand_clear(heights);
        let ray = WorldRay {
            origin: eye,
            direction: -self.back(),
        };
        let bounds = area.size.bounds();
        let lens = View::new(self.transform(heights), Vec2::ONE, self.lens()).lens();
        if let Some(ground) = ground_hit_through(heights, bounds, ray, lens) {
            let at = DVec3::new(ground.x, heights.height_at(ground).0, ground.y);
            self.distance = Meters(eye.distance(at).max(NEAREST.0));
            self.look_ahead_from(heights, eye);
        }
    }

    fn turn(&mut self, degrees: Vec2, lowest: Radians) {
        self.through = None;
        self.yaw = Radians(self.yaw.0 - degrees.x.to_radians());
        self.pitch =
            Radians((self.pitch.0 + degrees.y.to_radians()).clamp(lowest.0, TOP_DOWN.radians().0));
    }

    fn back(&self) -> DVec3 {
        let (sin, cos) = f64::from(self.pitch.0).sin_cos();
        let (yaw_sin, yaw_cos) = f64::from(self.yaw.0).sin_cos();
        DVec3::new(cos * yaw_sin, sin, cos * yaw_cos)
    }

    fn stand_clear(&mut self, heights: HeightReads<'_>) -> DVec3 {
        let target = heights.height_at(self.target) + self.lift;
        let eye =
            DVec3::new(self.target.x, target.0, self.target.y) + self.back() * self.distance.0;
        let origin = self.origin();
        let told = origin.world_point(Pos::new(eye.x, eye.z), Meters(eye.y));
        let clear = Shot {
            eye: told,
            target: told,
        }
        .over(heights, &origin);
        let raised = f64::from(clear.eye.y - told.y);
        self.lift.0 += raised;
        eye + DVec3::Y * raised
    }

    fn look_ahead_from(&mut self, heights: HeightReads<'_>, eye: DVec3) {
        let ahead = eye - self.back() * self.distance.0;
        self.look_at(Pos::new(ahead.x, ahead.z));
        self.lift = Meters(ahead.y - heights.height_at(self.target).0);
    }

    /// Goes `delta` metres across and away from the way it faces, looking the same way, at the
    /// `height` of the world or as little over that as keeps it clear of the ground: whatever the
    /// ground does under the far point it looks at, it goes level.
    fn slide(&mut self, heights: HeightReads<'_>, delta: DVec2, height: f64) {
        self.through = None;
        let (sin, cos) = f64::from(self.yaw.0).sin_cos();
        let right = DVec3::new(cos, 0.0, -sin);
        let forward = DVec3::new(-sin, 0.0, -cos);
        let eye = self.stand_clear(heights) + right * delta.x + forward * delta.y;
        self.look_ahead_from(heights, eye.with_y(height));
        self.stand_clear(heights);
    }

    /// Draws back by `factor` (closer under one), no farther than `farthest`.
    pub fn zoom(&mut self, factor: f32, farthest: Meters) {
        self.through = None;
        self.distance = Meters(
            (self.distance.0 * f64::from(factor))
                .min(farthest.0.max(self.distance.0))
                .max(NEAREST.0.min(self.distance.0)),
        );
    }

    /// The field of view it sees, top to bottom.
    pub fn lens(&self) -> Degrees {
        self.through.unwrap_or(LENS)
    }

    /// The camera that stands `eye_height` over the ground at `eye` and looks at the point
    /// `target_height` over the ground at `target`, seeing `fov`.
    pub fn looking_through(
        heights: HeightReads<'_>,
        (eye, eye_height): (Pos<Meters>, Meters),
        (target, target_height): (Pos<Meters>, Meters),
        fov: Degrees,
    ) -> OrbitCamera {
        let east = eye.x - target.x;
        let south = eye.y - target.y;
        let up =
            (heights.height_at(eye) + eye_height).0 - (heights.height_at(target) + target_height).0;
        let away = east.hypot(south).hypot(up);
        let mut camera = OrbitCamera {
            yaw: Radians(east.atan2(south) as f32),
            pitch: Radians((up / away.max(f64::EPSILON)).asin() as f32),
            distance: Meters(away),
            lift: target_height,
            ..OrbitCamera::default()
        };
        camera.look_at(target);
        camera.through = Some(fov);
        camera
    }

    /// Where its eye stands on the ground of `heights`, and how high over it.
    pub fn eye(&self, heights: HeightReads<'_>) -> (Pos<Meters>, Meters) {
        let eye = self.transform(heights).translation;
        let at = self.origin().ground_pos(eye);
        (at, Meters(f64::from(eye.y) - heights.height_at(at).0))
    }

    /// Metres of ground a pixel of the viewport spans at the target, over `height` pixels.
    fn metres_per_pixel(&self, height: f32) -> f64 {
        2.0 * self.distance.0 * (f64::from(self.lens().radians().0) / 2.0).tan()
            / f64::from(height.max(1.0))
    }

    /// The origin the views of this camera tell positions from: the one it kept, while the
    /// target lies within its reach.
    pub fn origin(&self) -> RenderOrigin {
        let mut origin = self.origin;
        origin.follow(self.target);
        origin
    }

    /// Where the camera stands and looks over the ground of `heights`, at its target on it, told
    /// from its [`OrbitCamera::origin`]: turned and tilted as asked, whatever ground lies between
    /// it and what it looks at, and lifted over the ground at its own spot where it would stand
    /// under it.
    pub fn transform(&self, heights: HeightReads<'_>) -> Transform {
        let origin = self.origin();
        let orbit = Orbit {
            target: origin.world_point(self.target, heights.height_at(self.target) + self.lift),
            yaw: self.yaw,
            pitch: self.pitch,
            distance: self.distance,
        };
        Shot {
            eye: orbit.eye(),
            target: orbit.target,
        }
        .over(heights, &origin)
        .transform()
    }

    pub fn view(&self, heights: HeightReads<'_>, viewport: Vec2) -> View {
        view_from(self.transform(heights), viewport, self.lens())
    }
}

/// What the area camera standing at `transform` sees over a `viewport` of pixels.
pub fn view_from(transform: Transform, viewport: Vec2, lens: Degrees) -> View {
    View::new(transform, viewport, lens)
}

#[derive(Clone, Copy)]
pub(crate) struct CameraRoom<'a> {
    pub area: &'a Area,
    pub height: f32,
    pub farthest: Meters,
    pub freedom: CameraFreedom,
    /// Whether the keys are the stage's.
    pub keys: bool,
}

impl CameraRoom<'_> {
    /// How far off what `camera` moves by is, which its speed goes by. Over open ground that is how
    /// high it stands: how far off the ground it looks at lies turns with every glance.
    fn pace(&self, camera: &OrbitCamera) -> Meters {
        match self.freedom {
            CameraFreedom::OverGround => {
                let (_, over) = camera.eye(self.area.heights.at_hand());
                Meters(over.0.max(LOWEST_PACE.0))
            }
            CameraFreedom::RoundAThing | CameraFreedom::FromAbove => camera.distance,
        }
    }
}

/// How high over the ground a camera moves as fast as one any lower.
const LOWEST_PACE: Meters = Meters(5.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CameraFreedom {
    OverGround,
    RoundAThing,
    FromAbove,
}

#[derive(Default)]
pub struct CameraHand {
    held: Option<HeldCamera>,
    travel: Option<Travel>,
    pub speed: FlySpeed,
}

/// The way a camera is on, from the frame it sets out until it stops: as fast and as high all along
/// it, whatever ground it passes over. Anything else that moves the camera ends it.
struct Travel {
    stage: egui::Id,
    pace: Meters,
    height: f64,
    left: OrbitCamera,
}

/// What the pointer did to the camera this frame: whether it is the camera's rather than what lies
/// on the stage's, and whether it carried the camera along.
#[derive(Default)]
struct PointerMove {
    takes: bool,
    goes: bool,
}

struct HeldCamera {
    stage: egui::Id,
    button: PointerButton,
    does: CameraMove,
    moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CameraMove {
    LooksAround,
    Orbits,
    Pans,
    Zooms,
}

/// How many times as far as what the camera moves by is off a second of moving goes, so it is as fast
/// to the eye close to the ground as far over it.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct FlySpeed(f64);

impl Default for FlySpeed {
    fn default() -> FlySpeed {
        FlySpeed(0.6)
    }
}

impl FlySpeed {
    const SLOWEST: f64 = 0.02;
    const FASTEST: f64 = 20.0;
    const FASTER: f64 = 4.0;

    fn scroll(&mut self, by: f32) {
        let faster = f64::from(by / ZOOM_PIXELS).exp2();
        self.0 = (self.0 * faster).clamp(FlySpeed::SLOWEST, FlySpeed::FASTEST);
    }

    fn step(self, ui: &Ui, pace: Meters) -> f64 {
        let (dt, faster) = ui.input(|i| (i.stable_dt.min(0.1), EditorKey::MoveFaster.held(i)));
        let faster = if faster { FlySpeed::FASTER } else { 1.0 };
        self.0 * faster * pace.0 * f64::from(dt)
    }
}

impl CameraHand {
    pub(crate) fn flying_at(speed: FlySpeed) -> CameraHand {
        CameraHand {
            speed,
            ..CameraHand::default()
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.held.is_some()
    }

    pub(crate) fn navigate(
        &mut self,
        ui: &Ui,
        response: &Response,
        camera: &mut OrbitCamera,
        room: CameraRoom<'_>,
    ) -> bool {
        self.take_hold(ui, response, room.freedom);
        let went = self.go_by_keys(ui, response, camera, room);
        let pointer = self.move_by_pointer(ui, response, camera, room);
        if !went
            && !pointer.goes
            && let Some(way) = self.travel.take_if(|way| way.stage == response.id)
            && way.left == *camera
            && room.freedom == CameraFreedom::OverGround
        {
            camera.settle_on_ground(room.area);
        }
        pointer.takes
    }

    /// How fast and how high `camera` goes on: as it has since it set out, or as it stands now where
    /// it sets out.
    fn way_on(&self, stage: egui::Id, camera: &OrbitCamera, room: CameraRoom<'_>) -> (Meters, f64) {
        let on = (self.travel.as_ref()).filter(|way| way.stage == stage && way.left == *camera);
        on.map_or_else(
            || {
                let height = { *camera }.stand_clear(room.area.heights.at_hand()).y;
                (room.pace(camera), height)
            },
            |way| (way.pace, way.height),
        )
    }

    fn went(&mut self, stage: egui::Id, camera: &OrbitCamera, (pace, height): (Meters, f64)) {
        self.travel = Some(Travel {
            stage,
            pace,
            height,
            left: *camera,
        });
    }

    fn go_by_keys(
        &mut self,
        ui: &Ui,
        response: &Response,
        camera: &mut OrbitCamera,
        room: CameraRoom<'_>,
    ) -> bool {
        if response.has_focus() {
            let arrows = egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..egui::EventFilter::default()
            };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, arrows));
        }
        let [x, y] = ui.input(EditorKey::arrows_held);
        if [x, y] == [0, 0] || !(room.keys || self.flies(response)) {
            return false;
        }
        // The arrows would walk the keyboard on to a field, and be typed there from then on.
        ui.memory_mut(|memory| {
            if !memory.has_focus(response.id) {
                memory.request_focus(response.id);
            }
            memory.move_focus(egui::FocusDirection::None);
        });
        let (pace, height) = self.way_on(response.id, camera, room);
        let step = self.speed.step(ui, pace);
        let by = DVec2::new(f64::from(x), -f64::from(y)).normalize() * step;
        let heights = room.area.heights.at_hand();
        let height = if room.freedom == CameraFreedom::FromAbove {
            camera.slide(heights, by, height);
            height
        } else {
            camera.fly(heights, DVec3::new(by.x, 0.0, by.y))
        };
        self.went(response.id, camera, (pace, height));
        ui.ctx().request_repaint();
        true
    }

    fn move_by_pointer(
        &mut self,
        ui: &Ui,
        response: &Response,
        camera: &mut OrbitCamera,
        room: CameraRoom<'_>,
    ) -> PointerMove {
        let Some(held) = self.held.as_mut().filter(|held| held.stage == response.id) else {
            self.scroll(ui, response, camera, room);
            return PointerMove::default();
        };
        if !ui.input(|i| i.pointer.button_down(held.button)) {
            let (does, moved) = (held.does, held.moved);
            self.held = None;
            if does == CameraMove::LooksAround && moved && room.freedom == CameraFreedom::OverGround
            {
                camera.settle_on_ground(room.area);
            }
            return PointerMove {
                takes: moved,
                goes: false,
            };
        }
        let does = held.does;
        let mut goes = false;
        if response.dragged() {
            held.moved = true;
            let delta = dragged(ui, response);
            let heights = room.area.heights.at_hand();
            match does {
                CameraMove::LooksAround => {
                    camera.look_around(heights, Vec2::new(delta.x, delta.y));
                }
                CameraMove::Orbits => camera.orbit(Vec2::new(delta.x, delta.y)),
                CameraMove::Zooms => {
                    let nearer = delta.x - delta.y;
                    camera.zoom((-nearer / ZOOM_PIXELS).exp2(), room.farthest);
                }
                CameraMove::Pans => {
                    let per_pixel = camera.metres_per_pixel(room.height);
                    let across = DVec2::new(f64::from(-delta.x), f64::from(delta.y));
                    let (pace, height) = self.way_on(response.id, camera, room);
                    camera.slide(heights, across * per_pixel, height);
                    self.went(response.id, camera, (pace, height));
                    goes = true;
                }
            }
        }
        if does == CameraMove::LooksAround {
            let way = ui.input(EditorKey::flown);
            if way != [0, 0, 0] {
                if let Some(held) = &mut self.held {
                    held.moved = true;
                }
                let (pace, _) = self.way_on(response.id, camera, room);
                let step = self.speed.step(ui, pace);
                let way = DVec3::from_array(way.map(f64::from)).normalize();
                let height = camera.fly(room.area.heights.at_hand(), way * step);
                self.went(response.id, camera, (pace, height));
                goes = true;
                ui.ctx().request_repaint();
            }
            self.speed.scroll(take_scroll(ui));
        }
        PointerMove { takes: true, goes }
    }

    pub(crate) fn flies(&self, response: &Response) -> bool {
        (self.held.as_ref())
            .is_some_and(|held| held.stage == response.id && held.does == CameraMove::LooksAround)
    }

    fn take_hold(&mut self, ui: &Ui, response: &Response, freedom: CameraFreedom) {
        if !response.is_pointer_button_down_on() {
            return;
        }
        let begun = ui.input(|i| {
            let pressed = |button| i.pointer.button_pressed(button);
            if pressed(PointerButton::Middle) {
                Some((PointerButton::Middle, CameraMove::Pans))
            } else if pressed(PointerButton::Secondary) {
                let does = if EditorKey::Orbit.held(i) {
                    CameraMove::Zooms
                } else if freedom == CameraFreedom::FromAbove {
                    CameraMove::Pans
                } else {
                    CameraMove::LooksAround
                };
                Some((PointerButton::Secondary, does))
            } else if pressed(PointerButton::Primary) && EditorKey::Orbit.held(i) {
                let pans = EditorKey::Pan.held(i) || freedom == CameraFreedom::FromAbove;
                let does = if pans {
                    CameraMove::Pans
                } else {
                    CameraMove::Orbits
                };
                Some((PointerButton::Primary, does))
            } else {
                None
            }
        });
        let Some((button, does)) = begun else {
            return;
        };
        if does == CameraMove::LooksAround {
            // Its keys would be typed into whatever has the keyboard.
            response.request_focus();
        }
        self.held = Some(HeldCamera {
            stage: response.id,
            button,
            does,
            moved: false,
        });
    }

    fn scroll(&self, ui: &Ui, response: &Response, camera: &mut OrbitCamera, room: CameraRoom<'_>) {
        if !response.hovered() {
            return;
        }
        let pinch = ui.input(|i| i.zoom_delta());
        let scroll = take_scroll(ui);
        if pinch != 1.0 {
            camera.zoom(1.0 / pinch, room.farthest);
        } else if scroll != 0.0 {
            camera.zoom((-scroll / ZOOM_PIXELS).exp2(), room.farthest);
        }
    }
}

/// What the wheel turned, which whatever scrolls round the stage would take once it is drawn.
fn take_scroll(ui: &Ui) -> f32 {
    ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta))
        .y
}

/// The viewport an area is drawn in: the camera's projection over the screen rectangle it fills,
/// and the ground it looks at.
#[derive(Clone)]
pub struct AreaCanvas {
    pub screen: ERect,
    pub camera: OrbitCamera,
    transform: Transform,
    view: View,
    area: Arc<Area>,
    /// The floor worked on, where the stage is inside of a building.
    floor: Option<WorkedFloor>,
    /// Whether any height it read since [`AreaCanvas::settled`] last asked is coarser than the
    /// ground is.
    makes_do: Arc<AtomicBool>,
}

/// Whether both show every point of the ground at the same place of the screen.
impl PartialEq for AreaCanvas {
    fn eq(&self, other: &AreaCanvas) -> bool {
        self.screen == other.screen
            && self.camera == other.camera
            && self.transform == other.transform
            && self.floor == other.floor
            && Arc::ptr_eq(&self.area, &other.area)
    }
}

/// A floor over the ground that is worked on inside of a building: over the ground the building
/// stands on, what is drawn and pointed at on the ground lies on the floor instead.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkedFloor {
    /// Where the building is written in the scene.
    pub building: String,
    pub height: Meters,
    bounds: Rect<Meters>,
    rooms: Vec<Vec<Pos<Meters>>>,
}

/// How far off the outlines of its rooms, which run along the middle of its walls, a building
/// still stands.
const WALLS_REACH: Meters = Meters(0.5);

impl WorkedFloor {
    /// The floor of `storey` of the building at `pointer`, which stands as `building`: none for
    /// the storey that lies on the ground.
    pub fn of(pointer: &str, building: &AreaBuilding, storey: Storey) -> Option<WorkedFloor> {
        if storey.is_ground() {
            return None;
        }
        let height = building.storeys.get(storey.index())?.low;
        let rooms = building.storeys.iter().flat_map(|storey| &storey.rooms);
        Some(WorkedFloor {
            building: pointer.to_owned(),
            height,
            bounds: building.bounds.inflate(WALLS_REACH.0, WALLS_REACH.0),
            rooms: rooms.cloned().collect(),
        })
    }

    /// Whether the building stands on the ground at `at`.
    pub fn holds(&self, at: Pos<Meters>) -> bool {
        self.bounds.contains(at)
            && self.rooms.iter().any(|room| {
                inside_outline(room, at)
                    || (0..room.len()).any(|side| {
                        let (from, to) = (room[side], room[(side + 1) % room.len()]);
                        let run = to - from;
                        let along = (at - from).dot(run) / run.square_length().max(f64::EPSILON);
                        at.distance(from + run * along.clamp(0.0, 1.0)).0 <= WALLS_REACH.0
                    })
            })
    }

    /// Where `ray` comes down on the floor.
    fn hit(&self, ray: WorldRay) -> Option<Pos<Meters>> {
        let along = (self.height.0 - ray.origin.y) / ray.direction.y;
        let at = (along.is_finite() && along > 0.0).then(|| ray.landing(along))?;
        self.holds(at).then_some(at)
    }
}

impl AreaCanvas {
    /// The way the screen runs from left to right over the ground, one metre long.
    pub fn across(&self) -> Offset<Meters> {
        let (sin, cos) = f64::from(self.camera.yaw.0).sin_cos();
        Offset::new(cos, -sin)
    }

    pub fn new(screen: ERect, camera: OrbitCamera, area: Arc<Area>) -> AreaCanvas {
        let transform = camera.transform(area.heights.at_hand());
        let view = view_from(
            transform,
            Vec2::new(screen.width(), screen.height()),
            camera.lens(),
        );
        AreaCanvas {
            screen,
            camera,
            transform,
            view,
            area,
            floor: None,
            makes_do: Arc::default(),
        }
    }

    /// The canvas with `floor` worked on.
    pub fn on_floor(self, floor: Option<WorkedFloor>) -> AreaCanvas {
        AreaCanvas { floor, ..self }
    }

    /// The floor worked on, where the stage is inside of a building.
    pub fn floor(&self) -> Option<&WorkedFloor> {
        self.floor.as_ref()
    }

    /// How high what lies on the ground at `at` lies: on the floor worked on, else on the ground
    /// read at hand.
    pub fn height_at(&self, at: Pos<Meters>) -> Meters {
        self.floor_at(at).unwrap_or_else(|| {
            let mut ground = self.ground().reader();
            let height = ground.height_at(at);
            self.note(&ground);
            height
        })
    }

    /// Whether `draw` read all the ground it draws on as it lies to its finest, rather than coarser
    /// where that isn't at hand yet.
    pub(super) fn settled(&self, draw: impl FnOnce()) -> bool {
        self.makes_do.store(false, Ordering::Relaxed);
        draw();
        !self.makes_do.load(Ordering::Relaxed)
    }

    fn note(&self, ground: &GroundReader<'_, GroundHeight>) {
        if ground.makes_do() {
            self.makes_do.store(true, Ordering::Relaxed);
        }
    }

    fn floor_at(&self, at: Pos<Meters>) -> Option<Meters> {
        (self.floor.as_ref())
            .filter(|floor| floor.holds(at))
            .map(|floor| floor.height)
    }

    /// `at`, a point on the ground, as the canvas has the ground: on the floor worked on, where it
    /// lies over that.
    pub(super) fn on_ground(&self, at: DVec3) -> DVec3 {
        let floor = self.floor_at(Pos::new(at.x, at.z));
        floor.map_or(at, |height| at.with_y(height.0))
    }

    /// The area's heights read at hand: a canvas is asked many times a frame where the ground
    /// shows, and never holds the frame up to work the ground out.
    pub fn ground(&self) -> HeightReads<'_> {
        self.area.heights.at_hand()
    }

    /// Where the camera stands, tilted clear of the ground.
    pub fn transform(&self) -> Transform {
        self.transform
    }

    pub fn area(&self) -> &Arc<Area> {
        &self.area
    }

    /// The camera's projection of the world onto the screen rectangle.
    pub fn view(&self) -> &View {
        &self.view
    }

    /// Where the camera's view tells positions from.
    pub fn origin(&self) -> RenderOrigin {
        self.camera.origin()
    }

    /// A point of the ground `height` above it, as the camera's view tells it.
    pub fn world_point(&self, at: Pos<Meters>, height: Meters) -> Vec3 {
        self.origin().world_point(at, height)
    }

    /// Where a point of the ground shows on the screen.
    pub(crate) fn to_screen(&self, at: Pos<Meters>) -> Pos2 {
        self.lifted(at, Meters(0.0))
    }

    /// Where a point of the ground shows on the screen as a pick there finds it: none until the
    /// ground under it is at hand to its finest, which asking has worked out beside the frames.
    pub(crate) fn to_screen_known(&self, at: Pos<Meters>) -> Option<Pos2> {
        let known = self.floor_at(at).is_some() || self.ground().knows(at, FINEST_STEP);
        known.then(|| self.to_screen(at))
    }

    /// Where a point `height` above the ground shows on the screen; a point behind the camera is
    /// put far off it.
    pub fn lifted(&self, at: Pos<Meters>, height: Meters) -> Pos2 {
        self.point(self.world_point(at, self.height_at(at) + height))
    }

    /// Where a point in the world's own metres shows on the screen; a point behind the camera is
    /// put far off it.
    pub fn point_at(&self, at: DVec3) -> Pos2 {
        self.point(self.origin().render_point(at))
    }

    /// Where a point of the world shows on the screen; a point behind the camera is put far off
    /// it.
    pub fn point(&self, world: Vec3) -> Pos2 {
        match self.view.project(world) {
            Some(window) => self.screen.min + ui::egui::Vec2::new(window.x, window.y),
            None => Pos2::new(-1.0e5, -1.0e5),
        }
    }

    /// Where the shape with `corners` on the ground shows on the screen, cut off where it runs
    /// behind the camera.
    pub(crate) fn cut_to_screen(&self, corners: &[Pos<Meters>]) -> Vec<Pos2> {
        let stood: Vec<Vec3> = corners
            .iter()
            .map(|&at| self.world_point(at, self.height_at(at)))
            .collect();
        let mut shown = Vec::with_capacity(stood.len() + 1);
        for (nth, &at) in stood.iter().enumerate() {
            let next = stood[(nth + 1) % stood.len()];
            let (here, there) = (self.view.project(at), self.view.project(next));
            shown.extend(here);
            if here.is_some() != there.is_some() {
                let (front, behind) = if here.is_some() {
                    (at, next)
                } else {
                    (next, at)
                };
                let (seen, _) = (0..CUT_HALVINGS).fold((front, behind), |(seen, unseen), _| {
                    let middle = seen.midpoint(unseen);
                    match self.view.project(middle) {
                        Some(_) => (middle, unseen),
                        None => (seen, middle),
                    }
                });
                shown.extend(self.view.project(seen));
            }
        }
        let onto = |at: Vec2| self.screen.min + ui::egui::Vec2::new(at.x, at.y);
        shown.into_iter().map(onto).collect()
    }

    /// The ray through a screen point.
    pub fn ray(&self, screen: Pos2) -> Ray3d {
        let window = screen - self.screen.min;
        self.view.ray(Vec2::new(window.x, window.y))
    }

    /// The same view over the ground of `area` instead.
    pub(crate) fn over(&self, area: Arc<Area>) -> AreaCanvas {
        AreaCanvas {
            floor: self.floor.clone(),
            ..AreaCanvas::new(self.screen, self.camera, area)
        }
    }

    /// The ground under a screen point, or what of the floor worked on lies there, when it points
    /// at the area.
    pub(crate) fn to_ground(&self, screen: Pos2) -> Option<Pos<Meters>> {
        let ray = self.origin().ray(self.ray(screen));
        let on_floor = self.floor.as_ref().and_then(|floor| floor.hit(ray));
        on_floor.or_else(|| {
            ground_hit_through(
                self.ground(),
                self.area.size.bounds().inflate(0.5, 0.5),
                ray,
                self.view.lens(),
            )
        })
    }

    /// Where the surface of liquid `depth` deep lies under the pointer that points through it at
    /// `bed`, the ground under it.
    pub(super) fn on_liquid(&self, bed: Pos<Meters>, depth: Meters) -> Pos<Meters> {
        let heights = self.ground();
        let (eye, over) = self.camera.eye(heights);
        let above = heights.height_at(eye).0 + over.0 - heights.height_at(bed).0;
        if above <= depth.0 {
            return bed;
        }
        bed + (eye - bed) * (depth.0 / above)
    }

    /// Screen pixels a metre of ground takes at the camera's target.
    pub fn scale(&self) -> f32 {
        (1.0 / self.camera.metres_per_pixel(self.screen.height())) as f32
    }

    /// Where the middle of a rectangle of ground shows on the screen, and about how many pixels
    /// across the rectangle shows there; none behind the camera.
    pub fn glance(&self, ground: Rect<Meters>) -> Option<(Pos2, f32)> {
        let middle = ground.center();
        self.glance_from(
            DVec3::new(middle.x, self.height_at(middle).0, middle.y),
            ground,
        )
    }

    /// As [`AreaCanvas::glance`], the middle of the rectangle standing at `at`, in the world's own
    /// metres.
    pub fn glance_from(&self, at: DVec3, ground: Rect<Meters>) -> Option<(Pos2, f32)> {
        let at = self.origin().render_point(at);
        let window = self.view.project(at)?;
        let from_eye = Meters(f64::from(self.view.eye().distance(at)));
        let across =
            ground.size.width.max(ground.size.height) as f32 * self.view.pixels_per_meter(from_eye);
        Some((
            self.screen.min + ui::egui::Vec2::new(window.x, window.y),
            across,
        ))
    }

    /// Whether any of a shape `across` pixels wide around `at` on the screen is within the
    /// camera's window.
    pub fn shows(&self, at: Pos2, across: f32) -> bool {
        self.screen.expand(across / 2.0).contains(at)
    }

    /// Whether any of `ground` is within the camera's window.
    pub fn sees(&self, ground: Rect<Meters>) -> bool {
        self.screen.intersects(self.rect(ground))
    }

    /// The tiles of `size` the camera sees, from the top level down, each it sees split in four
    /// until `enough` takes it, by its key and about how many pixels across it shows, or it is of
    /// the finest level: [`MOST_SEEN_TILES`] at the most.
    pub fn seen_tiles(
        &self,
        size: GroundSize,
        enough: impl Fn(TileKey, f32) -> bool,
    ) -> Vec<TileKey> {
        let top = size.top();
        let (columns, rows) = size.tiles_at(top);
        let mut stack: Vec<TileKey> = (0..rows)
            .flat_map(|row| {
                (0..columns).map(move |column| TileKey {
                    level: top,
                    column,
                    row,
                })
            })
            .collect();
        let mut seen = Vec::new();
        while let Some(key) = stack.pop() {
            if seen.len() >= MOST_SEEN_TILES {
                break;
            }
            let rect = key.rect(size);
            if rect.is_empty() || !self.sees(rect) {
                continue;
            }
            let Some((_, across)) = self.glance(rect) else {
                continue;
            };
            if key.level == 0 || enough(key, across) {
                seen.push(key);
                continue;
            }
            let (columns, rows) = size.tiles_at(key.level - 1);
            stack.extend(
                key.children()
                    .into_iter()
                    .filter(|child| child.column < columns && child.row < rows),
            );
        }
        seen
    }

    /// The box on the screen around a rectangle of ground.
    pub fn rect(&self, rect: Rect<Meters>) -> ERect {
        let corners = engine::core::geometry::corners(rect);
        ERect::from_points(&corners.map(|corner| self.to_screen(corner)))
    }

    /// A rectangle of ground as a line going round it over the terrain.
    pub fn outline(&self, rect: Rect<Meters>) -> Vec<Pos2> {
        let corners = engine::core::geometry::corners(rect);
        self.closed(&corners)
    }

    /// A line through `points` on the ground, bent over the terrain, closed back to its start.
    pub fn closed(&self, points: &[Pos<Meters>]) -> Vec<Pos2> {
        let mut round: Vec<Pos<Meters>> = points.to_vec();
        if let Some(first) = points.first() {
            round.push(*first);
        }
        self.polyline(&round)
    }

    /// A line through `points` on the ground, bent over the terrain where the camera sees it.
    pub(crate) fn polyline(&self, points: &[Pos<Meters>]) -> Vec<Pos2> {
        let mut out = Vec::new();
        let Some(&first) = points.first() else {
            return out;
        };
        let mut ground = self.ground().reader();
        let mut from = self.shown_point(&mut ground, first);
        out.push(from.on_screen);
        for pair in points.windows(2) {
            let to = self.shown_point(&mut ground, pair[1]);
            self.bend(&mut ground, (pair[0], from), (pair[1], to), &mut out);
            from = to;
        }
        self.note(&ground);
        out
    }

    /// The line from `from`, whose point `out` ends with, on to `to`, each with where it shows:
    /// bent over the terrain where the camera sees it and it shows long enough to bend, straight
    /// elsewhere. A long line is halved until each half is out of sight, shows too short to bend,
    /// or is short enough to bend at once, so a line costs what of it shows, however far it runs.
    fn bend(
        &self,
        ground: &mut GroundReader<'_, GroundHeight>,
        (from, from_shown): (Pos<Meters>, ShownPoint),
        (to, to_shown): (Pos<Meters>, ShownPoint),
        out: &mut Vec<Pos2>,
    ) {
        let end = to_shown.on_screen;
        let across = from_shown.on_screen.distance(end);
        let in_front = from_shown.in_front && to_shown.in_front;
        if (in_front && across < BEND_PIXELS) || !self.sees_stretch(from, to) {
            out.push(end);
            return;
        }
        if from.distance(to).0 > SEEN_STRETCH {
            let middle = from.lerp(to, 0.5);
            let middle_shown = self.shown_point(ground, middle);
            self.bend(ground, (from, from_shown), (middle, middle_shown), out);
            self.bend(ground, (middle, middle_shown), (to, to_shown), out);
            return;
        }
        if across >= BEND_PIXELS {
            let on_ground = from.distance(to).0 / LINE_STEP;
            let steps = on_ground
                .min(f64::from(across / LINE_STEP_PIXELS))
                .ceil()
                .max(1.0) as usize;
            for step in 1..steps {
                let t = step as f64 / steps as f64;
                out.push(self.shown_point(ground, from.lerp(to, t)).on_screen);
            }
        }
        out.push(end);
    }

    /// Where a point of the ground shows on the screen and whether it lies in front of the camera,
    /// read through `ground`, which keeps hold of the ground a line's points lie on one after
    /// another. A point behind the camera is put far off the screen.
    fn shown_point(
        &self,
        ground: &mut GroundReader<'_, GroundHeight>,
        at: Pos<Meters>,
    ) -> ShownPoint {
        let height = (self.floor_at(at)).unwrap_or_else(|| ground.height_at(at));
        match self.view.project(self.world_point(at, height)) {
            Some(window) => ShownPoint {
                on_screen: self.screen.min + ui::egui::Vec2::new(window.x, window.y),
                in_front: true,
            },
            None => ShownPoint {
                on_screen: Pos2::new(-1.0e5, -1.0e5),
                in_front: false,
            },
        }
    }

    /// Whether the camera may see any of the ground between `from` and `to`, at any height the
    /// area's ground spans.
    fn sees_stretch(&self, from: Pos<Meters>, to: Pos<Meters>) -> bool {
        let relief = self.area.heights.relief();
        let (low, high) = (
            self.world_point(from, relief.lowest),
            self.world_point(to, relief.highest),
        );
        self.view.may_see(low.min(high), low.max(high))
    }

    /// A circle of `radius` round `center` on the ground, bent over the terrain.
    pub fn circle(&self, center: Pos<Meters>, radius: f64) -> Vec<Pos2> {
        let points = ring(center, radius).into_iter();
        points.map(|at| self.to_screen(at)).collect()
    }
}

/// A box standing on the terrain, as a pick finds a module's body above the ground, in the world's
/// own metres.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StandingBox {
    min: DVec3,
    max: DVec3,
}

impl StandingBox {
    /// The box over `bounds`, from the lowest ground under its corners, as `ground` reads it,
    /// to `height` over the highest.
    pub fn on(
        mut ground: impl FnMut(Pos<Meters>) -> Meters,
        bounds: Rect<Meters>,
        height: f64,
    ) -> StandingBox {
        let grounds = engine::core::geometry::corners(bounds).map(|corner| ground(corner).0);
        let floor = grounds.iter().copied().fold(f64::INFINITY, f64::min);
        let ceiling = grounds.iter().copied().fold(f64::NEG_INFINITY, f64::max) + height;
        StandingBox {
            min: DVec3::new(bounds.min_x(), floor, bounds.min_y()),
            max: DVec3::new(bounds.max_x(), ceiling, bounds.max_y()),
        }
    }

    /// How far along `ray` it enters the box, if it does.
    pub fn entered_by(&self, ray: WorldRay) -> Option<f64> {
        ray_box(ray, self.min, self.max)
    }
}

/// How far along `ray` it enters the box from `min` to `max`, if it does.
fn ray_box(ray: WorldRay, min: DVec3, max: DVec3) -> Option<f64> {
    let origin = ray.origin;
    let direction = ray.direction;
    let (mut enter, mut exit) = (0.0f64, f64::INFINITY);
    for axis in 0..3 {
        if direction[axis].abs() < 1e-6 {
            if origin[axis] < min[axis] || origin[axis] > max[axis] {
                return None;
            }
            continue;
        }
        let t1 = (min[axis] - origin[axis]) / direction[axis];
        let t2 = (max[axis] - origin[axis]) / direction[axis];
        enter = enter.max(t1.min(t2));
        exit = exit.min(t1.max(t2));
        if enter > exit {
            return None;
        }
    }
    Some(enter)
}

/// A point of a ground line as the camera shows it.
#[derive(Clone, Copy)]
struct ShownPoint {
    on_screen: Pos2,
    in_front: bool,
}

/// How far the pointer has moved the drag of `response` this frame: on the frame the drag is
/// known, all the way from where the button went down, since a drag is known only once the
/// pointer has moved some way.
fn dragged(ui: &Ui, response: &Response) -> egui::Vec2 {
    let from_press = ui.input(|i| Some(i.pointer.interact_pos()? - i.pointer.press_origin()?));
    match from_press {
        Some(moved) if response.drag_started() => moved,
        _ => response.drag_delta(),
    }
}
