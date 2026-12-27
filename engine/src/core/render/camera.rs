//! The camera: a perspective view pitched down on a point of the ground, turned to any yaw, tilted
//! between looking down and looking out toward the horizon, set to one of three distances, and the
//! ray it casts through the pointer. The view is a pure projection of the rig, so the probe, the
//! plates and the picking all project the way the camera draws. The camera never stands under
//! the ground: where the ground rises between it and what it looks at, it tilts further down to
//! pass over it. It can be put on a shot, a fixed place of its own, which it glides onto and back
//! from while where the player keeps it stays as it was.

use std::f32::consts::{PI, TAU};

use bevy::anti_alias::smaa::Smaa;
use bevy::anti_alias::taa::TemporalAntiAliasing;
use bevy::camera::Hdr;
use bevy::camera::primitives::{Aabb, Frustum};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::light::{ShadowFilteringMethod, VolumetricFog};
use bevy::math::DVec2;
use bevy::pbr::ScreenSpaceAmbientOcclusion;
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_component::ExtractComponent;
use bevy::render::view::{ColorGrading, ColorGradingGlobal, ColorGradingSection};
use bevy::shape::ViewFrustum;
use bevy::window::PrimaryWindow;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::origin::{OriginMoved, RenderOrigin, WorldRay};
use crate::core::geometry::TurnedBox;
use crate::core::ground::{
    GroundReads, HeightReads, Heightfield, Level, LiquidSurface, StoodOn, UpperFloor,
};
use crate::core::gui;
use crate::core::math::{Pos, Rect, Rgb};
use crate::core::render::video::VideoPreferences;
use crate::core::render::world::gpu::arena::Housed;
use crate::core::units::{Degrees, Meters, Radians, Seconds, Stops, Storey};

/// How near the eye the camera draws anything.
pub const NEAR_PLANE: Meters = Meters(0.5);

/// How far off the camera's far plane lies: past all a view shows, however far the ground and
/// what stands on it reach. Nothing is drawn by it, but what lies beyond it is left out of a
/// view, and left to itself a camera has it a kilometre off.
const FAR_PLANE: Meters = Meters(1.0e9);
/// How many pixels a thing must span to be drawn: smaller, a view shows only what lies behind it.
pub const FEWEST_PIXELS: f32 = 1.0;
/// How near the angle it eases to the camera comes to rest on it, too near to see.
const REST_ANGLE: Radians = Radians(0.001);
/// How near the distance it eases to the camera comes to rest on it, too near to see.
const REST_DISTANCE: Meters = Meters(0.01);

/// How far over the ground an eye comes to rest where the ground holds it up: more than the
/// nearest it draws, so it has room to ride out a bump under it rather than follow it.
const EYE_CLEARANCE: Meters = Meters(1.0);
/// The furthest an eye tilts to pass over the ground: a hair short of straight down, where it
/// would have no way up, and as far the other way.
const STEEPEST: Degrees = Degrees(89.9);
/// How near the least tilt that passes over the ground is found: nearer than a pixel tells.
const SIGHT_ANGLE: Radians = Radians(0.00001);
/// How far along its line of sight an eye is first held to the ground, as a share of the line:
/// what it looks at may stand on the ground itself.
const SIGHT_START: f32 = 0.001;

/// An eye looking at a point of the world from a yaw, a pitch down and a distance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orbit {
    pub target: Vec3,
    pub yaw: Radians,
    pub pitch: Radians,
    pub distance: Meters,
}

impl Orbit {
    pub fn eye(&self) -> Vec3 {
        let (sin, cos) = self.pitch.0.sin_cos();
        let distance = self.distance.0 as f32;
        let back = Vec3::new(0.0, distance * sin, distance * cos);
        self.target + Quat::from_rotation_y(self.yaw.0) * back
    }

    pub fn transform(&self) -> Transform {
        Transform::from_translation(self.eye()).looking_at(self.target, Vec3::Y)
    }

    /// The least the orbit tilts down for its line of sight to pass over the ground of
    /// `heights`, whatever its own tilt: clear of it by `clearance` at the eye, and by less the
    /// nearer what it looks at. A line of sight tilted further down lies higher over less of the
    /// ground, so past the least tilt that clears it every tilt does, and that tilt moves as
    /// smoothly as the ground lies when the orbit moves over it.
    pub fn least_pitch_over(
        &self,
        heights: HeightReads<'_>,
        origin: &RenderOrigin,
        clearance: Meters,
    ) -> Radians {
        let tilted = |pitch: f32| Orbit {
            pitch: Radians(pitch),
            ..*self
        };
        let steepest = STEEPEST.radians().0;
        let (mut under, mut over) = (-steepest, steepest);
        if tilted(under).clears(heights, origin, clearance) {
            return Radians(under);
        }
        while over - under > SIGHT_ANGLE.0 {
            let middle = (under + over) / 2.0;
            if tilted(middle).clears(heights, origin, clearance) {
                over = middle;
            } else {
                under = middle;
            }
        }
        Radians(over)
    }

    /// Whether the line of sight passes over the ground of `heights` all the way from what it
    /// looks at to the eye, as the ground lies between its samples.
    fn clears(&self, heights: HeightReads<'_>, origin: &RenderOrigin, clearance: Meters) -> bool {
        let clearance = clearance.0.min(self.distance.0 / 2.0) as f32;
        let along = self.eye() - Vec3::Y * clearance - self.target;
        let length = along.length();
        heights
            .first_under(
                origin.world_space(self.target),
                (along / length).as_dvec3(),
                f64::from(length * SIGHT_START),
                f64::from(length),
            )
            .is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    pub eye: Vec3,
    pub target: Vec3,
}

impl Shot {
    pub fn transform(&self) -> Transform {
        Transform::from_translation(self.eye).looking_at(self.target, Vec3::Y)
    }

    /// The shot with its eye raised clear of the ground of `heights`, so it never draws the
    /// ground from under it.
    pub fn over(self, heights: HeightReads<'_>, origin: &RenderOrigin) -> Shot {
        let ground = heights.height_at(origin.ground_pos(self.eye)).0;
        Shot {
            eye: self
                .eye
                .with_y(self.eye.y.max((ground + EYE_CLEARANCE.0) as f32)),
            ..self
        }
    }

    fn yaw(&self) -> Radians {
        let back = self.eye - self.target;
        Radians(back.x.atan2(back.z))
    }

