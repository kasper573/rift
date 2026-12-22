mod adapter;
pub mod camera;
mod icons;
pub mod origin;
pub mod pick;
pub mod present;
pub mod sample;
pub mod transition;
pub mod video;
pub mod world;

pub use adapter::HardwareAdapterPlugin;
pub use camera::{
    CameraFocus, CameraFraming, CameraPreferences, CameraRig, CameraRigSystems, GroundHeights,
    Orbit, PictureGrade, PointerReach, SeenInside, Shot, ShownStoreys, View, WorldCamera, Zoom,
    Zooms, cursor_ground, cursor_ray, facing_of, facing_rotation, free_room, ground_height,
    shows_on, stood_height, surface_height, view_of, window_point, window_point_through,
    window_size,
};
pub use origin::{RenderOrigin, WorldPlace, WorldRay};
pub use pick::{Pointed, capsule_hit, pointed};

use bevy::prelude::*;
use bevy::render::view::NoIndirectDrawing;
use bevy::sprite_render::Material2dPlugin;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::interpolate::RenderValueSystems;
use crate::core::math::Rng;
use crate::core::units::Seconds;
pub use world::clouds::CloudLook;
pub use world::gpu::clearing::ClearingLook;
pub use world::lights::LightLook;
pub use world::material::SurfaceFinish;
pub use world::sky::SkyLook;

pub struct WorldRenderPlugin;

impl Plugin for WorldRenderPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "present.wesl");
        // Every camera draws each of bevy's meshes directly. Everything that stands in numbers
        // (the ground, what grows on it, the props) is culled and drawn by the engine's own
        // kernels, which leaves bevy a handful of meshes: bodies, the sky, the rain, the marks.
        // Culling those on the GPU into indirect draws costs every view the same passes and
        // bindings however few they are. A camera has to be told so as it is spawned: bevy
        // leaves one that changes its mind later undefined.
        app.register_required_components::<Camera3d, NoIndirectDrawing>();
        if !app.is_plugin_added::<origin::OriginPlugin>() {
            app.add_plugins(origin::OriginPlugin);
        }
        app.add_plugins((
            Material2dPlugin::<present::Present>::default(),
            world::WorldScenePlugin,
        ))
        .init_resource::<Animator>()
        .init_resource::<CameraPreferences>()
        .init_resource::<ShownStoreys>()
        .init_resource::<present::ScreenGrade>()
        .init_resource::<present::AreaGrade>()
        .init_resource::<transition::ActiveTransition>()
        .init_resource::<transition::ScreenTransitionPreference>()
        .init_resource::<icons::ResidentIcons>()
        .configure_sets(
            PreUpdate,
            transition::WorldViewSystems.run_if(not(transition::covering)),
        )
        .configure_sets(
            Update,
            transition::WorldViewSystems
                .run_if(not(transition::covering))
                .after(RenderValueSystems),
        )
        .configure_sets(
            Update,
            transition::WorldPlaceSystems
                .after(RenderValueSystems)
                .before(transition::WorldViewSystems),
        )
        .configure_sets(
            Update,
            CameraRigSystems
                .before(transition::WorldViewSystems)
                .before(transition::WorldPlaceSystems),
        )
        .init_resource::<camera::CameraShake>()
        .add_systems(Startup, present::setup)
        .add_systems(First, take_look.run_if(resource_exists_and_changed::<Look>))
        .add_systems(PreUpdate, camera::keep_rig_over_origin)
        .add_systems(
            Update,
            (
                present::fit,
                icons::keep_icons_resident,
                camera::ease.in_set(CameraRigSystems),
                camera::stand_over_ground
                    .after(CameraRigSystems)
                    .before(transition::WorldPlaceSystems),
            ),
        )
        .add_systems(
            PostUpdate,
            (
                camera::place
                    .before(origin::OriginSystems)
                    .before(bevy::transform::TransformSystems::Propagate),
                present::apply_present.after(bevy::transform::TransformSystems::Propagate),
            ),
        );
    }
}

/// How a game looks: how its camera frames the world, how the picture is finished, the air and
/// clouds over the world and the light they let through, how its surfaces take the light, and
/// how what hides the player clears away.
#[derive(Resource, JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Look {
    pub camera: CameraFraming,
    pub picture: PictureGrade,
    pub sky: SkyLook,
    pub clouds: CloudLook,
    pub light: LightLook,
    pub materials: SurfaceFinish,
    pub clearing: ClearingLook,
    /// How long a thing takes to fade in or out as it comes into the world or leaves it within
    /// a player's sight; at once without it.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Seconds::is_zero")]
    pub presence_fades: Seconds,
}

