use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::app::{PluginsState, Propagate};
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::shader::Shader;
use bevy::window::ExitCondition;
use bevy_egui::EguiUserTextures;
use engine::core::content::Content;
use engine::core::geometry::{PlacedShape, Shape};
use engine::core::ground::{GroundSize, Heightfield, LiquidSurface, SAMPLES_PER_METER};
use engine::core::jobs::Handoff;
use engine::core::math::Pos;
use engine::core::os::Profile;
use engine::core::render::GroundHeights;
use engine::core::render::sample::FrameSamplingPlugin;
use engine::core::render::world::WorldScenePlugin;
use engine::core::render::world::gpu::draw::{GROUND_LIT_SHADER, ground_lit_shader};
use engine::core::stage::StagePlugin;
use engine::core::stage::still::{self, StillFrame, TakenStill};
use engine::core::time::{ServerClock, UnixMillis};
use engine::core::units::{Meters, Radians, Seconds, Storey};
use engine::core::vfx::render::{DrawnOver, SiteExtent, VfxRenderPlugin};
use engine::core::vfx::standing::StandingVfx;
use engine::core::vfx::{Stage, VfxDef, VfxId, VfxInstance, VfxParams, VfxPart, VfxPlay, VfxSite};
use engine::systems::area::stages;
use serde_json::json;
use testkit::{Game, HEIGHTS, path};

use crate::gpu::{self, Gpu};

/// The colour each still's block is painted in, as the game writes colours.
const PAINTS: [[u8; 3]; 3] = [[200, 60, 40], [230, 200, 160], [40, 60, 120]];

/// Stills asked for together are taken together, within a few frames of each other, each on a
/// layer of its own that shows its subject alone. A still shows its subject in the colour it is
/// painted in, lit from one side: a face turned toward the eye is neither washed toward white nor
/// greyed. Round the subject the picture is clear, with nothing of the subject's light spilled on
/// it, and the subject's edge blends into the clear ground without a dark rim.
#[test]
#[ignore = "needs a graphics card"]
fn stills_asked_together_show_their_subjects_in_their_own_colours_on_clear_ground() {
    let gpu = gpu::exclusive();
    let profile = tempfile::tempdir().expect("a scratch profile");
    let mut app = studio(&gpu, profile.path());
    let frame = StillFrame {
        center: Vec3::ZERO,
        side: 2.0,
    };
    let stills: Vec<Entity> = PAINTS
        .iter()
        .map(|paint| {
            let world = app.world_mut();
            let still = still::stand(world, frame);
            let mesh = world
                .resource_mut::<Assets<Mesh>>()
                .add(Cuboid::from_length(1.0));
            let material = world
                .resource_mut::<Assets<StandardMaterial>>()
                .add(StandardMaterial {
                    base_color: Color::srgb_u8(paint[0], paint[1], paint[2]),
                    perceptual_roughness: 1.0,
                    reflectance: 0.0,
                    ..default()
                });
            world.spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::default(),
                ChildOf(still),
            ));
            still
        })
        .collect();

    let taken = take_all(&mut app, &stills);
    let after = taken.iter().map(|(frames, _)| *frames);
    let (first, last) = (after.clone().min(), after.max());
    assert!(
        last <= first.map(|first| first + 2),
        "the stills are taken together: the first after {first:?} frames, the last after {last:?}"
    );

    for ((_, picture), paint) in taken.iter().zip(PAINTS) {
        let pixels = read(&mut app, picture);
        let at = |x: u32, y: u32| pixels[(y * still::SIDE + x) as usize];
        let middle = still::SIDE / 2;
        let lit = linear(at(middle, middle));
        let painted = linear([paint[0], paint[1], paint[2], 255]);
        let shares: Vec<f32> = (0..3).map(|c| lit[c] / painted[c]).collect();
        assert!(
            shares.iter().all(|share| (0.5..=1.05).contains(share)),
            "a block painted {paint:?} shows its colour, lit from one side: {:?}",
            at(middle, middle)
        );
        assert!(
            shares.iter().fold(0.0f32, |most, share| most.max(*share))
                - shares
                    .iter()
                    .fold(f32::MAX, |least, share| least.min(*share))
                < 0.1,
            "evenly in each channel, neither washed toward white nor greyed: {shares:?}"
        );
        let corner = at(1, 1);
        assert_eq!(
            corner,
            [0, 0, 0, 0],
            "the ground round a block painted {paint:?} is clear, with no light spilled on it"
        );
        let row: Vec<[u8; 4]> = (0..still::SIDE).map(|x| at(x, middle)).collect();
        for pixel in row.iter().filter(|pixel| pixel[3] > 0 && pixel[3] < 255) {
            let shown = linear(*pixel);
            let coverage = f32::from(pixel[3]) / 255.0;
            let unblended: Vec<f32> = (0..3).map(|c| shown[c] / coverage).collect();
            assert!(
                (0..3).all(|c| unblended[c] >= lit[c] * 0.6),
                "the edge of a block painted {paint:?} blends into the ground without a dark \
                 rim: {pixel:?} against {:?}",
                at(middle, middle)
            );
        }
    }
}