    fn pitch(&self) -> Radians {
        let back = self.eye - self.target;
        Radians(back.y.atan2(back.xz().length()))
    }
}

/// A camera on a shot or on its way to one, or with `to` none on its way back to where the player
/// keeps it. It is held by what is left of the way rather than by where it is: a place far from
/// the world's origin is too coarse a number to close the last of the way in, and what is left
/// is as fine a one wherever the camera glides.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Staging {
    to: Option<Shot>,
    /// Where it was going as of its last step.
    goal: Shot,
    eye_left: Vec3,
    target_left: Vec3,
    eye_speed: Vec3,
    target_speed: Vec3,
}

impl Staging {
    /// The staging as it lies once the origin moves `by` toward it.
    fn shift(&mut self, by: Vec3) {
        for shot in self.to.iter_mut().chain([&mut self.goal]) {
            shot.eye -= by;
            shot.target -= by;
        }
    }

    fn resting_on(goal: Shot) -> Staging {
        Staging {
            to: None,
            goal,
            eye_left: Vec3::ZERO,
            target_left: Vec3::ZERO,
            eye_speed: Vec3::ZERO,
            target_speed: Vec3::ZERO,
        }
    }

    fn at(&self) -> Shot {
        Shot {
            eye: self.goal.eye + self.eye_left,
            target: self.goal.target + self.target_left,
        }
    }

    /// Makes `goal` where it goes, from where it is.
    fn head_for(&mut self, goal: Shot) {
        self.eye_left += self.goal.eye - goal.eye;
        self.target_left += self.goal.target - goal.target;
        self.goal = goal;
    }

    fn arrived(&self) -> bool {
        self.eye_left == Vec3::ZERO && self.target_left == Vec3::ZERO
    }

    fn step(&mut self, ease: Seconds, dt: Seconds) {
        self.eye_left = damped(self.eye_left, Vec3::ZERO, &mut self.eye_speed, ease, dt);
        self.target_left = damped(
            self.target_left,
            Vec3::ZERO,
            &mut self.target_speed,
            ease,
            dt,
        );
        let fastest = self.eye_speed.length().max(self.target_speed.length());
        let furthest = self.eye_left.length().max(self.target_left.length());
        if fastest < REST_DISTANCE.0 as f32 && furthest < REST_DISTANCE.0 as f32 {
            *self = Staging {
                to: self.to,
                ..Staging::resting_on(self.goal)
            };
        }
    }
}

/// How the camera frames the world.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct CameraFraming {
    /// How much of the world the camera takes in, top to bottom.
    pub fov: Degrees,
    /// How far down it looks when brought home.
    pub pitch: Degrees,
    /// The least it may look down, out over the ground, and the most, toward straight down.
    pub lowest_pitch: Degrees,
    /// The most it may look down, toward straight down.
    pub highest_pitch: Degrees,
    /// How far one press of a turn key turns it.
    pub turn_step: Degrees,
    /// How far one press of a tilt key tilts it.
    pub tilt_step: Degrees,
    /// How far it stands back from what it looks at, at each zoom.
    pub zooms: Zooms,
    /// How long it takes to catch up with a turn or a tilt: in this long it closes nearly two
    /// thirds of the way, and slows as it nears, so it trails a drag smoothly and eases out after.
    pub turn_ease: Seconds,
    /// How long it takes to catch up with a zoom step, in the same way.
    pub zoom_ease: Seconds,
    /// How long it takes to glide onto a shot it is put on, from one shot to the next and back to
    /// where the player keeps it: it sets off gently, is nearly there in twice this long, and
    /// comes to rest as gently.
    pub shot_ease: Seconds,
}

/// The camera's distances along its pitch line, nearest first; it is brought home to the middle.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Zooms {
    /// How far off it stands at the nearest zoom.
    pub close: Meters,
    /// How far off it stands when brought home.
    pub middle: Meters,
    /// How far off it stands at the farthest zoom.
    pub wide: Meters,
}

/// How the world's picture is finished.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct PictureGrade {
    /// How much of the light blooms over its rim, so what the light catches glows softly into the
    /// shade around it.
    pub bloom: f32,
    /// How saturated the colours stay after the tone mapping, of its own: a little under it keeps
    /// a painted colour reading as painted, as the curve deepens colour as it lifts contrast.
    pub saturation: f32,
    /// How far the picture is opened over the light the world's lights are measured in.
    pub exposure: Stops,
    /// What shows where nothing of the world is drawn.
    pub void: Rgb,
}

#[derive(Component)]
pub struct WorldCamera;

/// Where in the world a camera that draws the world looks: the subject of its view. The props
/// as near its eye as that are what the view is about, and the player's prop detail never hands
/// them over to their pictures sooner than their pictures stay sharp (see `PropDetail`). A camera
/// without one eases every prop alike.
#[derive(Component, ExtractComponent, Clone, Copy, Debug, PartialEq)]
#[extract_app(RenderApp)]
pub struct CameraFocus(pub Vec3);

/// A camera that draws the world the way the player sees it, finished by `picture` in its grade.
#[derive(Component, Clone, Copy)]
pub struct WorldPicture(pub PictureGrade);

/// How many steps the air is marched in along each pixel's ray for the sun's shafts: eight
/// under the jitter the shafts are drawn with, which the temporal anti-aliasing spreads over
/// frames, show as thirty-two did at a quarter of the cost.
const AIR_STEPS: u32 = 8;

/// How every camera that draws the world finishes its picture: in a high range of light, the air
/// lit by the sun's shafts, creases shaded by what stands around them, soft shadows, under the
/// sky's own scattering (`air::FlatAir`) and lighting (`sky::show`), and all of it settled over
/// the frames by temporal anti-aliasing (`finish_new_picture`); then what the light catches
/// blooms over its rim, the light is opened up and mapped to the screen's range by a filmic
/// curve, which deepens the shade and lifts the light, dithered against banding, and smoothed
/// once more by morphological anti-aliasing over the finished picture, which takes the clearings
/// along with the geometry's edges. The shafts, the shaded creases, the bloom and the smoothing
/// are drawn as the player's `VideoPreferences` ask.
pub fn picture(grade: PictureGrade) -> impl Bundle {
    (
        WorldPicture(grade),
        Hdr,
        Msaa::Off,
        Tonemapping::AcesFitted,
        grading(Tone::NEUTRAL, grade),
        DebandDither::Enabled,
    )
}

/// Starts every world picture's temporal smoothing over from the frame being drawn, so that what
/// the frames before showed, however many the world took to stand, leaves no trace in it. The
/// smoothing blends a frame in a little at a time, and what is thin on the screen, a blade of
/// grass or a pebble's shadow, takes seconds to show whole against a history without it: whoever
/// lifts a veil onto a world calls this as it does, so the world is first seen whole.
pub fn forget_history(world: &mut World) {
    for mut smoothing in world
        .query_filtered::<&mut TemporalAntiAliasing, With<WorldPicture>>()
        .iter_mut(world)
    {
        smoothing.reset = true;
    }
}

