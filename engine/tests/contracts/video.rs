use bevy::animation::AnimationPlugin;
use bevy::anti_alias::smaa::Smaa;
use bevy::gltf::GltfPlugin;
use bevy::image::{CompressedImageFormatSupport, CompressedImageFormats};
use bevy::light::atmosphere::ScatteringMedium;
use bevy::light::cascade::build_directional_light_cascades;
use bevy::light::{
    CascadeShadowConfig, Cascades, DirectionalLightShadowMap, SimulationLightSystems, VolumetricFog,
};
use bevy::pbr::{ScreenSpaceAmbientOcclusion, ScreenSpaceAmbientOcclusionQualityLevel};
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::shader::{Shader, ShaderLoader};
use bevy::world_serialization::WorldSerializationPlugin;
use engine::core::render::camera;
use engine::core::render::video::{AntiAliasingQuality, Quality, ShadowQuality, VideoPreferences};
use engine::core::render::world::WorldScenePlugin;
use engine::core::render::world::lights;
use engine::core::units::{Degrees, Meters};
use engine::core::vfx::render::VfxMaterialsPlugin;
use engine::systems::area;
use strum::VariantArray;

/// How a picture and the sun over it are drawn, in the parts a player's video preferences choose.
#[derive(Debug, PartialEq)]
struct Drawn {
    /// How many cascades the sun's shadows fall in; none without shadows.
    shadows: Option<usize>,
    occlusion: Option<ScreenSpaceAmbientOcclusionQualityLevel>,
    shafts: bool,
    /// The quality whose smoothing the picture is drawn with.
    smoothing: Option<AntiAliasingQuality>,
    bloom: bool,
    /// How far around the player the props, covers and lights stand.
    reach: Meters,
}

#[test]
fn a_players_video_preferences_draw_the_world_as_picked_from_the_moment_they_are_picked() {
    let preset = |quality| VideoPreferences::default().at(quality);
    let cases = [
        (
            "the lowest preset",
            preset(Quality::Lowest),
            Drawn {
                shadows: None,
                occlusion: None,
                shafts: false,
                smoothing: None,
                bloom: false,
                reach: Meters(widest() * 0.5),
            },
        ),
        (
            "the low preset",
            preset(Quality::Low),
            Drawn {
                shadows: Some(1),
                occlusion: Some(ScreenSpaceAmbientOcclusionQualityLevel::Low),
                shafts: false,
                smoothing: Some(AntiAliasingQuality::Low),
                bloom: false,
                reach: Meters(widest() * 0.75),
            },
        ),
        (
            "the medium preset",
            preset(Quality::Medium),
            Drawn {
                shadows: Some(1),
                occlusion: Some(ScreenSpaceAmbientOcclusionQualityLevel::Medium),
                shafts: false,
                smoothing: Some(AntiAliasingQuality::Medium),
                bloom: true,
                reach: Meters(widest() * 0.75),
            },
        ),
        (
            "the high preset",
            preset(Quality::High),
            Drawn {
                smoothing: Some(AntiAliasingQuality::High),
                ..best()
            },
        ),
        (
            "a part picked by hand",
            VideoPreferences {
                shadows: ShadowQuality::Low,
                ..preset(Quality::Lowest)
            },
            Drawn {
                shadows: Some(1),
                occlusion: None,
                shafts: false,
                smoothing: None,
                bloom: false,
                reach: Meters(widest() * 0.5),
            },
        ),
        ("the max preset again", preset(Quality::Max), best()),
    ];
    let mut app = client();
    let first = stand(&mut app);
    app.update();
    assert_eq!(
        drawn(&mut app, first),
        best(),
        "unpicked, the world is drawn at its best"
    );
    for (picked, preferences, expected) in cases {
        *app.world_mut().resource_mut::<VideoPreferences>() = preferences;
        app.update();
        assert_eq!(
            drawn(&mut app, first),
            expected,
            "{picked}: the world on view"
        );
        let later = stand(&mut app);
        app.update();
        assert_eq!(
            drawn(&mut app, later),
            expected,
            "{picked}: a world drawn afterwards"
        );
    }
}

#[test]
fn a_preset_picks_every_part_at_once_but_the_window_and_a_part_picked_by_hand_is_at_no_preset() {
    let window = VideoPreferences {
        fullscreen: true,
        vsync: true,
        twinkling: false,
        liquid_bends: false,
        ..VideoPreferences::default()
    };
    assert_eq!(
        VideoPreferences::default().quality(),
        Some(Quality::Max),
        "unpicked, every part is at its best"
    );
    for &quality in Quality::VARIANTS {
        let picked = window.at(quality);
        assert_eq!(picked.quality(), Some(quality), "{quality:?} picked");
        assert!(
            picked.fullscreen && picked.vsync,
            "{quality:?} leaves the window as it was"
        );
        assert!(
            !picked.twinkling && !picked.liquid_bends,
            "{quality:?} leaves the stars held still and what lies under liquid unbent"
        );
        let by_hand = VideoPreferences {
            bloom: !picked.bloom,
            ..picked
        };
        assert_eq!(
            by_hand.quality(),
            None,
            "{quality:?}, then the bloom by hand: at no preset"
        );
    }
}

