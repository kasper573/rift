use std::time::{Duration, Instant};

use bevy::app::PluginsState;
use bevy::prelude::*;
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::shader::Shader;
use bevy::window::ExitCondition;
use bevy_egui::EguiUserTextures;
use engine::core::jobs::Handoff;
use engine::core::os::Profile;
use engine::core::render::sample::FrameSamplingPlugin;
use engine::core::render::world::WorldScenePlugin;
use engine::core::render::world::gpu::draw::{GROUND_LIT_SHADER, ground_lit_shader};
use engine::core::stage::StagePlugin;
use engine::core::stage::still::{self, StillFrame, TakenStill};
use engine::core::vfx::render::VfxMaterialsPlugin;
use engine::systems::area::stages;

use crate::gpu::{self, Gpu};

/// The colour each still's block is painted in, as the game writes colours.
const PAINTS: [[u8; 3]; 3] = [[200, 60, 40], [230, 200, 160], [40, 60, 120]];

/// Stills asked for together are taken together, within a few frames of each other, each on a
/// layer of its own that shows its subject alone. A still shows its subject in the colour it is
/// painted in, lit from one side: a face turned toward the eye is neither washed toward white nor
/// greyed. Round the subject the picture is clear, with nothing of the subject's light spilled on
/// it, and the subject's edge blends into the clear ground without a dark rim.
#[test]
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

    let mut taken: Vec<Option<TakenStill>> = vec![None; stills.len()];
    let mut first = None;
    let mut frames = 0u32;
    let deadline = Instant::now() + Duration::from_secs(60);
    while taken.iter().any(Option::is_none) {
        assert!(Instant::now() < deadline, "every still is taken");
        app.update();
        frames += 1;
        for (still, picture) in stills.iter().zip(&mut taken) {
            if picture.is_none() {
                *picture = still::take(app.world_mut(), *still, true);
                if picture.is_some() {
                    first.get_or_insert(frames);
                }
            }
        }
    }
    let first = first.expect("a first still");
    assert!(
        frames - first <= 2,
        "the stills are taken together: the first after {first} frames, the last after {frames}"
    );

    for (picture, paint) in taken.iter().flatten().zip(PAINTS) {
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
        VfxMaterialsPlugin,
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