/// How a picture is finished beside the engine's own finish: opened `exposure` brighter, its
/// colours `saturation` times as saturated, its midtones `contrast` times as contrasted and its
/// light warmed toward amber by `warmth`, or cooled toward blue below 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    pub exposure: Stops,
    pub saturation: f32,
    pub contrast: f32,
    pub warmth: f32,
}

impl Tone {
    pub const NEUTRAL: Tone = Tone {
        exposure: Stops(0.0),
        saturation: 1.0,
        contrast: 1.0,
        warmth: 0.0,
    };
}

/// The grading a picture of `grade` finished in `tone` is drawn through.
pub fn grading(tone: Tone, grade: PictureGrade) -> ColorGrading {
    ColorGrading {
        global: ColorGradingGlobal {
            exposure: grade.exposure.0 + tone.exposure.0,
            post_saturation: grade.saturation * tone.saturation,
            temperature: tone.warmth,
            ..default()
        },
        midtones: ColorGradingSection {
            contrast: tone.contrast,
            ..default()
        },
        ..default()
    }
}

/// A new picture is finished at once, before it draws a frame: what settles it over the frames,
/// which the clearings' frame-stepped dither relies on to read as a translucency, how it softens
/// the shadows' edges, and the rest as the player's video preferences ask. The sky it sees is the
/// shown area's (`sky::show`).
///
/// The sun turns as the day goes, so each frame its shadows are drawn anew under it, each time
/// elsewhere among their texels. Read through a filter a few texels wide and alike every frame
/// they hold still all the same; a narrower one, or one that steps from frame to frame, shows
/// every shadow's edge flickering.
pub(super) fn finish_new_picture(
    add: On<Add<WorldPicture>>,
    video: Res<VideoPreferences>,
    grades: Query<&WorldPicture>,
    mut commands: Commands,
) {
    let Ok(&WorldPicture(grade)) = grades.get(add.entity) else {
        return;
    };
    let mut picture = commands.entity(add.entity);
    picture.insert((
        TemporalAntiAliasing::default(),
        ShadowFilteringMethod::Gaussian,
    ));
    finish(&mut picture, *video, grade);
}

/// Every picture is finished anew as the player's video preferences or its grade change.
pub(super) fn refinish_pictures(
    video: Res<VideoPreferences>,
    pictures: Query<(Entity, Ref<WorldPicture>)>,
    mut commands: Commands,
) {
    for (picture, grade) in &pictures {
        if video.is_changed() || (grade.is_changed() && !grade.is_added()) {
            finish(&mut commands.entity(picture), *video, grade.0);
        }
    }
}

fn finish(picture: &mut EntityCommands, video: VideoPreferences, grade: PictureGrade) {
    match video.ambient_occlusion.level() {
        Some(quality_level) => picture.insert(ScreenSpaceAmbientOcclusion {
            quality_level,
            ..default()
        }),
        None => picture.remove::<ScreenSpaceAmbientOcclusion>(),
    };
    if video.bloom {
        picture.insert(Bloom {
            intensity: grade.bloom,
            ..Bloom::NATURAL
        });
    } else {
        picture.remove::<Bloom>();
    }
    match video.anti_aliasing.preset() {
        Some(preset) => picture.insert(Smaa { preset }),
        None => picture.remove::<Smaa>(),
    };
    if video.light_shafts {
        // Bevy's volumetric fog adds its ambient light to every ray that crosses a volume, however
        // thin the volume is, and most to the shortest rays, so a volume would show as a glowing
        // box. The air takes no ambient: the haze lights the fog by the sky.
        picture.insert(VolumetricFog {
            ambient_intensity: 0.0,
            jitter: 0.5,
            step_count: AIR_STEPS,
            ..default()
        });
    } else {
        picture.remove::<VolumetricFog>();
    }
}

/// A perspective `fov` high over a viewport `width` by `height`.
pub fn lens(fov: Degrees, width: u32, height: u32) -> Projection {
    Projection::Perspective(PerspectiveProjection {
        fov: fov.radians().0,
        near: NEAR_PLANE.0 as f32,
        far: FAR_PLANE.0 as f32,
        aspect_ratio: width as f32 / height.max(1) as f32,
        ..default()
    })
}

/// Which of its three distances the camera is kept at, along its pitch line.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Zoom {
    Close,
    #[default]
    Middle,
    Wide,
}

impl Zoom {
    /// How many steps the zoom has.
    pub const STEPS: u8 = 3;

    pub fn distance(self, zooms: &Zooms) -> Meters {
        match self {
            Zoom::Close => zooms.close,
            Zoom::Middle => zooms.middle,
            Zoom::Wide => zooms.wide,
        }
    }

    pub fn closer(self) -> Zoom {
        match self {
            Zoom::Close | Zoom::Middle => Zoom::Close,
            Zoom::Wide => Zoom::Middle,
        }
    }

    pub fn wider(self) -> Zoom {
        match self {
            Zoom::Close => Zoom::Middle,
            Zoom::Middle | Zoom::Wide => Zoom::Wide,
        }
    }

    /// The step as the probe reports it: 0 close, 1 middle, 2 wide.
    pub fn step(self) -> u8 {
        match self {
            Zoom::Close => 0,
            Zoom::Middle => 1,
            Zoom::Wide => 2,
        }
    }
}

/// Every system that moves the [`CameraRig`] in a frame, run before the world's view takes in where
/// the camera looks, so what stands for the view is the frame's own.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct CameraRigSystems;

/// Where the camera looks from: at a point of the world, from a yaw and a distance that ease toward
/// what the player last asked for, framed as the game frames it, and tilted no less far down than
/// the ground in its line of sight lets it. A client resource, never replicated, there once the
/// game's look is known.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct CameraRig {
    framing: CameraFraming,
    target: Vec3,
    yaw: Radians,
    wanted_yaw: Radians,
    pitch: Radians,
    wanted_pitch: Radians,
    /// The least far down the ground lets it tilt.
    floor: Radians,
    distance: Meters,
    zoom: Zoom,
    staging: Option<Staging>,
}

/// How the player likes the camera to move.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraPreferences {
    /// How long the camera takes to catch up with a turn or a tilt, when the player chose rather
    /// than keep the game's own [`CameraFraming::turn_ease`].
    pub turn_ease: Option<Seconds>,
    /// Whether the player likes less motion: no [`CameraShake`] throws the camera off where its
    /// rig places it, and a view that follows someone cuts to where they were put rather than
    /// sweeps there.
    pub steady: bool,
}

