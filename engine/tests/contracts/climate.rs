use bevy::math::DVec2;
use bevy::prelude::*;
use engine::core::audio::playback::SfxDef;
use engine::core::content::gltf::{ModelTop, TOP_SIDE, Triangle};
use engine::core::ground::{GroundSize, RainMap};
use engine::core::math::Pos;
use engine::core::render::world::clouds::{CLOUD_TILE, CloudSheet};
use engine::core::time::{TimeCourse, UnixMillis};
use engine::core::units::{Meters, Seconds};
use engine::systems::area::rain::rain_at;
use engine::systems::area::weather::Thunder;
use engine::systems::area::{self, AreaDef, Climate, RAIN, Weather};
use serde_json::json;
use testkit::{Declared, Game, Map, path};

fn climate() -> Climate {
    serde_json::from_value(json!({
        "seed": 7,
        "turns": 30.0,
        "spells": [
            {
                "name": "fair",
                "weather": { "clouds": 0.2 },
                "lasts": { "shortest": 300.0, "longest": 900.0 },
                "next": [{ "spell": "showers", "weight": 2.0 }, { "spell": "storm", "weight": 1.0 }],
            },
            {
                "name": "showers",
                "weather": { "clouds": 0.7, "water": 0.6, "rain": 0.4 },
                "lasts": { "shortest": 120.0, "longest": 600.0 },
                "next": [{ "spell": "fair", "weight": 1.0 }],
            },
            {
                "name": "storm",
                "weather": { "clouds": 1.0, "water": 1.0, "rain": 1.0, "lightning": 6.0 },
                "lasts": { "shortest": 120.0, "longest": 300.0 },
                "next": [{ "spell": "showers", "weight": 1.0 }],
            },
        ],
    }))
    .expect("a climate")
}

#[test]
fn a_climate_turns_through_its_spells_alike_for_everyone_and_only_as_each_may_follow_the_last() {
    let climate = climate();
    let origin = UnixMillis(1_800_000_000_000);
    let course = TimeCourse::Since(origin);
    let mut walked = None;
    let mut spells: Vec<usize> = Vec::new();
    let mut last_clouds = None;
    for step in 0..10_800 {
        let now = origin.after(Seconds(step as f32 * 2.0));
        walked = climate.course_at(course, now, walked);
        let joined = climate.course_at(course, now, None);
        assert_eq!(
            walked, joined,
            "a client that just joined stands where one that watched all along does"
        );
        let spell = walked.expect("a turning course stands somewhere").spell();
        if spells.last() != Some(&spell) {
            spells.push(spell);
        }
        let clouds = climate.weather_at(walked, now).clouds;
        if let Some(last) = last_clouds {
            let turned: f32 = clouds - last;
            assert!(
                turned.abs() < 0.1,
                "the weather turns from spell to spell over a while, not at once: {last} to {clouds} in 2 s"
            );
        }
        last_clouds = Some(clouds);
    }
    let names: Vec<&str> = spells
        .iter()
        .map(|&spell| climate.spells[spell].name.as_str())
        .collect();
    assert_eq!(
        names.first(),
        Some(&"fair"),
        "the course starts at the first spell"
    );
    for pair in spells.windows(2) {
        let (from, to) = (&climate.spells[pair[0]], &climate.spells[pair[1]]);
        assert!(
            from.next.iter().any(|next| next.spell == to.name),
            "{} follows {}, which names only {:?}",
            to.name,
            from.name,
            from.next.iter().map(|next| &next.spell).collect::<Vec<_>>()
        );
    }
    for name in ["fair", "showers", "storm"] {
        assert!(
            names.contains(&name),
            "in six hours {name} comes: {names:?}"
        );
    }

    let later = origin.after(Seconds(5_000.0));
    let held = climate.course_at(TimeCourse::Held(0), later, None);
    assert_eq!(
        climate.weather_at(held, later),
        climate.spells[0].weather,
        "a server holding the weather still keeps the first spell"
    );
    assert_eq!(
        climate.held(climate.spell_named("storm").expect("the storm")),
        climate.spells[2].weather,
        "a server holding the weather at a named spell keeps that spell"
    );
}