/// An effect's layer that lies on the ground is drawn on the ground of the view that shows it: of
/// two views in one world, each over a ground of its own, both show the layer on theirs, whether
/// the effect plays there by itself or a thing that stands in the view always shows it.
#[test]
#[ignore = "needs a graphics card"]
fn an_effects_ground_layer_lies_on_the_ground_of_the_view_that_shows_it() {
    let gpu = gpu::exclusive();
    let profile = tempfile::tempdir().expect("a scratch profile");
    let mut app = studio(&gpu, profile.path());
    play_on(&mut app, laid_on_the_ground(&["red"]));

    let world = app.world_mut();
    let stills = [
        aimed_at(world, 0.0),
        aimed_at(world, 6.0),
        shown_by_a_thing(world, 3.0),
        shown_by_a_thing(world, 9.0),
    ];
    for _ in 0..10 {
        app.update();
    }

    let shown: Vec<[u8; 4]> = take_all(&mut app, &stills)
        .iter()
        .map(|(_, picture)| middle_of(&read(&mut app, picture)))
        .collect();
    assert!(
        shown
            .iter()
            .all(|shown| shown[0] > 100 && shown[1] < 40 && shown[2] < 40),
        "the red layer lies on each view's own ground: {shown:?}"
    );
}

/// An effect that is edited while it plays goes on as it now is: with the layers it now has, each
/// drawn as it now says.
#[test]
#[ignore = "needs a graphics card"]
fn an_effect_edited_while_it_plays_is_drawn_as_it_now_is() {
    let gpu = gpu::exclusive();
    let profile = tempfile::tempdir().expect("a scratch profile");
    let mut app = studio(&gpu, profile.path());
    play_on(&mut app, laid_on_the_ground(&["red"]));
    let still = aimed_at(app.world_mut(), 0.0);
    for _ in 0..10 {
        app.update();
    }

    app.insert_resource(laid_on_the_ground(&["blue", "blue"]));

    let (_, picture) = &take_all(&mut app, &[still])[0];
    let shown = middle_of(&read(&mut app, picture));
    assert!(
        shown[2] > 100 && shown[0] < 40,
        "blue as it now is, where it was red: {shown:?}"
    );
}

/// A game of one effect, `aimed`, which lays a layer over the ground for each of `shaders`.
fn laid_on_the_ground(shaders: &[&str]) -> Content {
    let layer = |shader: &&str| {
        json!({
            "type": "shader",
            "shader": path("shader", shader),
            "on": { "type": "ground", "size": 4.0 },
            "blend": "alpha",
        })
    };
    let layers: Vec<_> = shaders.iter().map(layer).collect();
    let plain =
        |color: &str| format!("fn fx(i: FxIn) -> vec4<f32> {{ return vec4<f32>({color}, 1.0); }}");
    Game::new()
        .bound(&[])
        .shader_of("red", Stage::EFFECT, &plain("1.0, 0.0, 0.0"))
        .shader_of("blue", Stage::EFFECT, &plain("0.0, 0.0, 1.0"))
        .row("effect", "aimed", json!({ "lasts": 1.0, "layers": layers }))
        .load()
}

/// When the effects of a studio begin.
const BEGAN: UnixMillis = UnixMillis(1_000_000);

/// Has `app` play the effects of `content`, its clock running.
fn play_on(app: &mut App, content: Content) {
    let mut clock = ServerClock::default();
    clock.record(BEGAN, Seconds(0.0));
    app.insert_resource(content).insert_resource(clock);
}

fn aimed(world: &World) -> VfxId {
    (world.resource::<Content>())
        .by_path::<VfxDef>(&path("effect", "aimed"))
        .expect("the effect")
}

/// A still of what is `height` high in the middle.
fn still_of(world: &mut World, height: f32) -> Entity {
    still::stand(
        world,
        StillFrame {
            center: Vec3::new(8.0, height, 8.0),
            side: 2.0,
        },
    )
}

/// A still of a thing that always shows the effect `aimed`, on a slope of its own, `height` high
/// in the middle.
fn shown_by_a_thing(world: &mut World, height: f32) -> Entity {
    let play = VfxPlay::of(aimed(world));
    let still = still_of(world, height);
    let ground = rising_from_the_eye(f64::from(height));
    world.entity_mut(still).insert(DrawnOver(Arc::new(ground)));
    world.spawn((
        StandingVfx::playing(vec![play]),
        SiteExtent {
            footprint: Vec2::splat(4.0),
            height: 1.0,
        },
        Transform::from_xyz(8.0, height, 8.0),
        Visibility::default(),
        ChildOf(still),
    ));
    still
}