impl CameraRig {
    /// A camera framed by `framing`, brought home.
    pub fn new(framing: CameraFraming) -> CameraRig {
        CameraRig {
            framing,
            target: Vec3::ZERO,
            yaw: Radians(0.0),
            wanted_yaw: Radians(0.0),
            pitch: framing.pitch.radians(),
            wanted_pitch: framing.pitch.radians(),
            floor: Radians(-STEEPEST.radians().0),
            distance: Zoom::default().distance(&framing.zooms),
            zoom: Zoom::default(),
            staging: None,
        }
    }

    pub fn framing(&self) -> &CameraFraming {
        &self.framing
    }

    /// Frames the camera anew, easing from where it stands to where the new framing keeps it.
    pub fn reframe(&mut self, framing: CameraFraming) {
        self.framing = framing;
        self.tilt(Degrees(0.0));
    }

    /// Points the camera at `at`, `height` above the ground there.
    pub fn look_at(&mut self, origin: &RenderOrigin, at: Pos<Meters>, height: Meters) {
        self.target = origin.world_point(at, height);
    }

    pub fn target(&self) -> Vec3 {
        self.shot().target
    }

    /// Glides the camera onto `shot`, or with none back to where the player keeps it, which a
    /// shot never moves.
    pub fn stage(&mut self, shot: Option<Shot>) {
        if shot.is_none() && self.staging.is_none() {
            return;
        }
        let kept = self.kept();
        let staging = self.staging.get_or_insert(Staging::resting_on(kept));
        staging.to = shot;
        staging.head_for(shot.unwrap_or(kept));
    }

    /// Puts the camera on `shot` at once, at rest there.
    pub fn cut_to(&mut self, shot: Shot) {
        self.staging = Some(Staging {
            to: Some(shot),
            ..Staging::resting_on(shot)
        });
    }

    /// Cuts back to where the player keeps the camera.
    pub fn unstage(&mut self) {
        self.staging = None;
    }

    pub fn staged(&self) -> bool {
        self.staging.is_some_and(|staging| staging.to.is_some())
    }

    /// Puts the camera at `yaw`, `pitch` and `zoom` at once, at rest there, as a shot frames it.
    pub fn put(&mut self, yaw: Degrees, pitch: Degrees, zoom: Zoom) {
        self.yaw = yaw.radians();
        self.wanted_yaw = self.yaw;
        self.pitch = pitch.radians();
        self.wanted_pitch = self.pitch;
        self.zoom = zoom;
        self.distance = zoom.distance(&self.framing.zooms);
    }

    pub fn turn(&mut self, by: Degrees) {
        self.wanted_yaw = Radians(self.wanted_yaw.0 + by.radians().0);
    }

    pub fn face(&mut self, bearing: Radians) {
        let turn = (bearing.0 - self.wanted_yaw.0 + PI).rem_euclid(TAU) - PI;
        self.wanted_yaw = Radians(self.wanted_yaw.0 + turn);
    }

    /// Tilts the camera `by` degrees further down, or up toward the horizon when negative, within
    /// its limits.
    pub fn tilt(&mut self, by: Degrees) {
        self.wanted_pitch = Radians((self.wanted_pitch.0 + by.radians().0).clamp(
            self.framing.lowest_pitch.radians().0,
            self.framing.highest_pitch.radians().0,
        ));
    }

    pub fn home(&mut self) {
        self.wanted_yaw = Radians(0.0);
        self.wanted_pitch = self.framing.pitch.radians();
        self.zoom = Zoom::default();
    }

    pub fn zoom_in(&mut self) {
        self.zoom = self.zoom.closer();
    }

    pub fn zoom_out(&mut self) {
        self.zoom = self.zoom.wider();
    }

    pub fn yaw(&self) -> Radians {
        self.staging.map_or(self.yaw, |staging| staging.at().yaw())
    }

    /// How far down the camera looks: as it is tilted, and no less than the ground lets it.
    pub fn pitch(&self) -> Radians {
        self.staging
            .map_or(self.orbit().pitch, |staging| staging.at().pitch())
    }

    pub fn zoom(&self) -> Zoom {
        self.zoom
    }

    /// Whether the camera has come to rest where it was last asked to go.
    pub fn settled(&self) -> bool {
        self.yaw == self.wanted_yaw
            && self.pitch == self.wanted_pitch
            && self.distance == self.zoom.distance(&self.framing.zooms)
            && self
                .staging
                .is_none_or(|staging| staging.to.is_some() && staging.arrived())
    }

    /// Whether the camera rests where going home puts it.
    pub fn at_home(&self) -> bool {
        self.settled()
            && self.staging.is_none()
            && self.yaw == Radians(0.0)
            && self.pitch == self.framing.pitch.radians()
            && self.zoom == Zoom::default()
    }

    pub fn eye(&self) -> Vec3 {
        self.shot().eye
    }

    pub fn transform(&self) -> Transform {
        self.shot().transform()
    }

    fn shot(&self) -> Shot {
        self.staging
            .map_or_else(|| self.kept(), |staging| staging.at())
    }

    /// The shot the camera comes to rest on once it has glided there: the one it is staged on,
    /// or where the player keeps it.
    pub fn resting(&self) -> Shot {
        self.staging
            .and_then(|staging| staging.to)
            .unwrap_or_else(|| self.kept())
    }

    /// Where the one the camera follows stands to be looked at, whatever shot it is on.
    pub fn followed(&self) -> Vec3 {
        self.target
    }

    /// Where the player keeps the camera, whatever shot it is on.
    pub fn kept(&self) -> Shot {
        let orbit = self.orbit();
        Shot {
            eye: orbit.eye(),
            target: orbit.target,
        }
    }

    /// Where the camera stands: tilted as far down as asked, and no less than the ground lets it.
    fn orbit(&self) -> Orbit {
        Orbit {
            pitch: Radians(self.pitch.0.max(self.floor.0)),
            ..self.asked()
        }
    }

    /// Where the camera would stand were the ground never in its way.
    fn asked(&self) -> Orbit {
        Orbit {
            target: self.target,
            yaw: self.yaw,
            pitch: self.pitch,
            distance: self.distance,
        }
    }

    /// Keeps the camera's line of sight over the ground of `heights`, `dt` on. The least tilt
    /// the ground lets it have eases toward the one that clears the ground by
    /// [`EYE_CLEARANCE`], both ways, so the camera glides over ground that rises and falls under
    /// it; and is at once no less than the one that keeps the nearest it draws over the ground,
    /// so it never shows the ground from under it.
    pub fn stand_over(
        &mut self,
        heights: HeightReads<'_>,
        origin: &RenderOrigin,
        dt: Seconds,
        preferences: &CameraPreferences,
    ) {
        let asked = self.asked();
        let rest = asked.least_pitch_over(heights, origin, EYE_CLEARANCE).0;
        let nearest = Meters(self.nearest_drawn().0.min(EYE_CLEARANCE.0));
        let least = asked.least_pitch_over(heights, origin, nearest).0;
        let eased = caught(dt, preferences.turn_ease.unwrap_or(self.framing.turn_ease));
        self.floor = Radians(approach(self.floor.0, rest, eased, SIGHT_ANGLE.0).max(least));
    }

