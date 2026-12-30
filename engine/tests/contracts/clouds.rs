use std::time::{Duration, Instant};

use bevy::app::PluginsState;
use bevy::asset::RenderAssetUsages;
use bevy::math::DVec2;
use bevy::prelude::*;
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};
use bevy::window::ExitCondition;
use engine::core::ground::{GroundSize, WarmthMap};
use engine::core::math::Pos;
use engine::core::render::world::cloud_shadows::CloudShadowsPlugin;
use engine::core::render::world::clouds::{
    self, CLOUD_TILE, CloudCover, CloudDrift, CloudSheet, Cover, SHADOW_SPAN,
};
use engine::core::render::world::lights::sun_transform;
use engine::core::time::{TimeCourse, UnixMillis};
use engine::core::units::{Celsius, Degrees, MeterSize, Meters, Seconds};
use engine::systems::area::weather::Courses;
use engine::systems::area::{self, AreaDef, WARMTH};
use serde_json::json;
use testkit::{Game, Map, path};

use crate::gpu::{self, Gpu};

const CLOUDS: f32 = 0.5;
const WATER: f32 = 0.0;
const WIND: Vec2 = Vec2::new(1.0, 0.4);

/// The ground lies in the shadow of the cloud up the sun's rays from it, in the very frame the
/// shadows are laid in.
#[test]
#[ignore = "needs a graphics card"]
fn the_ground_lies_in_the_shadow_of_the_cloud_up_the_suns_rays_as_the_clouds_drift_and_the_sun_turns()
 {
    let gpu = gpu::exclusive();
    let mut sky = Sky::drawn_by(&gpu);
    sky.sheet().cover(
        CloudCover::even(Cover {
            clouds: CLOUDS,
            water: WATER,
        }),
        DVec2::ZERO,
    );
    let near = Vec2::new(64.0, 64.0);
    let far = Vec2::new(3000.0, 900.0);
    let mut drifting = CloudDrift::default();
    let suns = [
        ("at noon", near, 2.0, 52.0, 215.0, 0.0),
        ("a moment of drift later", near, 2.0, 52.0, 215.0, 1.5),
        (
            "a little longer, laid shadows carried",
            near,
            2.0,
            52.0,
            215.0,
            6.0,
        ),
        ("long enough to be laid anew", near, 2.0, 52.0, 215.0, 30.0),
        ("the sun turned a hair", near, 2.0, 52.05, 215.1, 30.5),
        ("the sun low in the evening", near, 2.0, 12.0, 290.0, 31.0),
        ("seen from far across the land", far, 2.0, 12.0, 290.0, 31.5),
        (
            "seen from high above the land",
            far,
            20_000.0,
            52.0,
            215.0,
            32.0,
        ),
        (
            "and a little way across",
            far + 3000.0,
            20_000.0,
            52.0,
            215.0,
            32.5,
        ),
        (
            "and far enough across to be laid anew",
            far + 9000.0,
            20_000.0,
            52.0,
            215.0,
            33.0,
        ),
    ];
    for (when, over, high, elevation, azimuth, seconds) in suns {
        let light = sun_transform(Degrees(elevation), Degrees(azimuth), over, Meters(high));
        let drift = drifting.blown(WIND, seconds, sky.sheet().look());
        let origin = clouds::in_field(Pos::new(0.0, 0.0), drift.as_dvec2(), Vec2::ZERO);
        let cast = sky.sheet().lay(light, origin);
        let shadows = &sky.shadows();
        let sheet = sky.sheet();
        let toward = cast.back().as_vec3();
        let from_light = cast.compute_affine().inverse();
        let lit_at = |ground: Vec3| {
            let local = from_light.transform_point3(ground);
            texel(
                shadows,
                Vec2::new((1.0 - local.x) / 2.0, (local.y + 1.0) / 2.0),
            )
        };
        // As finely as the texels tell: over a texel's ground, read on a grid across it.
        let texel_side = 2.0 * cast.scale.x / shadows.width() as f32;
        let over_texel = |ground: Vec3, read: &dyn Fn(Vec3) -> f32| {
            let reads = (-2..=2).flat_map(|x| (-2..=2).map(move |z| (x, z)));
            reads
                .map(|(x, z)| read(ground + Vec3::new(x as f32, 0.0, z as f32) * texel_side / 5.0))
                .sum::<f32>()
                / 25.0
        };
        let cloud_over = |ground: Vec3| {
            let up = ground + toward * sheet.look().height.0 as f32 / toward.y;
            sheet
                .reading()
                .cloudiness(origin + DVec2::new(up.x.into(), up.z.into()) / CLOUD_TILE.0)
        };
        let mut off = 0.0;
        let mut lighter = 0.0;
        let mut mistold = 0.0;
        let mut points = 0.0;
        // Round the eye, and as far out as the land shows them, the farther the higher the eye.
        let out = (high / 3500.0).max(1.0) as f32;
        let spots = [
            Vec2::ZERO,
            Vec2::new(9000.0, 0.0) * out,
            Vec2::new(-4000.0, 11000.0) * out,
        ];
        for spot in spots {
            for x in (-256..256).step_by(32) {
                for z in (-256..256).step_by(32) {
                    let ground =
                        Vec3::new(over.x + spot.x + x as f32, 0.0, over.y + spot.y + z as f32);
                    let cloud = over_texel(ground, &cloud_over);
                    let shade = over_texel(ground, &|ground| sheet.shade_over(ground, origin));
                    let more = lit_at(ground) - (1.0 - clouds::shade(WATER, sheet.look()) * cloud);
                    off += more.abs();
                    lighter += more;
                    mistold += (lit_at(ground) - (1.0 - shade)).abs();
                    points += 1.0;
                }
            }
        }
        assert!(
            off / points < 0.03,
            "{when} the shadows fall under the clouds: off by {} on average",
            off / points
        );
        // A texel is cut off to one of its 255 steps: half of one on average.
        let cut_off = 0.5 / 255.0;
        assert!(
            (lighter / points + cut_off).abs() < 0.002 * out,
            "{when} the shadows are as dark as the clouds, all in all: lighter by {}",
            lighter / points
        );
        assert!(
            mistold / points < 0.03,
            "{when} the shade told of a spot is the shadow it lies in: off by {} on average",
            mistold / points
        );
        let rim = cast.scale.x - 1.0;
        let across = cast.right().as_vec3() * rim;
        let joined = (-4..=4).all(|along| {
            let along = cast.up().as_vec3() * along as f32 * 50.0;
            let middle = Vec3::new(over.x, 0.0, over.y);
            (lit_at(middle + across + along) - lit_at(middle - across + along)).abs() < 0.01
        });
        assert!(joined, "{when} the shadows join where they repeat");
    }
    let level = sun_transform(Degrees(0.0), Degrees(290.0), near, Meters(2.0));
    let origin = clouds::in_field(Pos::new(0.0, 0.0), drifting.drift().as_dvec2(), Vec2::ZERO);
    let mut sheet = sky.sheet();
    sheet.lay(level, origin);
    let shade = sheet.shade_over(Vec3::new(near.x, 0.0, near.y), origin);
    assert!(
        (0.0..=1.0).contains(&shade),
        "with the sun on the horizon the shade told of a spot is still a share of the light: {shade}"
    );
}