/// Frames the camera and finishes the world's picture as the game's look says, once it is known
/// and whenever it changes.
fn take_look(world: &mut World) {
    let look = *world.resource::<Look>();
    match world.get_resource_mut::<CameraRig>() {
        Some(mut rig) => rig.reframe(look.camera),
        None => world.insert_resource(CameraRig::new(look.camera)),
    }
    present::take_look(world, &look);
}

/// Picks each turn of a state's clips at random by its own hand, since which clip shows is for
/// the eye alone.
#[derive(Resource)]
pub struct Animator {
    rng: Rng,
}

impl FromWorld for Animator {
    fn from_world(world: &mut World) -> Animator {
        Animator {
            rng: Rng::fork_of(world),
        }
    }
}

/// Where an entity's animation stands: the state it is in, and the turn of the state's clips it
/// is on. It lies on the entity, so whatever takes over the entity's depiction plays on from
/// where it stood.
#[derive(Component, Clone, Copy)]
pub struct AnimationAnchor {
    state: u64,
    turn: ClipTurn,
    since: Seconds,
    played: Seconds,
}

/// Where an entity's animation stood at the frame before, in the state and turn it is in now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Previous {
    Unseen,
    Restarted,
    Continued(Seconds),
}

/// How far into its turn an entity's animation is, and which turn it is on.
pub struct Playhead {
    pub elapsed: Seconds,
    pub previous: Previous,
    pub turn: usize,
}

/// One turn of a state's clips: the clip picked, and how often it plays through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipTurn {
    pub pick: usize,
    pub plays: u32,
}

/// How a state that loops plays on: how long the clip picked plays through once, whether the
/// state begins anywhere in it rather than at its start, and, where the state's clips take turns,
/// the turn that follows the clip picked before, or the first for none.
pub struct Loops<'a> {
    pub length: &'a dyn Fn(usize) -> Seconds,
    pub anywhere: &'a dyn Fn(usize) -> bool,
    pub turns: Option<&'a mut NextTurn<'a>>,
}

/// Picks the turn that follows the clip picked before, or the first for none.
pub type NextTurn<'a> = dyn FnMut(Option<usize>, &mut Rng) -> ClipTurn + 'a;

impl Animator {
    /// Moves the entity's animation on to `time` in `state`, as `loops` has it play on when it
    /// loops: a state that begins anywhere begins a random way into its first turn, so no two
    /// entities move in step.
    pub fn advance(
        world: &mut World,
        entity: Entity,
        state: u64,
        time: Seconds,
        loops: Option<Loops>,
    ) -> Playhead {
        let (mut previous, mut anchor) = match world.get::<AnimationAnchor>(entity).copied() {
            Some(anchor) if anchor.state == state => (Previous::Continued(anchor.played), anchor),
            seen => (
                match seen {
                    Some(_) => Previous::Restarted,
                    None => Previous::Unseen,
                },
                AnimationAnchor {
                    state,
                    turn: ClipTurn { pick: 0, plays: 1 },
                    since: time,
                    played: Seconds(0.0),
                },
            ),
        };
        if let Some(Loops {
            length,
            anywhere,
            mut turns,
        }) = loops
        {
            let rng = &mut world.resource_mut::<Animator>().rng;
            let lasts = |turn: ClipTurn| length(turn.pick) * turn.plays as f32;
            if previous != Previous::Continued(anchor.played) {
                if let Some(next) = turns.as_mut() {
                    anchor.turn = next(None, rng);
                }
                if anywhere(anchor.turn.pick) {
                    anchor.since = time - lasts(anchor.turn) * rng.rand_float();
                }
            }
            if let Some(next) = turns {
                loop {
                    let lasts = lasts(anchor.turn);
                    if lasts.0 <= 0.0 || time - anchor.since < lasts {
                        break;
                    }
                    anchor.since += lasts;
                    anchor.turn = next(Some(anchor.turn.pick), rng);
                    previous = Previous::Restarted;
                }
            }
        }
        let elapsed = time - anchor.since;
        anchor.played = elapsed;
        match world.get_mut::<AnimationAnchor>(entity) {
            Some(mut standing) => *standing = anchor,
            None => {
                world.entity_mut(entity).insert(anchor);
            }
        }
        Playhead {
            elapsed,
            previous,
            turn: anchor.turn.pick,
        }
    }
}