    /// How far under the eye the nearest it draws can lie: the lower edge of its near plane,
    /// when it looks down just far enough for that edge to hang straight under it.
    fn nearest_drawn(&self) -> Meters {
        Meters(NEAR_PLANE.0 / f64::from((self.framing.fov.radians().0 / 2.0).cos()))
    }

    pub fn view(&self, viewport: Vec2) -> View {
        View::new(self.transform(), viewport, self.framing.fov)
    }

    /// Moves the camera `dt` further toward where it was last asked to go, alike at any frame rate.
    pub fn ease(&mut self, dt: Seconds, preferences: &CameraPreferences) {
        let turned = caught(dt, preferences.turn_ease.unwrap_or(self.framing.turn_ease));
        self.yaw = Radians(approach(
            self.yaw.0,
            self.wanted_yaw.0,
            turned,
            REST_ANGLE.0,
        ));
        self.pitch = Radians(approach(
            self.pitch.0,
            self.wanted_pitch.0,
            turned,
            REST_ANGLE.0,
        ));
        let zoomed = caught(dt, self.framing.zoom_ease);
        let wanted = self.zoom.distance(&self.framing.zooms);
        self.distance = Meters(f64::from(approach(
            self.distance.0 as f32,
            wanted.0 as f32,
            zoomed,
            REST_DISTANCE.0 as f32,
        )));
        self.glide(dt);
    }

    fn glide(&mut self, dt: Seconds) {
        let kept = self.kept();
        let Some(staging) = &mut self.staging else {
            return;
        };
        staging.head_for(staging.to.unwrap_or(kept));
        staging.step(self.framing.shot_ease, dt);
        if staging.to.is_none() && staging.arrived() {
            self.staging = None;
        }
    }
}

/// `from` moved `dt` further toward `to` as a critically damped spring would carry it, `speed`
/// kept from step to step: gently off, and gently to rest, about `ease` behind a goal that moves,
/// alike at any frame rate.
fn damped(from: Vec3, to: Vec3, speed: &mut Vec3, ease: Seconds, dt: Seconds) -> Vec3 {
    if ease.0 <= 0.0 {
        *speed = Vec3::ZERO;
        return to;
    }
    let stiffness = 2.0 / ease.0;
    let step = stiffness * dt.0;
    let decay = 1.0 / (1.0 + step + 0.48 * step * step + 0.235 * step * step * step);
    let off = from - to;
    let carried = (*speed + off * stiffness) * dt.0;
    *speed = (*speed - carried * stiffness) * decay;
    to + (off + carried) * decay
}

/// How much of what is left an ease of `ease` closes over `dt`: the same over one long frame as
/// over many short ones.
fn caught(dt: Seconds, ease: Seconds) -> f32 {
    if ease.0 > 0.0 {
        1.0 - (-dt.0 / ease.0).exp()
    } else {
        1.0
    }
}

/// `from` moved `caught` of the way to `to`, or onto it once within `rest`.
fn approach(from: f32, to: f32, caught: f32, rest: f32) -> f32 {
    let moved = from + (to - from) * caught;
    if (to - moved).abs() < rest { to } else { moved }
}

/// What a view's lens makes of things by how far off the eye they lie, whichever way it looks:
/// its viewport's height and its field of view, and nothing of where it stands or turns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    pixels_at_a_meter: f32,
}

impl Lens {
    /// The lens of a viewport `height` pixels tall taking in `fov` of the world top to bottom.
    pub fn new(height: f32, fov: Degrees) -> Lens {
        Lens {
            pixels_at_a_meter: height / 2.0 / (fov.radians().0 / 2.0).tan(),
        }
    }

    /// How many pixels a metre spans `distance` off the eye, across the view.
    pub fn pixels_per_meter(&self, distance: Meters) -> f32 {
        self.pixels_at_a_meter / distance.0.max(NEAR_PLANE.0) as f32
    }

    /// How far off the eye a thing `extent` across still spans enough pixels to be drawn.
    pub fn shown_within(&self, extent: Meters) -> Meters {
        Meters(extent.0 * f64::from(self.pixels_at_a_meter / FEWEST_PIXELS))
    }
}

/// A camera's projection of the world onto a viewport, as the renderer and everything that places
/// points in the window share it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    world_from_view: GlobalTransform,
    clip_from_view: Mat4,
    clip_from_world: Mat4,
    viewport: Vec2,
}

impl View {
    pub fn new(camera: Transform, viewport: Vec2, fov: Degrees) -> View {
        let aspect = viewport.x / viewport.y.max(1.0);
        let clip_from_view = bevy::math::proj::perspective_infinite_reverse(
            fov.radians().0,
            aspect,
            NEAR_PLANE.0 as f32,
        );
        let clip_from_world = clip_from_view * camera.to_matrix().inverse();
        View {
            world_from_view: GlobalTransform::from(camera),
            clip_from_view,
            clip_from_world,
            viewport,
        }
    }

    /// The view opened `by` times as wide and as high round the same line of sight.
    pub fn opened(mut self, by: f32) -> View {
        self.clip_from_view.x_axis.x /= by;
        self.clip_from_view.y_axis.y /= by;
        self.clip_from_world = self.clip_from_view * self.world_from_view.to_matrix().inverse();
        self
    }

    /// Whether any of the box of the world from `min` to `max` may show in the view.
    pub fn may_see(&self, min: Vec3, max: Vec3) -> bool {
        Frustum(ViewFrustum::from_clip_from_world(&self.clip_from_world)).intersects_obb(
            &Aabb::from_min_max(min, max),
            &bevy::math::Affine3A::IDENTITY,
            true,
            false,
        )
    }

    pub fn viewport(&self) -> Vec2 {
        self.viewport
    }

    pub fn eye(&self) -> Vec3 {
        self.world_from_view.translation()
    }