#[test]
fn a_client_joining_finds_the_clouds_where_the_server_has_them_and_carries_them_on_alike() {
    let look = testkit::look().clouds;
    let mut server = CloudDrift::default();
    server.blown(WIND, 0.0, &look);
    server.blown(WIND, 33.0, &look);
    let told = server.drift();
    let mut joining = CloudDrift::told(told);
    assert_eq!(joining.blown(WIND, 500.0, &look), told);
    let since = joining.blown(WIND, 501.0, &look) - told;
    let meanwhile = server.blown(WIND, 34.0, &look) - told;
    assert!(
        since.distance(meanwhile) < 1.0e-3,
        "{since} against {meanwhile}"
    );
}

/// While the weather turns, the shadows are laid anew only as often as they can tell that it has: so
/// a sky that turns slowly costs little, and the ground still lies all the while in the shadows of
/// the clouds as they are.
#[test]
#[ignore = "needs a graphics card"]
fn shadows_are_laid_anew_as_the_weather_turns_only_once_they_can_tell_it_has() {
    const FRAMES: u32 = 5400;
    let gpu = gpu::exclusive();
    let mut sky = Sky::drawn_by(&gpu);
    let light = sun_transform(Degrees(52.0), Degrees(215.0), Vec2::ZERO, Meters(2.0));
    let covered = |frame: u32| {
        let share = frame as f32 / FRAMES as f32;
        CloudCover::even(Cover {
            clouds: 0.2 + 0.4 * share,
            water: 0.3 * share,
        })
    };
    // The clouds drift on meanwhile, and the light is carried along with those laid before.
    let drifted = |frame: u32| DVec2::new(1.0 + 0.02 * f64::from(frame), 0.0);
    let in_field = |drift: DVec2| clouds::in_field(Pos::new(0.0, 0.0), drift, Vec2::ZERO);
    let mut laid = Vec::new();
    for frame in 0..=FRAMES {
        let mut sheet = sky.sheet();
        sheet.cover(covered(frame), drifted(frame));
        let cast = sheet.lay(light, in_field(drifted(frame)));
        if cast.translation == light.translation {
            laid.push(frame);
        }
        if frame % 1800 != 700 {
            continue;
        }
        let shown = sky.shadows();
        let last = drifted(*laid.last().expect("shadows are laid at first"));
        let as_they_are = sky.laid_afresh(|sheet| {
            sheet.cover(covered(frame), last);
            sheet.lay(light, in_field(last));
        });
        let apart = steps_apart(shown, as_they_are);
        assert!(
            apart <= Some(2),
            "frame {frame}: the shadows are {apart:?} steps from the clouds' own"
        );
    }
    let often = laid.windows(2).map(|laid| laid[1] - laid[0]).min();
    assert!(
        often >= Some(2) && laid.len() > 100,
        "laid {} times over {FRAMES} frames, {often:?} frames apart at the least",
        laid.len()
    );
}