/// A still of the effect `aimed` playing over a slope of its own, `height` high in the middle.
fn aimed_at(world: &mut World, height: f32) -> Entity {
    let aimed = aimed(world);
    let still = still_of(world, height);
    let Propagate(seen_by) = world
        .get::<Propagate<RenderLayers>>(still)
        .expect("a still has a layer")
        .clone();
    world.spawn((
        VfxInstance {
            vfx: aimed,
            site: VfxSite::Area(PlacedShape {
                at: Pos::new(8.0, 8.0),
                facing: Radians(0.0),
                shape: Shape::Circle {
                    radius: Meters(2.0),
                },
            }),
            part: VfxPart::Whole,
            params: VfxParams::default(),
            dealer: None,
            heading: None,
            started: BEGAN,
            until: None,
            storey: Storey::GROUND,
        },
        DrawnOver(Arc::new(rising_from_the_eye(f64::from(height)))),
        seen_by,
    ));
    still
}

fn middle_of(pixels: &[[u8; 4]]) -> [u8; 4] {
    pixels[(still::SIDE * still::SIDE / 2 + still::SIDE / 2) as usize]
}

/// A slope as high as `height` in its middle, rising away from whoever looks at it from the south.
fn rising_from_the_eye(height: f64) -> GroundHeights {
    let size = GroundSize {
        width: 16,
        height: 16,
    };
    let heights = Heightfield::from_fn(size, HEIGHTS, |_, row| {
        Meters(height + 8.0 - f64::from(row) / f64::from(SAMPLES_PER_METER))
    });
    heights.warm(size.bounds());
    GroundHeights {
        heights,
        liquid: LiquidSurface::dry(size, HEIGHTS),
        stood: Default::default(),
        bounds: size.bounds(),
    }
}

/// Every one of `stills` taken, and after how many frames it was.
fn take_all(app: &mut App, stills: &[Entity]) -> Vec<(u32, TakenStill)> {
    let mut taken: Vec<Option<(u32, TakenStill)>> = vec![None; stills.len()];
    let mut frames = 0u32;
    let deadline = Instant::now() + Duration::from_secs(60);
    while taken.iter().any(Option::is_none) {
        assert!(Instant::now() < deadline, "every still is taken");
        app.update();
        frames += 1;
        for (still, picture) in stills.iter().zip(&mut taken) {
            if picture.is_none() {
                *picture = still::take(app.world_mut(), *still, true).map(|still| (frames, still));
            }
        }
    }
    taken.into_iter().flatten().collect()
}

/// An app that takes stills and draws nothing else.
fn studio(gpu: &Gpu, profile: &std::path::Path) -> App {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .disable::<bevy::winit::WinitPlugin>()
            .disable::<bevy::log::LogPlugin>()
            .set(gpu.renderer()),
    )
    .add_plugins((
        FrameSamplingPlugin,
        WorldScenePlugin,
        VfxRenderPlugin,
        StagePlugin,
    ))
    .init_resource::<EguiUserTextures>()
    .insert_resource(Profile(profile.to_path_buf()))
    .insert_resource(Handoff::NextFrame)
    .insert_resource(testkit::look())
    .init_resource::<Read>()
    .add_observer(|read: On<ReadbackComplete>, mut taken: ResMut<Read>| {
        taken.0.push((read.entity, read.data.clone()));
    });
    let _ = app.world_mut().resource_mut::<Assets<Shader>>().insert(
        GROUND_LIT_SHADER.id(),
        ground_lit_shader(&stages::weather_helpers()),
    );
    while app.plugins_state() != PluginsState::Ready {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    app
}

/// The pixels of a still taken, row by row from the top.
fn read(app: &mut App, picture: &TakenStill) -> Vec<[u8; 4]> {
    let readback = app
        .world_mut()
        .spawn(Readback::texture(picture.image().clone()))
        .id();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        app.update();
        let read = app.world().resource::<Read>();
        if let Some((_, pixels)) = read.0.iter().find(|(entity, _)| *entity == readback) {
            let pixels = pixels.as_chunks::<4>().0.to_vec();
            app.world_mut().despawn(readback);
            return pixels;
        }
        assert!(Instant::now() < deadline, "the still is read back");
    }
}

/// An sRGB pixel's colour as light, in linear terms.
fn linear(pixel: [u8; 4]) -> [f32; 3] {
    let channel = |value: u8| {
        let value = f32::from(value) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    [channel(pixel[0]), channel(pixel[1]), channel(pixel[2])]
}

#[derive(Resource, Default)]
struct Read(Vec<(Entity, Vec<u8>)>);