    /// The farthest from `from` the view takes in of ground no lower than `lowest`; none while it
    /// takes in the sky over the horizon.
    pub fn ground_reach(
        &self,
        origin: &RenderOrigin,
        from: Pos<Meters>,
        lowest: Meters,
    ) -> Option<Meters> {
        let corners = [
            Vec2::ZERO,
            Vec2::new(self.viewport.x, 0.0),
            Vec2::new(0.0, self.viewport.y),
            self.viewport,
        ];
        corners
            .into_iter()
            .try_fold(Meters(0.0), |farthest, corner| {
                let ray = self.ray(corner);
                if ray.direction.y >= 0.0 {
                    return None;
                }
                let along = (lowest.0 as f32 - ray.origin.y) / ray.direction.y;
                let lands = origin.ground_pos(ray.origin + *ray.direction * along.max(0.0));
                Some(Meters(farthest.0.max((lands - from).length())))
            })
    }

    /// How many pixels of the viewport a metre spans `distance` off the eye, across the view.
    pub fn pixels_per_meter(&self, distance: Meters) -> f32 {
        self.lens().pixels_per_meter(distance)
    }

    /// What the view's lens makes of things by how far off the eye they lie.
    pub fn lens(&self) -> Lens {
        Lens {
            pixels_at_a_meter: self.viewport.y / 2.0 * self.clip_from_view.y_axis.y,
        }
    }

    pub fn view_proj(&self) -> Mat4 {
        self.clip_from_world
    }

    /// The ray from the eye through a point of the viewport, in window pixels from its top left.
    pub fn ray(&self, window: Vec2) -> Ray3d {
        let ndc = (window / self.viewport * 2.0 - Vec2::ONE) * Vec2::new(1.0, -1.0);
        let view_from_clip = self.clip_from_view.inverse();
        let near = view_from_clip.project_point3(ndc.extend(1.0));
        let far = view_from_clip.project_point3(ndc.extend(f32::EPSILON));
        let origin = self.world_from_view.transform_point(near);
        let direction = self.world_from_view.affine().transform_vector3(far - near);
        Ray3d::new(origin, Dir3::new(direction).unwrap_or(Dir3::NEG_Y))
    }

    /// Where a point of the world shows in the viewport, none behind the eye.
    pub fn project(&self, world: Vec3) -> Option<Vec2> {
        let clip = self.clip_from_world * world.extend(1.0);
        if clip.w <= 0.0 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        Some(Vec2::new(
            (ndc.x + 1.0) / 2.0 * self.viewport.x,
            (1.0 - ndc.y) / 2.0 * self.viewport.y,
        ))
    }
}

/// The ground on view: the shown area's heights and how far it reaches, for everything that stands
/// on the ground or points at it.
#[derive(Resource, Clone)]
pub struct GroundHeights {
    pub heights: Heightfield,
    pub liquid: LiquidSurface,
    /// What stands over the ground for bodies to stand on.
    pub stood: StoodOn,
    pub bounds: Rect<Meters>,
}

/// What of the storeys over the ground the picture shows: all that lies open to the sky, and of
/// the building the viewer stands inside, the storeys up to the one the viewer is on. What lies
/// over that in the building is lifted off, and no other building is seen into.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct ShownStoreys {
    pub inside: Option<SeenInside>,
}

/// The building a viewer stands inside, as far as the picture shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeenInside {
    /// Its place among the buildings of its area.
    pub building: u32,
    /// The storey the viewer is on.
    pub storey: Storey,
    /// The box round its rooms.
    pub rooms: TurnedBox,
    /// How high the ceiling over the viewer lies: all of the building over it is lifted off.
    pub ceiling: Meters,
}

impl ShownStoreys {
    /// Whether the picture shows `floor`, a floor over the ground: one open to the sky unless
    /// it lies over the viewer in the building they stand in, and one inside a building only in
    /// that building, no higher than the viewer.
    pub fn shows(&self, floor: &UpperFloor) -> bool {
        match (floor.under, self.inside) {
            (Some(building), Some(inside)) => {
                building == inside.building && floor.storey <= inside.storey
            }
            (Some(_), None) => false,
            (None, Some(inside)) => {
                floor.storey <= inside.storey
                    || !floor
                        .outline
                        .first()
                        .is_some_and(|at| inside.rooms.holds(*at))
            }
            (None, None) => true,
        }
    }

    /// Whether the picture shows what stands on `storey` at `at`, reaching `girth` round: all
    /// that stands on the ground's storey, and on a storey over it what the floor it stands on
    /// is shown with, or what reaches out over a floor that is, as a body in a doorway does over
    /// the floor outside it.
    pub fn shows_on(
        &self,
        stood: &StoodOn,
        at: Pos<Meters>,
        storey: Storey,
        girth: Meters,
    ) -> bool {
        let shown = |at: Pos<Meters>| stood.floor_round(at, storey).map(|floor| self.shows(floor));
        let reaching = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)]
            .map(|(east, south)| Pos::new(at.x + east * girth.0, at.y + south * girth.0));
        storey.is_ground()
            || shown(at) != Some(false)
            || reaching.into_iter().any(|at| shown(at) == Some(true))
    }

    /// The part of a building the viewer stands in, none for one under the open sky.
    pub fn housed(&self) -> Housed {
        self.inside.map_or(Housed::NOWHERE, |inside| {
            Housed::on(inside.building, inside.storey.0)
        })
    }
}

impl GroundHeights {
    /// How high what stands at `at` stands: on the ground, on a deck laid over it, or on a
    /// liquid walked on as ground is where one lies over it.
    pub fn height_at(&self, at: Pos<Meters>) -> Meters {
        self.stood
            .stood_at(self.heights.at_hand(), self.liquid.at_hand(), at)
    }

    /// How high what a body on `storey` stands on at `at` lies: the ground's storey as
    /// [`GroundHeights::height_at`] tells it, a floor of a storey over it, or the rise of a
    /// climb between two.
    pub fn height_on(&self, at: Pos<Meters>, storey: Storey) -> Meters {
        self.stood
            .height_on(self.heights.at_hand(), self.liquid.at_hand(), at, storey)
    }

    /// How high what lies open to the sky at `at` stands: the liquid where it covers the ground.
    pub fn surface_at(&self, at: Pos<Meters>) -> Meters {
        let ground = self.heights.at_hand().height_at(at);
        Meters(ground.0.max(self.liquid.at_hand().height_at(at).0))
    }