/// The shadows follow the sun exactly as the day turns it, and a turn of a frame's worth moves the
/// texels of its nearest shadows by less than a quarter of a texel where the player stands,
/// however far from the world's origin that is: a shadow's edge neither jumps nor flickers.
#[test]
fn the_suns_shadows_follow_it_as_the_day_turns_it_and_their_texels_hold_their_place() {
    for (elevation, azimuth) in [(52.0, 215.0), (52.01, 215.01), (12.3, 290.7)] {
        let behind = lights::sun_transform(
            Degrees(elevation),
            Degrees(azimuth),
            Vec2::ZERO,
            Meters(0.0),
        )
        .forward()
        .angle_between(-lights::toward(Degrees(elevation), Degrees(azimuth)))
        .to_degrees();
        assert!(
            behind < 1e-3,
            "the shadows follow a sun {elevation}° up at {azimuth}° to within {behind}°"
        );
    }

    let over = Vec2::new(1380.0, 7024.0);
    let ground = Vec3::new(over.x, 0.0, over.y);
    let mut app = client();
    let world = app.world_mut();
    let eye = world
        .spawn((
            Camera3d::default(),
            Transform::from_translation(ground + Vec3::new(0.0, EYE_HEIGHT, 12.0))
                .looking_at(ground, Vec3::Y),
        ))
        .id();
    let sun = world
        .spawn(lights::sun(
            Color::WHITE,
            1.0,
            Degrees(52.0),
            Degrees(215.0),
        ))
        .id();
    let texel_at = |app: &mut App, turned: f32| {
        *app.world_mut().get_mut::<Transform>(sun).expect("the sun") = lights::sun_transform(
            Degrees(52.0 + turned),
            Degrees(215.0 + turned),
            over,
            Meters(EYE_HEIGHT.into()),
        );
        app.update();
        let cascades = app
            .world()
            .get::<Cascades>(sun)
            .expect("the sun's cascades");
        let nearest = &cascades.cascades[&eye][0];
        let at = nearest
            .world_from_cascade
            .as_dmat4()
            .inverse()
            .transform_point3(ground.as_dvec3());
        (at.truncate() / f64::from(nearest.texel_size)).as_vec2()
    };
    texel_at(&mut app, 0.0);
    let mut was = texel_at(&mut app, 0.0);
    // A day of twenty minutes turns the sun about a hundredth of a degree from frame to frame.
    for frame in 1..=20 {
        let now = texel_at(&mut app, frame as f32 * 0.01);
        let moved = now - was;
        let drift = moved - moved.round();
        assert!(
            drift.length() < 0.25,
            "the ground's texel drifts {drift:?} of a texel {frame} frames on"
        );
        was = now;
    }
}

/// How high the eye stands over the ground the shadows fall on.
const EYE_HEIGHT: f32 = 10.0;

/// Everything at its highest quality.
fn best() -> Drawn {
    Drawn {
        shadows: Some(2),
        occlusion: Some(ScreenSpaceAmbientOcclusionQualityLevel::High),
        shafts: true,
        smoothing: Some(AntiAliasingQuality::Ultra),
        bloom: true,
        reach: Meters(widest()),
    }
}

/// How far around the player the props, covers and lights stand at most: the ground the camera
/// takes in from its widest, and as far again for what the frame's edge fades.
fn widest() -> f64 {
    testkit::look().camera.zooms.wide.0 * 4.0
}

/// A client's world drawing nothing but its picture and its sun.
fn client() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        WorldSerializationPlugin,
        AnimationPlugin,
        GltfPlugin::default(),
        bevy::mesh::MeshPlugin,
        TransformPlugin,
    ))
    .init_resource::<DirectionalLightShadowMap>()
    .add_systems(
        PostUpdate,
        build_directional_light_cascades
            .in_set(SimulationLightSystems::UpdateDirectionalLightCascades)
            .after(TransformSystems::Propagate),
    )
    .insert_resource(CompressedImageFormatSupport(CompressedImageFormats::NONE))
    .init_asset::<Shader>()
    .init_asset_loader::<ShaderLoader>()
    .init_asset::<Image>()
    .init_asset::<StandardMaterial>()
    .init_asset::<ScatteringMedium>()
    .add_plugins((VfxMaterialsPlugin, WorldScenePlugin))
    .insert_resource(testkit::look());
    app.finish();
    app.cleanup();
    app
}

/// A picture of the world and the sun over it, as a client draws them.
fn stand(app: &mut App) -> (Entity, Entity) {
    let world = app.world_mut();
    let look = testkit::look();
    let picture = world
        .spawn((Camera3d::default(), camera::picture(look.picture)))
        .id();
    let sun = world
        .spawn(lights::sun(
            Color::WHITE,
            look.light.sun_lux,
            Degrees(45.0),
            Degrees(180.0),
        ))
        .id();
    (picture, sun)
}

fn drawn(app: &mut App, (picture, sun): (Entity, Entity)) -> Drawn {
    let world = app.world();
    let picture = world.entity(picture);
    let sun = world.entity(sun);
    let light = sun.get::<DirectionalLight>().expect("a sun");
    let cascades = sun
        .get::<CascadeShadowConfig>()
        .expect("the sun's cascades");
    Drawn {
        shadows: light.shadow_maps_enabled.then_some(cascades.bounds.len()),
        occlusion: picture
            .get::<ScreenSpaceAmbientOcclusion>()
            .map(|occlusion| occlusion.quality_level),
        shafts: picture.contains::<VolumetricFog>(),
        smoothing: picture.get::<Smaa>().map(|smaa| {
            *AntiAliasingQuality::VARIANTS
                .iter()
                .find(|quality| quality.preset() == Some(smaa.preset))
                .expect("a quality of the picture's smoothing")
        }),
        bloom: picture.contains::<Bloom>(),
        reach: area::render::view_reach(
            &testkit::look().camera,
            world.resource::<VideoPreferences>(),
        ),
    }
}