/// A sky that gives way to another at once, as where an area is left for another, leaves none of its
/// shadows on the ground, though the two are alike wherever the new one's cover is told.
#[test]
#[ignore = "needs a graphics card"]
fn a_sky_that_gives_way_to_another_leaves_none_of_its_shadows() {
    const PATCH: f64 = 500.0;
    let clear = Cover::default();
    let storm = Cover {
        clouds: 1.0,
        water: 1.0,
    };
    let patched = |spacing: f64, columns: usize, covers: Vec<Cover>| CloudCover {
        first: Pos::new(0.0, 0.0),
        spacing: Meters(spacing),
        columns,
        covers,
    };
    let storm_between = patched(
        PATCH,
        3,
        vec![
            clear, storm, clear, storm, storm, storm, clear, storm, clear,
        ],
    );
    let skies = [
        ("a sky covered alike", CloudCover::even(clear)),
        ("wider patches", patched(2.0 * PATCH, 2, vec![clear; 4])),
    ];
    let gpu = gpu::exclusive();
    let mut sky = Sky::drawn_by(&gpu);
    let light = sun_transform(Degrees(52.0), Degrees(215.0), Vec2::ZERO, Meters(2.0));
    let origin = clouds::in_field(Pos::new(0.0, 0.0), DVec2::ZERO, Vec2::ZERO);
    for (what, next) in skies {
        for cover in [&storm_between, &next] {
            let mut sheet = sky.sheet();
            sheet.cover(cover.clone(), DVec2::ZERO);
            sheet.lay(light, origin);
        }
        let shown = sky.shadows();
        let as_they_are = sky.laid_afresh(|sheet| {
            sheet.cover(next, DVec2::ZERO);
            sheet.lay(light, origin);
        });
        assert_eq!(
            steps_apart(shown, as_they_are),
            Some(0),
            "{what} after a storm between its points"
        );
    }
}