    /// Where the ray, told from `origin`, meets what is stood on within `reach`, if it does
    /// there, and the storey that is: the first floor over the ground it comes down onto that
    /// `shown` tells is in the picture, else the ground.
    pub fn hit(
        &self,
        origin: &RenderOrigin,
        ray: Ray3d,
        reach: PointerReach,
        shown: &ShownStoreys,
    ) -> Option<(Pos<Meters>, Storey)> {
        let ray = origin.ray(ray);
        let span = reach.along(ray, over(self.bounds, ray));
        let (heights, liquid) = (self.heights.at_hand(), self.liquid.at_hand());
        let ground = reach_along(heights, ray, span, f64::INFINITY)?;
        // A liquid walked on is ground to whoever points at it: the ray stops on it.
        let walked = self.stood.walks_liquid().then_some(()).and_then(|()| {
            let along = reach_along(liquid, ray, span, f64::INFINITY)?;
            let at = ray.landing(along);
            let stood = self.stood.under_decks(heights, liquid, at);
            (along < ground && stood > heights.height_at(at)).then_some(along)
        });
        let under = walked.unwrap_or(ground);
        // And so is a deck, which the ray stops on before anything under it.
        let deck = self
            .stood
            .deck_under(ray.origin, ray.direction, (span.0, under.min(span.1)));
        let under = deck.unwrap_or(under);
        let floor = self.stood.floor_under(
            ray.origin,
            ray.direction,
            (span.0, under.min(span.1)),
            |floor| shown.shows(floor),
        );
        Some(match floor {
            Some((along, storey)) => (ray.landing(along), storey),
            None => (ray.landing(under), Storey::GROUND),
        })
    }

    /// Where the ray meets what lies open to the sky within `reach`, if it does there: the
    /// liquid where it covers the ground it would have met.
    pub fn surface_hit(
        &self,
        origin: &RenderOrigin,
        ray: Ray3d,
        reach: PointerReach,
    ) -> Option<Pos<Meters>> {
        let ray = origin.ray(ray);
        let span = reach.along(ray, over(self.bounds, ray));
        let ground = reach_along(self.heights.at_hand(), ray, span, f64::INFINITY)?;
        let along = reach_along(self.liquid.at_hand(), ray, span, f64::INFINITY)
            .map_or(ground, |liquid| liquid.min(ground));
        Some(ray.landing(along))
    }
}

/// Where pointing at the ground can do anything: no farther than `reach` across the ground from
/// `round`. The game says it, from how far its player's character may act; a ray is met with
/// the ground only there, so what pointing asks of the ground lies near the character, however
/// far the camera sees.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct PointerReach {
    pub round: Pos<Meters>,
    pub reach: Meters,
}

impl PointerReach {
    /// The part of `span` along `ray` in which it runs within the reach. A ray that never does
    /// ends before it begins.
    fn along(self, ray: WorldRay, (from, to): (f64, f64)) -> (f64, f64) {
        let off = DVec2::new(ray.origin.x - self.round.x, ray.origin.z - self.round.y);
        let heading = DVec2::new(ray.direction.x, ray.direction.z);
        let (across, toward) = (heading.length_squared(), off.dot(heading));
        let outside = off.length_squared() - self.reach.0 * self.reach.0;
        if across == 0.0 {
            return if outside <= 0.0 {
                (from, to)
            } else {
                (from, f64::NEG_INFINITY)
            };
        }
        let within = toward * toward - across * outside;
        if within < 0.0 {
            return (from, f64::NEG_INFINITY);
        }
        let half = within.sqrt();
        (
            from.max((-toward - half) / across),
            to.min((-toward + half) / across),
        )
    }
}

/// The ground point a ray lands on: where it first comes down to the ground within `bounds`,
/// however far along it that is.
pub fn ground_hit(
    heights: HeightReads<'_>,
    bounds: Rect<Meters>,
    ray: WorldRay,
) -> Option<Pos<Meters>> {
    let along = reach_along(heights, ray, over(bounds, ray), f64::INFINITY)?;
    Some(ray.landing(along))
}

/// [`ground_hit`] on the ground as `lens` tells it from the ray's origin: read no finer along
/// the ray than a pixel of the lens takes in there, so a point picked from far off reads the
/// ground its view draws rather than making the finest ground under it.
pub fn ground_hit_through(
    heights: HeightReads<'_>,
    bounds: Rect<Meters>,
    ray: WorldRay,
    lens: Lens,
) -> Option<Pos<Meters>> {
    let told = f64::from(lens.pixels_per_meter(Meters(1.0)));
    let along = reach_along(heights, ray, over(bounds, ray), told)?;
    Some(ray.landing(along))
}

/// How far along a ray it first comes down to `heights` within `span` of it, read no finer than
/// where a metre across is `told` wide.
fn reach_along<T: Level>(
    heights: GroundReads<'_, T>,
    ray: WorldRay,
    span: (f64, f64),
    told: f64,
) -> Option<f64> {
    let span = among_heights(heights, ray, span);
    heights.first_under_as_told(ray.origin, ray.direction, span, told)
}

/// From where to where along a ray it runs over `bounds`. A ray that never does ends before it
/// begins.
fn over(bounds: Rect<Meters>, ray: WorldRay) -> (f64, f64) {
    let (origin, direction) = (ray.origin, ray.direction);
    let span = (0.0, f64::INFINITY);
    let span = between(span, bounds.min_x(), bounds.max_x(), origin.x, direction.x);
    between(span, bounds.min_y(), bounds.max_y(), origin.z, direction.z)
}

/// The part of `span` along a ray in which it runs no higher than the highest ground, nor,
/// heading down, lower than the lowest.
fn among_heights<T: Level>(
    heights: GroundReads<'_, T>,
    ray: WorldRay,
    span: (f64, f64),
) -> (f64, f64) {
    let (origin, direction) = (ray.origin, ray.direction);
    let relief = heights.grid().relief();
    let (from, mut to) = between(
        span,
        f64::NEG_INFINITY,
        relief.highest.0,
        origin.y,
        direction.y,
    );
    if direction.y < 0.0 {
        to = to.min((relief.lowest.0 - origin.y) / direction.y);
    }
    (from, to)
}

/// The part of `span` along a ray in which what starts at `start` and moves `heading` a unit
/// along it lies between `low` and `high`.
fn between((from, to): (f64, f64), low: f64, high: f64, start: f64, heading: f64) -> (f64, f64) {
    if heading == 0.0 {
        return if (low..=high).contains(&start) {
            (from, to)
        } else {
            (from, f64::NEG_INFINITY)
        };
    }
    let (a, b) = ((low - start) / heading, (high - start) / heading);
    (from.max(a.min(b)), to.min(a.max(b)))
}

/// The turn that points a model's front, +Z as its glTF is authored, the way a `facing` on the
/// ground heads.
pub fn facing_rotation(facing: Radians) -> Quat {
    Quat::from_rotation_y(std::f32::consts::FRAC_PI_2 - facing.0)
}

/// The facing a thing turned by `rotation` about the vertical shows: `facing_rotation` undone.
pub fn facing_of(rotation: Quat) -> Radians {
    let (yaw, _, _) = rotation.to_euler(EulerRot::YXZ);
    Radians(std::f32::consts::FRAC_PI_2 - yaw)
}