#[test]
fn rain_falls_only_from_cloud_that_holds_water_carried_downwind_as_hard_as_the_spell_pours_where_the_rain_map_lets_it()
 {
    let content = Game::new()
        .area("vale", &Map::open(256, 256), json!([]))
        .hero("vale", 8.0, 8.0)
        .tiles(
            "vale",
            RAIN,
            &RainMap::from_fn(
                GroundSize {
                    width: 256,
                    height: 256,
                },
                |column, _| if column < 256 { 1.0 } else { 0.0 },
            ),
        )
        .load();
    let vale = area::load(
        &content,
        content
            .by_path::<AreaDef>(&path("area", "vale"))
            .expect("the vale"),
    );
    let mut world = World::new();
    world.init_resource::<Assets<Image>>();
    let mut sheet = CloudSheet::new(&mut world, testkit::look().clouds);
    let (wet, dry) = (Pos::new(64.0, 128.0), Pos::new(192.0, 128.0));
    let still = Vec2::ZERO;
    let windy = Vec2::new(0.5, -0.25);
    for (pour, lean) in [(1.0, still), (0.4, still), (0.0, still), (1.0, windy)] {
        let weather = Weather {
            clouds: 0.8,
            water: 0.7,
            rain: pour,
            ..Weather::default()
        };
        sheet.cover(weather.clouds, weather.water);
        let (mut rained, mut cloud_without_rain) = (false, false);
        for x in 0..16 {
            for y in 0..16 {
                let drift = Vec2::new(x as f32, y as f32) * CLOUD_TILE.0 as f32 / 16.0;
                let fallen = sheet.reading().height().0 - vale.heights.height_at(wet).0;
                let upwind = DVec2::new(wet.x, wet.y) - DVec2::from(lean) * fallen;
                let under = ((upwind - DVec2::from(drift)) / CLOUD_TILE.0).as_vec2();
                let rain = rain_at(vale, &weather, &sheet.reading(), drift, lean, wet);
                let water = sheet.reading().water(under);
                assert!(
                    (rain - pour * water).abs() < 1e-4,
                    "where the rain map lets all of it fall, it rains as hard as the spell pours under the water of the cloud it falls from, upwind by as far as the wind carries it down from the clouds: {rain} under {water} of a {pour} downpour leaning {lean}"
                );
                assert_eq!(
                    rain_at(vale, &weather, &sheet.reading(), drift, lean, dry),
                    0.0,
                    "where the rain map lets none fall, it never rains"
                );
                rained |= rain > 0.2 * pour && pour > 0.0;
                cloud_without_rain |= sheet.reading().cloudiness(under) > 0.5 && rain == 0.0;
            }
        }
        assert_eq!(
            rained,
            pour > 0.0,
            "a {pour} downpour rains where cloud holds water"
        );
        assert!(
            cloud_without_rain,
            "under a {pour} downpour some cloud holds no water and drops none"
        );
    }
}

#[test]
fn a_models_top_slopes_as_its_roof_does_and_ends_where_the_model_does() {
    // A pitched roof on four posts: a ridge 4 m up along z, its eaves 2 m up and 3 m to each side.
    let pitch = |side: f32| {
        let (ridge, eave) = ((0.0, 4.0), (3.0 * side, 2.0));
        let corner = |(x, y): (f32, f32), z: f32| Vec3::new(x, y, z);
        [
            [corner(ridge, -2.0), corner(eave, -2.0), corner(eave, 2.0)],
            [corner(ridge, -2.0), corner(eave, 2.0), corner(ridge, 2.0)],
        ]
    };
    let post = [
        Vec3::new(2.5, 0.0, 1.5),
        Vec3::new(2.6, 0.0, 1.5),
        Vec3::new(2.5, 2.0, 1.5),
    ];
    let roof: Vec<Triangle> = pitch(-1.0)
        .into_iter()
        .chain(pitch(1.0))
        .chain([post])
        .map(|corners| Triangle {
            corners,
            normals: None,
        })
        .collect();
    let top = ModelTop::of(&roof);
    let cell = 6.0 / TOP_SIDE as f32;
    for across in [-2.5_f32, -1.0, 0.5, 2.0] {
        let slope = 4.0 - across.abs() * 2.0 / 3.0;
        let over = top
            .over(Vec2::new(across, 0.0))
            .expect("the roof stands over its own ground");
        assert!(
            (over - slope).abs() <= cell,
            "{across} m from the ridge the roof's top stands {slope} m up, as its slope does there, not {over}"
        );
    }
    assert_eq!(
        top.over(Vec2::new(4.0, 0.0)),
        None,
        "beside the roof nothing stands over the ground"
    );
}

#[test]
fn thunder_follows_a_strike_as_late_as_it_is_far_its_clap_soon_lost_and_its_roll_carrying_to_its_reach()
 {
    let content = Game::new()
        .area("vale", &Map::open(16, 16), json!([]))
        .hero("vale", 8.0, 8.0)
        .sfx("clap")
        .sfx("roll")
        .load();
    let sfx = |name: &str| content.declared::<SfxDef>(name).expect("an sfx");
    let thunder = Thunder {
        clap: sfx("clap"),
        roll: sfx("roll"),
        near: Meters(500.0),
        reach: Meters(10_000.0),
    };

    let overhead = thunder.heard(Meters(200.0));
    assert_eq!(
        (overhead.clap, overhead.roll),
        (1.0, 1.0),
        "a strike within its near plays both as loud as their clips"
    );
    let off = thunder.heard(Meters(2_000.0));
    assert!(
        off.clap < 0.1 && off.roll > 0.4,
        "two kilometres off the clap is all but lost and the roll carries: {off:?}"
    );
    assert!(
        (off.after.0 - 2_000.0 / 343.0).abs() < 0.01,
        "it follows at the speed of sound: {off:?}"
    );
    let far = thunder.heard(Meters(8_000.0));
    assert!(
        far.clap < 0.01 && far.roll > 0.0 && far.roll < off.roll,
        "the roll fades on toward its reach: {far:?}"
    );
    assert_eq!(
        thunder.heard(Meters(10_000.0)).roll,
        0.0,
        "and is heard no more at it"
    );
}