/// Each stretch of ground lies under its own region's clouds, wherever the camera looks: over an
/// area whose cold west turns overcast and whose warm east stays clear, the shadows laid round an
/// eye over either half shade the west and leave the east in the sun, and every spot alike from
/// both.
#[test]
fn a_stretch_of_ground_lies_in_the_shadows_of_its_own_regions_clouds_wherever_the_camera_looks() {
    const SIDE: u32 = 512;
    let size = GroundSize {
        width: SIDE,
        height: SIDE,
    };
    let lasting = json!([3600.0, 3600.0]);
    let content = Game::new()
        .area("marches", &Map::open(SIDE as usize, SIDE as usize), json!([]))
        .weather("marches", json!({
                "turns": 30.0,
                "patches": 256.0,
                "spells": [
                    { "name": "overcast", "clouds": 1.0, "lasts": lasting, "next": [{ "spell": "overcast" }], "only_where": { "warmth": [null, 0.0] } },
                    { "name": "clear", "lasts": lasting, "next": [{ "spell": "clear" }], "only_where": { "warmth": [0.0, null] } },
                ],
            }))
        .air("marches", 20.0, 6.0)
        .hero("marches", 8.0, 8.0)
        .tiles(
            "marches",
            WARMTH,
            &WarmthMap::from_fn(size, |column, _| {
                let east = f64::from(column) / 2.0;
                Celsius(if east < f64::from(SIDE) / 2.0 { -10.0 } else { 10.0 })
            }),
        )
        .load();
    let marches = area::load(
        &content,
        content
            .by_path::<AreaDef>(&path("area", "marches"))
            .expect("the marches"),
    );
    let bounds = marches.size.bounds();
    let across = bounds.width();
    let (west, east) = (
        Pos::new(bounds.min_x() + across / 4.0, bounds.center().y),
        Pos::new(bounds.max_x() - across / 4.0, bounds.center().y),
    );
    let began = UnixMillis(1_800_000_000_000);
    let course = TimeCourse::Since(began);
    let now = began.after(Seconds(60.0));
    let mut courses = Courses::default();
    let reach = Meters(SHADOW_SPAN.0 / 2.0);
    let around = |at: Pos<Meters>| -> Vec<Vec3> {
        (-4..=4)
            .flat_map(|x| (-4..=4).map(move |z| (x, z)))
            .map(|(x, z)| {
                Vec3::new(
                    (at.x + 8.0 * x as f64) as f32,
                    0.0,
                    (at.y + 8.0 * z as f64) as f32,
                )
            })
            .collect()
    };
    let mut world = World::new();
    world.init_resource::<Assets<Image>>();
    let origin = clouds::in_field(Pos::new(0.0, 0.0), DVec2::ZERO, Vec2::ZERO);
    let shades_from = |eye: Pos<Meters>, courses: &mut Courses, world: &mut World| {
        let mut sheet = CloudSheet::new(world, testkit::look().clouds);
        sheet.cover(
            courses.cloud_cover(marches.whole(testkit::off()), course, now, eye, reach),
            DVec2::ZERO,
        );
        let light = sun_transform(
            Degrees(80.0),
            Degrees(215.0),
            Vec2::new(eye.x as f32, eye.y as f32),
            Meters(2.0),
        );
        sheet.lay(light, origin);
        [west, east].map(|half| {
            around(half)
                .into_iter()
                .map(|ground| sheet.shade_over(ground, origin))
                .collect::<Vec<f32>>()
        })
    };
    let from_west = shades_from(west, &mut courses, &mut world);
    let from_east = shades_from(east, &mut courses, &mut world);
    let mean = |shades: &[f32]| shades.iter().sum::<f32>() / shades.len() as f32;
    for (eye, [west_shades, east_shades]) in [("west", &from_west), ("east", &from_east)] {
        assert!(
            mean(west_shades) > mean(east_shades) + 0.1,
            "from an eye over the {eye} the overcast west lies shaded and the clear east in the \
             sun: {} against {}",
            mean(west_shades),
            mean(east_shades)
        );
    }
    for (half, (seen_west, seen_east)) in ["west", "east"]
        .into_iter()
        .zip(from_west.iter().zip(&from_east))
    {
        let apart = seen_west
            .iter()
            .zip(seen_east)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(
            apart < 0.03,
            "every spot of the {half} lies in the same shade from an eye over either half: \
             {apart} apart"
        );
    }
}