pub fn ground_height(world: &World, at: Pos<Meters>) -> Meters {
    world
        .get_resource::<GroundHeights>()
        .map_or(Meters(0.0), |ground| ground.height_at(at))
}

/// Whether the picture shows what stands on `storey` at `at`, reaching `girth` round.
pub fn shows_on(world: &World, at: Pos<Meters>, storey: Storey, girth: Meters) -> bool {
    let (Some(ground), Some(shown)) = (
        world.get_resource::<GroundHeights>(),
        world.get_resource::<ShownStoreys>(),
    ) else {
        return true;
    };
    shown.shows_on(&ground.stood, at, storey, girth)
}

/// How high what a body on `storey` stands on at `at` lies.
pub fn stood_height(world: &World, at: Pos<Meters>, storey: Storey) -> Meters {
    world
        .get_resource::<GroundHeights>()
        .map_or(Meters(0.0), |ground| ground.height_on(at, storey))
}

/// How high what lies open to the sky at `at` stands: the ground, or the liquid over it.
pub fn surface_height(world: &World, at: Pos<Meters>) -> Meters {
    world
        .get_resource::<GroundHeights>()
        .map_or(Meters(0.0), |ground| ground.surface_at(at))
}

/// The size of the primary window, in logical pixels.
pub fn window_size(world: &mut World) -> Option<Vec2> {
    let window = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .single(world)
        .ok()?;
    Some(Vec2::new(window.width(), window.height()))
}

/// The largest room of a window of `size` that none of `covered` stands in: above them all, below
/// them all, or to their left or right.
pub fn free_room(size: Vec2, covered: &[ui::egui::Rect]) -> ui::egui::Rect {
    use ui::egui::{Pos2, Rect};
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(size.x, size.y));
    if covered.is_empty() {
        return whole;
    }
    let least = |edge: fn(&Rect) -> f32| covered.iter().map(edge).fold(f32::INFINITY, f32::min);
    let most = |edge: fn(&Rect) -> f32| covered.iter().map(edge).fold(f32::NEG_INFINITY, f32::max);
    [
        Rect::from_min_max(whole.min, Pos2::new(whole.max.x, least(Rect::top))),
        Rect::from_min_max(Pos2::new(whole.min.x, most(Rect::bottom)), whole.max),
        Rect::from_min_max(whole.min, Pos2::new(least(Rect::left), whole.max.y)),
        Rect::from_min_max(Pos2::new(most(Rect::right), whole.min.y), whole.max),
    ]
    .into_iter()
    .map(|room| room.intersect(whole))
    .filter(|room| room.is_positive())
    .max_by(|a, b| a.area().total_cmp(&b.area()))
    .unwrap_or(Rect::NOTHING)
}

/// The camera's view through the primary window.
pub fn view_of(world: &mut World) -> Option<View> {
    let viewport = window_size(world)?;
    Some(world.get_resource::<CameraRig>()?.view(viewport))
}

/// The ray through the pointer, while it is over the world rather than the interface.
pub fn cursor_ray(world: &mut World) -> Option<Ray3d> {
    if gui::pointer_claimed(world) {
        return None;
    }
    let cursor = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .single(world)
        .ok()?
        .cursor_position()?;
    Some(view_of(world)?.ray(cursor))
}

/// The ground under the pointer.
pub fn cursor_ground(world: &mut World) -> Option<Pos<Meters>> {
    super::pointed(world)?.ground
}

/// Where a point `height` above the ground at `at` shows in the window.
pub fn window_point(world: &mut World, at: Pos<Meters>, height: Meters) -> Option<Vec2> {
    let view = view_of(world)?;
    window_point_through(world, &view, at, height)
}

/// Where a point `height` above the ground at `at` shows in the window `view` looks through:
/// for the many points of one frame, which share the view.
pub fn window_point_through(
    world: &World,
    view: &View,
    at: Pos<Meters>,
    height: Meters,
) -> Option<Vec2> {
    let ground = ground_height(world, at);
    let point = world
        .resource::<RenderOrigin>()
        .world_point(at, ground + height);
    view.project(point)
}

pub(super) fn ease(
    time: Res<Time>,
    preferences: Res<CameraPreferences>,
    rig: Option<ResMut<CameraRig>>,
) {
    if let Some(mut rig) = rig
        && !rig.settled()
    {
        rig.ease(Seconds(time.delta_secs()), &preferences);
    }
}

pub(super) fn stand_over_ground(
    time: Res<Time>,
    preferences: Res<CameraPreferences>,
    ground: Option<Res<GroundHeights>>,
    origin: Res<RenderOrigin>,
    rig: Option<ResMut<CameraRig>>,
) {
    if let (Some(mut rig), Some(ground)) = (rig, ground) {
        let mut standing = *rig;
        standing.stand_over(
            ground.heights.at_hand(),
            &origin,
            Seconds(time.delta_secs()),
            &preferences,
        );
        if standing != *rig {
            *rig = standing;
        }
    }
}

/// The world camera as the rig places it: where it stands, and what it looks at once aimed.
/// How far the camera is thrown off where its rig places it this frame, as what shakes it says:
/// whatever does, sets it each frame before the camera is placed.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraShake(pub Vec3);

type PlacedCamera = (
    Entity,
    &'static mut Transform,
    &'static mut Projection,
    Option<&'static mut CameraFocus>,
);

pub(super) fn place(
    rig: Option<Res<CameraRig>>,
    shake: Res<CameraShake>,
    preferences: Res<CameraPreferences>,
    mut camera: Query<PlacedCamera, With<WorldCamera>>,
    mut commands: Commands,
) {
    if let Some(rig) = rig
        && let Ok((camera, mut transform, mut projection, focus)) = camera.single_mut()
    {
        *transform = rig.transform();
        let fov = rig.framing().fov.radians().0;
        if let Projection::Perspective(lens) = &mut *projection
            && lens.fov != fov
        {
            lens.fov = fov;
        }
        if !preferences.steady {
            transform.translation += shake.0;
        }
        match focus {
            Some(mut focus) => focus.0 = rig.target(),
            None => {
                commands.entity(camera).insert(CameraFocus(rig.target()));
            }
        }
    }
}

/// Keeps where the rig looks and where it stages its shots on the same ground as the views'
/// origin moves under them.
pub(super) fn keep_rig_over_origin(
    mut moved: MessageReader<OriginMoved>,
    rig: Option<ResMut<CameraRig>>,
) {
    let Some(mut rig) = rig else {
        moved.clear();
        return;
    };
    for OriginMoved(by) in moved.read() {
        let by = Vec3::new(by.x, 0.0, by.y);
        rig.target -= by;
        if let Some(staging) = &mut rig.staging {
            staging.shift(by);
        }
    }
}
