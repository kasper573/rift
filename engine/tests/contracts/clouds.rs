use bevy::math::DVec2;
use bevy::prelude::*;
use engine::core::ground::{GroundSize, WarmthMap};
use engine::core::jobs::Handoff;
use engine::core::math::Pos;
use engine::core::render::world::clouds::{
    self, CLOUD_TILE, CloudCover, CloudDrift, CloudSheet, Cover, SHADOW_SPAN,
};
use engine::core::render::world::lights::sun_transform;
use engine::core::time::{TimeCourse, UnixMillis};
use engine::core::units::{Celsius, Degrees, MeterSize, Meters, Seconds};
use engine::core::work::Work;
use engine::systems::area::weather::Courses;
use engine::systems::area::{self, AreaDef, WARMTH};
use serde_json::json;
use testkit::{Game, Map, path};

const CLOUDS: f32 = 0.5;
const WATER: f32 = 0.0;
const WIND: Vec2 = Vec2::new(1.0, 0.4);

#[test]
fn the_ground_lies_in_the_shadow_of_the_cloud_up_the_suns_rays_as_the_clouds_drift_and_the_sun_turns()
 {
    let mut world = World::new();
    world.init_resource::<Assets<Image>>();
    let mut sheet = CloudSheet::new(&mut world, testkit::look().clouds);
    let work = Work::default();
    let mut images = world.resource_mut::<Assets<Image>>();
    sheet.cover(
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
        let drift = drifting.blown(WIND, seconds, sheet.look());
        let origin = clouds::in_field(Pos::new(0.0, 0.0), drift.as_dvec2(), Vec2::ZERO);
        sheet.lay(light, origin, &mut images, (&work, Handoff::NextFrame));
        // The shadows are painted off the main thread and shown from the next frame's lay on.
        let cast = sheet.lay(light, origin, &mut images, (&work, Handoff::NextFrame));
        let shadows = images.get(&sheet.over_sun().image).expect("the shadows");
        let toward = cast.back().as_vec3();
        let from_light = cast.compute_affine().inverse();
        let lit_at = |ground: Vec3| {
            let local = from_light.transform_point3(ground);
            texel(
                shadows,
                Vec2::new((1.0 - local.x) / 2.0, (local.y + 1.0) / 2.0),
            )
        };
        // As finely as the texels tell: the clouds over a texel's ground, read on a grid across it.
        let texel_side = 2.0 * cast.scale.x / shadows.width() as f32;
        let over_texel = |ground: Vec3| {
            let reads = (-2..=2).flat_map(|x| (-2..=2).map(move |z| (x, z)));
            reads
                .map(|(x, z)| {
                    let read = ground + Vec3::new(x as f32, 0.0, z as f32) * texel_side / 5.0;
                    let up = read + toward * sheet.look().height.0 as f32 / toward.y;
                    sheet
                        .reading()
                        .cloudiness(origin + DVec2::new(up.x.into(), up.z.into()) / CLOUD_TILE.0)
                })
                .sum::<f32>()
                / 25.0
        };
        let mut off = 0.0;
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
                    let cloud = over_texel(ground);
                    off +=
                        (lit_at(ground) - (1.0 - clouds::shade(WATER, sheet.look()) * cloud)).abs();
                    mistold += (lit_at(ground) - (1.0 - sheet.shade_over(ground, origin))).abs();
                    points += 1.0;
                }
            }
        }
        assert!(
            off / points < 0.03,
            "{when} the shadows fall under the clouds: off by {} on average",
            off / points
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
    sheet.lay(level, origin, &mut images, (&work, Handoff::NextFrame));
    sheet.lay(level, origin, &mut images, (&work, Handoff::NextFrame));
    let shade = sheet.shade_over(Vec3::new(near.x, 0.0, near.y), origin);
    assert!(
        (0.0..=1.0).contains(&shade),
        "with the sun on the horizon the shade told of a spot is still a share of the light: {shade}"
    );
    let told = drifting.drift();
    let mut joining = CloudDrift::told(told);
    assert_eq!(
        joining.blown(WIND, 500.0, sheet.look()),
        told,
        "a client joining finds the clouds where its server tells it they have drifted to"
    );
    let since = joining.blown(WIND, 501.0, sheet.look()) - told;
    let meanwhile = drifting.blown(WIND, 34.0, sheet.look()) - told;
    assert!(
        since.distance(meanwhile) < 1.0e-3,
        "and carries them on from there as the server does: {since} against {meanwhile}"
    );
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
    let lasting = json!({ "shortest": 3600.0, "longest": 3600.0 });
    let content = Game::new()
        .area("marches", &Map::open(SIDE as usize, SIDE as usize), json!([]))
        .edit("area", "marches", |area| {
            area["climate"] = json!({
                "turns": 30.0,
                "regions": 256.0,
                "spells": [
                    { "name": "overcast", "weather": { "clouds": 1.0 }, "lasts": lasting, "next": [{ "spell": "overcast", "weight": 1.0 }], "within": { "warmth": { "to": 0.0 } } },
                    { "name": "clear", "weather": {}, "lasts": lasting, "next": [{ "spell": "clear", "weight": 1.0 }], "within": { "warmth": { "from": 0.0 } } },
                ],
                "air": { "warmth": 20.0, "lapse": 6.0 },
            });
        })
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
    let work = Work::default();
    let origin = clouds::in_field(Pos::new(0.0, 0.0), DVec2::ZERO, Vec2::ZERO);
    let shades_from = |eye: Pos<Meters>, courses: &mut Courses, world: &mut World| {
        let mut sheet = CloudSheet::new(world, testkit::look().clouds);
        let mut images = world.resource_mut::<Assets<Image>>();
        sheet.cover(
            courses.cloud_cover(marches, course, now, eye, reach),
            DVec2::ZERO,
        );
        let light = sun_transform(
            Degrees(80.0),
            Degrees(215.0),
            Vec2::new(eye.x as f32, eye.y as f32),
            Meters(2.0),
        );
        sheet.lay(light, origin, &mut images, (&work, Handoff::NextFrame));
        sheet.lay(light, origin, &mut images, (&work, Handoff::NextFrame));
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