/// A sheet of cloud in an app of its own, its shadows drawn by the GPU.
struct Sky(App);

impl Sky {
    fn drawn_by(gpu: &Gpu) -> Sky {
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
        .add_plugins(CloudShadowsPlugin)
        .init_resource::<Read>()
        .add_observer(|read: On<ReadbackComplete>, mut taken: ResMut<Read>| {
            taken.0.push((read.entity, read.data.clone()));
        });
        while app.plugins_state() != PluginsState::Ready {
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
        let sheet = Sky::unlaid(app.world_mut());
        app.insert_resource(sheet);
        Sky(app)
    }

    /// A sheet with no shadows laid yet, whose shadows can be read back.
    fn unlaid(world: &mut World) -> CloudSheet {
        let sheet = CloudSheet::new(world, testkit::look().clouds);
        let mut images = world.resource_mut::<Assets<Image>>();
        let mut shadows = images
            .get_mut(&sheet.over_sun().image)
            .expect("the shadows' picture");
        shadows.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        sheet
    }

    /// The shadows of a sheet that `lay` lays them on for the first time, shown in place of this
    /// one's, whose own stand as they did after.
    fn laid_afresh(&mut self, lay: impl FnOnce(&mut CloudSheet)) -> Image {
        let mut sheet = Sky::unlaid(self.0.world_mut());
        lay(&mut sheet);
        let stood = std::mem::replace(&mut *self.sheet(), sheet);
        let shown = self.shadows();
        *self.sheet() = stood;
        shown
    }

    fn sheet(&mut self) -> Mut<'_, CloudSheet> {
        self.0.world_mut().resource_mut()
    }

    /// The shadows as the next frame shows them.
    fn shadows(&mut self) -> Image {
        let image = self.sheet().over_sun().image;
        let world = self.0.world_mut();
        let asked = world.spawn(Readback::texture(image)).id();
        let deadline = Instant::now() + Duration::from_secs(60);
        let texels = loop {
            assert!(Instant::now() < deadline, "the shadows are read back");
            self.0.update();
            let read = std::mem::take(&mut self.0.world_mut().resource_mut::<Read>().0);
            if let Some((_, texels)) = read.into_iter().find(|(entity, _)| *entity == asked) {
                break texels;
            }
        };
        self.0.world_mut().despawn(asked);
        let side = texels.len().isqrt() as u32;
        Image::new(
            Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            texels,
            TextureFormat::R8Unorm,
            RenderAssetUsages::MAIN_WORLD,
        )
    }
}

/// What the GPU's pictures read back as, by the readback that asked for each.
#[derive(Resource, Default)]
struct Read(Vec<(Entity, Vec<u8>)>);

/// The most steps of their format that a texel of `shown` is from the same one of `other`.
fn steps_apart(shown: Image, other: Image) -> Option<u8> {
    let texels = |image: Image| image.data.expect("texels read back");
    (texels(shown).into_iter().zip(texels(other)))
        .map(|(shown, other)| shown.abs_diff(other))
        .max()
}

/// The shadows' texture at `uv`, blended between its texels as the light reads it.
fn texel(image: &Image, uv: Vec2) -> f32 {
    let size = image.size().as_ivec2();
    let at = uv.rem_euclid(Vec2::ONE) * size.as_vec2() - 0.5;
    let corner = at.floor();
    let t = at - corner;
    let read = |dx: i32, dy: i32| {
        let texel = (corner.as_ivec2() + IVec2::new(dx, dy)).rem_euclid(size);
        image
            .get_color_at(texel.x as u32, texel.y as u32)
            .expect("a texel")
            .to_linear()
            .red
    };
    let top = read(0, 0) * (1.0 - t.x) + read(1, 0) * t.x;
    let bottom = read(0, 1) * (1.0 - t.x) + read(1, 1) * t.x;
    top * (1.0 - t.y) + bottom * t.y
}
