use bevy::math::DVec2;
use bevy::prelude::*;
use engine::core::audio::playback::SfxDef;
use engine::core::content::gltf::{ModelTop, TOP_SIDE, Triangle};
use engine::core::ground::{GroundSize, RainMap, WarmthMap};
use engine::core::math::Pos;
use engine::core::render::world::clouds::{CLOUD_TILE, CloudCover, CloudDrift, CloudSheet, Cover};
use engine::core::time::{TimeCourse, UnixMillis};
use engine::core::units::{Celsius, Degrees, Meters, Seconds};
use engine::systems::area::rain::{drift_on_to_rain, rain_at, snow_share};
use engine::systems::area::stages;
use engine::systems::area::weather::{Lightning, Wind};
use engine::systems::area::{
    self, ClimateRegion, RAIN, RegionClimate, WARMTH, Weather, WeatherDef, WeatherRegion,
};
use serde_json::json;
use testkit::{Declared, Game, Map, path};

fn climate() -> WeatherDef {
    serde_json::from_value(json!({
        "seed": 7,
        "turns": 30.0,
        "spells": [
            {
                "name": "fair",
                "clouds": 0.2,
                "lasts": [300.0, 900.0],
                "next": [{ "spell": "showers", "share": 2.0 }, { "spell": "storm" }],
            },
            {
                "name": "showers",
                "clouds": 0.7, "water": 0.6, "rain": 0.4,
                "lasts": [120.0, 600.0],
                "next": [{ "spell": "fair" }],
            },
            {
                "name": "storm",
                "clouds": 1.0, "water": 1.0, "rain": 1.0, "lightning": 6.0,
                "lasts": [120.0, 300.0],
                "next": [{ "spell": "showers" }],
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
        walked = climate.course_at(course, now, walked, &ClimateRegion::whole());
        let joined = climate.course_at(course, now, None, &ClimateRegion::whole());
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
    let held = climate.course_at(TimeCourse::Held(0), later, None, &ClimateRegion::whole());
    assert_eq!(
        climate.weather_at(held, later),
        climate.spells[0].weather(),
        "a server holding the weather still keeps the first spell"
    );
    assert_eq!(
        climate.held(climate.spell_named("storm").expect("the storm")),
        climate.spells[2].weather(),
        "a server holding the weather at a named spell keeps that spell"
    );
}

/// A climate laid out in regions turns a course of its own over each, and a spell comes over a
/// region only where its bounds hold for the air's warmth and the ground's wetness there: a
/// blizzard only where it is cold, a heat wave only where it is hot and dry, and either where the
/// area tells neither. Regions alike in climate still turn courses of their own.
#[test]
fn each_region_turns_a_course_of_its_own_and_a_spell_comes_only_where_its_bounds_hold() {
    let climate: WeatherDef = serde_json::from_value(json!({
        "seed": 11,
        "turns": 30.0,
        "patches": 1000.0,
        "spells": [
            {
                "name": "fair",
                "clouds": 0.2,
                "lasts": [300.0, 600.0],
                "next": [{ "spell": "blizzard" }, { "spell": "heat" }],
            },
            {
                "name": "blizzard",
                "clouds": 1.0, "water": 1.0, "rain": 1.0,
                "lasts": [300.0, 600.0],
                "next": [{ "spell": "fair" }],
                "only_where": { "warmth": [null, -2.0] },
            },
            {
                "name": "heat",
                "lasts": [300.0, 600.0],
                "next": [{ "spell": "fair" }],
                "only_where": { "warmth": [16.0, null], "wetness": [null, 0.2] },
            },
        ],
    }))
    .expect("a climate");
    let region = |column: i64, warmth: Option<f32>, wetness: Option<f32>| ClimateRegion {
        at: WeatherRegion { column, row: 0 },
        climate: RegionClimate {
            warmth: warmth.map(Celsius),
            wetness,
        },
    };
    let origin = UnixMillis(1_800_000_000_000);
    let course = TimeCourse::Since(origin);
    let spells_over = |region: &ClimateRegion| -> Vec<String> {
        (0..1_440)
            .map(|step| {
                let now = origin.after(Seconds(step as f32 * 30.0));
                let along = climate
                    .course_at(course, now, None, region)
                    .expect("a turning course stands somewhere");
                climate.spells[along.spell()].name.clone()
            })
            .collect()
    };
    let has = |spells: &[String], name: &str| spells.iter().any(|spell| spell == name);
    let cold = spells_over(&region(0, Some(-10.0), Some(0.5)));
    assert!(
        has(&cold, "blizzard") && !has(&cold, "heat"),
        "a cold region gets blizzards and no heat waves"
    );
    let hot = spells_over(&region(1, Some(25.0), Some(0.1)));
    assert!(
        has(&hot, "heat") && !has(&hot, "blizzard"),
        "a hot, dry region gets heat waves and no blizzards"
    );
    let mild = spells_over(&region(2, Some(8.0), Some(0.5)));
    assert!(
        !has(&mild, "heat") && !has(&mild, "blizzard"),
        "a mild region gets neither"
    );
    let untold = spells_over(&region(3, None, None));
    assert!(
        has(&untold, "heat") && has(&untold, "blizzard"),
        "a region whose climate the area doesn't tell gets either"
    );
    let other_cold = spells_over(&region(7, Some(-10.0), Some(0.5)));
    assert_ne!(
        cold, other_cold,
        "regions alike in climate turn courses of their own"
    );
}

/// The air's warmth over the ground, as the area's warmth map lays it out, decides what falls as
/// snow: all of it where the air lies colder than the snowfall's bound, none where it lies past
/// its mixing and the two mixed between; and it is the warmth a region's spells ask of it.
#[test]
fn the_warmth_of_the_air_decides_where_snow_falls_and_which_spells_a_region_gets() {
    const SIDE: u32 = 512;
    let size = GroundSize {
        width: SIDE,
        height: SIDE,
    };
    let content = Game::new()
        .area("fells", &Map::open(SIDE as usize, SIDE as usize), json!([]))
        .weather("fells", json!({
                "turns": 30.0,
                "patches": 256.0,
                "spells": [{ "name": "snowing", "clouds": 1.0, "water": 1.0, "rain": 1.0, "lasts": [60.0, 60.0] }],
                "rain": { "drawn_by": { "shader": path("shader", "falling") }, "shells": [4.0], "slant": 0.0, "wets": 10.0, "dries": 10.0 },
                "snow": { "drawn_by": { "shader": path("shader", "falling") }, "shells": [4.0], "below": 0.0, "mixes": 2.0, "settles": 60.0, "melts": 60.0, "cover": [240, 240, 250] },
            }))
        .shader_on("falling", stages::RAIN)
        .air("fells", 20.0, 6.0)
        .hero("fells", 8.0, 8.0)
        .tiles(
            "fells",
            WARMTH,
            &WarmthMap::from_fn(size, |column, _| {
                let east = f64::from(column) / 2.0;
                Celsius(if east < 300.0 {
                    -6.0
                } else if east < 400.0 {
                    1.0
                } else {
                    5.0
                })
            }),
        )
        .load();
    let fells = area::load(&content, testkit::area_id(&content, "fells"));
    let on = fells.whole(testkit::off());
    let (west, middle, east) = (
        Pos::new(64.0, 64.0),
        Pos::new(350.0, 64.0),
        Pos::new(470.0, 64.0),
    );
    assert_eq!(
        snow_share(on, west),
        1.0,
        "where the air lies colder than the bound, all of it falls as snow"
    );
    let mixed = snow_share(on, middle);
    assert!(
        (mixed - 0.5).abs() < 0.05,
        "halfway through the mixing, half of it falls as snow: {mixed}"
    );
    assert_eq!(
        snow_share(on, east),
        0.0,
        "past the mixing, all of it falls as rain"
    );
    let warmth = fells
        .whole(testkit::off())
        .warmth_at(west, Meters(0.5))
        .expect("the fells tell their air");
    assert!(
        (warmth.0 - -6.0).abs() < 0.5,
        "the warmth map lays the air's warmth at height zero: {warmth:?}"
    );
    let west_region = fells
        .whole(testkit::off())
        .weather_region(fells.weather.region_holding(west));
    assert!(
        west_region
            .climate
            .warmth
            .is_some_and(|warmth| (warmth.0 - -6.0).abs() < 0.5),
        "a region's spells ask the warmth the map lays over it: {west_region:?}"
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
        .rain("vale")
        .edit("weather", "vale", |weather| {
            weather["spells"] = json!([{ "name": "Wet", "rain": 1.0 }]);
        })
        .load();
    let vale = area::load(&content, testkit::area_id(&content, "vale"));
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
        sheet.cover(
            CloudCover::even(Cover {
                clouds: weather.clouds,
                water: weather.water,
            }),
            DVec2::ZERO,
        );
        let (mut rained, mut cloud_without_rain) = (false, false);
        for x in 0..16 {
            for y in 0..16 {
                let drift = Vec2::new(x as f32, y as f32) * CLOUD_TILE.0 as f32 / 16.0;
                let fallen = sheet.reading().height().0
                    - vale.heights.whole(testkit::off()).height_at(wet).0;
                let upwind = DVec2::new(wet.x, wet.y) - DVec2::from(lean) * fallen;
                let under = (upwind - DVec2::from(drift)) / CLOUD_TILE.0;
                let rain = rain_at(
                    vale.whole(testkit::off()),
                    &weather,
                    &sheet.reading(),
                    drift,
                    lean,
                    wet,
                );
                let water = sheet.reading().water(under);
                assert!(
                    (rain - pour * water).abs() < 1e-4,
                    "where the rain map lets all of it fall, it rains as hard as the spell pours under the water of the cloud it falls from, upwind by as far as the wind carries it down from the clouds: {rain} under {water} of a {pour} downpour leaning {lean}"
                );
                assert_eq!(
                    rain_at(
                        vale.whole(testkit::off()),
                        &weather,
                        &sheet.reading(),
                        drift,
                        lean,
                        dry
                    ),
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
    let gale = Weather {
        wind: Wind {
            direction: Degrees(90.0),
            strength: 1.0,
        },
        clouds: 0.8,
        water: 0.7,
        rain: 1.0,
        ..Weather::default()
    };
    world.insert_resource(sheet);
    let middle = Pos::new(64.0, 192.0);
    let share = |world: &World| {
        let clouds = world.resource::<CloudSheet>().reading();
        let drift = world.resource::<CloudDrift>().drift();
        rain_at(
            vale.whole(testkit::off()),
            &gale,
            &clouds,
            drift,
            still,
            middle,
        )
    };
    let mut dry_at_first = 0;
    for tenth in 0..10 {
        let drift = Vec2::splat(tenth as f32 / 10.0) * CLOUD_TILE.0 as f32;
        world.insert_resource(CloudDrift::told(drift));
        dry_at_first += usize::from(share(&world) == 0.0);
        drift_on_to_rain(&mut world, vale.whole(testkit::off()), &gale, middle);
        assert!(
            share(&world) > 0.0,
            "from {drift} on, the clouds bring rain"
        );
    }
    assert!(dry_at_first > 0, "some had to be waited for");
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
            cut_out: false,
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
    let thunder = Lightning {
        flash: 1.0,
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
