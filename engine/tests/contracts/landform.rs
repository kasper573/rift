use std::sync::Arc;

use engine::core::content::Content;
use engine::core::ground::{GroundSize, Heightfield, Level, TILE_PIXELS, TileKey};
use engine::core::units::Meters;
use engine::systems::area::{self, Area, AreaDef};
use serde_json::{Value, json};
use testkit::{Game, Map, POND, path};

/// Raising a land file lays its sea, its ranges and its grounds as weather would: the sea covers
/// the share of the area the file gives it, small islands lie scattered over it, the ranges rise
/// toward the peaks it gives them, snow lies on their tops and only where the climate is cold
/// enough to hold it, the sea freezes over where it lies coldest and nowhere else, and the sea
/// floor is sand or gravel. And the same file raises the same land every time.
#[test]
fn raising_land_lays_its_sea_ranges_and_grounds_as_weather_would_the_same_every_time() {
    let content = isle().load();
    let land = Raised::of(&content);
    let below_sea = land.share(|sample| {
        sample.ground < SEA_LEVEL || (sample.terrain == "ice" && sample.ground <= SEA_LEVEL)
    });
    assert!(
        (below_sea - SEA_SHARE).abs() <= 0.05,
        "the sea covers {below_sea:.2} of the land, of the {SEA_SHARE} the file gives it"
    );
    let highest = land
        .samples()
        .map(|sample| sample.ground)
        .fold(f64::MIN, f64::max);
    assert!(
        highest >= PEAKS * 0.6,
        "the ranges rise to {highest} m, toward the {PEAKS} m peaks the file gives them"
    );
    for sample in land.samples() {
        if sample.terrain == "snow" {
            assert!(
                sample.warmth <= SNOW_WARMTH + FRAY_WARMTH,
                "snow lies only where it is cold enough to hold it: {sample:?}"
            );
        }
        if sample.terrain == "ice" {
            assert!(
                sample.warmth <= ICE_BELOW + FRAY_WARMTH && sample.water.is_none(),
                "ice lies only where it is cold enough to freeze, and no water over it: {sample:?}"
            );
        }
        if sample.ground < SEA_LEVEL - 1.0 {
            assert!(
                sample.water.is_some_and(|water| water >= SEA_LEVEL - 0.01),
                "the sea lies over every sample below its level: {sample:?}"
            );
            assert!(
                ["sand", "gravel"].contains(&sample.terrain.as_str()),
                "the sea floor is sand or gravel: {sample:?}"
            );
        }
    }
    let snow = land.share(|sample| sample.terrain == "snow");
    assert!(snow > 0.0, "snow lies on the highest ground");
    let frozen_sea = land.share(|sample| sample.terrain == "ice" && sample.ground == SEA_LEVEL);
    assert!(frozen_sea > 0.0, "the sea freezes where it lies coldest");
    let islands = land.islands();
    assert!(
        islands >= ISLANDS_LEAST,
        "{islands} small islands lie scattered over the sea, of at least {ISLANDS_LEAST}"
    );
    let again = isle().load();
    let again = Raised::of(&again);
    assert!(
        land.samples().eq(again.samples()),
        "the same file raises the same land"
    );
}

/// Raising land over an area that holds ground of its own at a finer level keeps that ground as
/// it is, and blends the land into it: the land meets the kept ground at its edge without a step,
/// and stands on its own past the blend.
#[test]
fn raised_land_keeps_the_ground_an_area_holds_finer_and_blends_into_it() {
    let size = GroundSize {
        width: KEPT_SIDE,
        height: KEPT_SIDE,
    };
    let mut kept = Heightfield::new(size, testkit::HEIGHTS);
    for row in 0..=KEPT_SAMPLES {
        for column in 0..=KEPT_SAMPLES {
            kept.set_sample(column, row, Meters(KEPT_HEIGHT));
        }
    }
    let content = Game::new()
        .area_of_size("isle", size, &Map::open(32, 32), json!([]))
        .ground("isle", &kept)
        .land("isle", design(json!({
            "level": KEPT_LEVEL,
            "relief": { "lowlands": 4.0, "rolling": 6.0, "swells": 220.0, "ranges": 0.0, "apart": 640.0, "peaks": 0.0, "ridges": 200.0, "warp": 0.0 },
            "blend": BLEND,
        })))
        .raised("isle")
        .hero("isle", 2.0, 2.0)
        .load();
    let id = content
        .by_path::<AreaDef>(&path("area", "isle"))
        .expect("the isle loads");
    let area = area::picture(&content, area::Pictured::Area(id), area::Kept::All)
        .expect("the isle is pictured")
        .area;
    let spacing = TileKey::spacing(0).0;
    let height = |column: u32, row: u32| area.heights.value_at(0, column, row).meters().0;
    for (column, row) in [(0, 0), (KEPT_SAMPLES, 0), (KEPT_SAMPLES / 2, KEPT_SAMPLES)] {
        assert_eq!(
            height(column, row),
            KEPT_HEIGHT,
            "the ground the area holds stands at sample ({column}, {row})"
        );
    }
    let edge = KEPT_SAMPLES / 2;
    let past_edge = height(KEPT_SAMPLES + 1, edge);
    assert!(
        (past_edge - KEPT_HEIGHT).abs() <= 1.0,
        "the land meets the kept ground without a step: {past_edge} m beside its {KEPT_HEIGHT} m"
    );
    let past_blend = (KEPT_SAMPLES + (BLEND * 2.0 / spacing) as u32..KEPT_SIDE * 2)
        .map(|column| (height(column, edge) - KEPT_HEIGHT).abs())
        .fold(0.0, f64::max);
    assert!(
        past_blend >= 2.0,
        "past the blend the land stands on its own, rising {past_blend} m off the kept ground at \
         most"
    );
}

/// The sea's share of the isle, its level, how high its lowlands lie and its peaks rise; how warm
/// it lies at the sea's level along its northern and southern edges, and how much colder each
/// kilometre up; the warmth the testkit's grounds lay snow under, the warmth its water freezes
/// under, and how far the fray wanders the warmth either way.
const SEA_SHARE: f64 = 0.3;
const SEA_LEVEL: f64 = 0.0;
const LOWLANDS: f64 = 150.0;
const PEAKS: f64 = 2_800.0;
const NORTH: f64 = -6.0;
const SOUTH: f64 = 14.0;
const LAPSE: f64 = 6.5;
const SNOW_WARMTH: f64 = -2.0;
const ICE_BELOW: f64 = -3.0;
const FRAY_WARMTH: f64 = 1.5;
/// How many small islands, each under a square kilometre, the isle's sea holds at the least.
const ISLANDS_LEAST: usize = 3;
const ISLAND_MOST: f64 = 1.0e6;
/// How wide the area holding ground of its own is, the level its land is raised at, the last
/// sample each way of the finest tile at its corner, which it holds whole, the height it holds it
/// at, and how far out the land blends into it.
const KEPT_SIDE: u32 = 1024;
const KEPT_LEVEL: u8 = 2;
const KEPT_SAMPLES: u32 = TILE_PIXELS - 1;
const KEPT_HEIGHT: f64 = 3.0;
const BLEND: f64 = 40.0;

/// The level of its ground the isle is raised at.
const LEVEL: u8 = 7;

/// An isle 40 km wide raised from a land file: ranges, the sea round them, rivers and lakes.
fn isle() -> Game {
    Game::new().landscape(
        "isle",
        GroundSize {
            width: 40_000,
            height: 40_000,
        },
        design(json!({
            "level": LEVEL,
            "relief": {
                "lowlands": LOWLANDS, "rolling": 120.0, "ranges": 0.4, "peaks": PEAKS,
                "ridges": 9000.0, "apart": 28800.0, "swells": 9900.0, "warp": 3000.0,
            },
            "sea": { "water": path("water", POND), "share": SEA_SHARE, "level": SEA_LEVEL, "depth": 300.0, "lands": 30000.0, "islands": { "across": 1500.0, "scatter": 0.4 } },
            "rivers": { "water": path("water", POND), "gathers": 60.0, "depth": 1.5, "cuts": 12.0, "deepest": 200.0 },
            "lakes": { "water": path("water", POND), "deeper_than": 3.0 },
            "climate": { "warmth": { "north_west": NORTH, "north_east": NORTH, "south_west": SOUTH, "south_east": SOUTH }, "lapse": LAPSE, "damp": 20000.0, "shadow": 1500.0, "soaks": 400.0 },
            "ice": { "below": ICE_BELOW, "terrain": path("terrain", "ground_ice") },
        })),
    )
    .hero("isle", 2.0, 2.0)
}

/// A land file's fields of `fields`, and of a temperate climate, plain wear and a light fray
/// where it gives none.
fn design(fields: Value) -> Value {
    let mut design = json!({
        "seed": 3,
        "wear": { "rain": 0.4, "rest": 38.0 },
        "climate": { "warmth": { "north_west": 12.0, "north_east": 12.0, "south_west": 12.0, "south_east": 12.0 }, "lapse": 6.5, "damp": 20000.0, "shadow": 1500.0, "soaks": 400.0 },
        "fray": { "reach": 1500.0, "warmth": FRAY_WARMTH, "wetness": 0.05, "slope": 3.0 },
        "blend": 0.0,
    });
    for (field, value) in fields.as_object().expect("fields") {
        design[field] = value.clone();
    }
    design
}

/// The land of the isle at the level it was raised at.
struct Raised<'a> {
    content: &'a Content,
    area: Arc<Area>,
    level: u8,
}

/// A sample of raised land: its ground's height, its water's, the name of its terrain, and how
/// warm the isle's climate has it where it lies, or the water over it.
#[derive(Debug, PartialEq)]
struct Sample {
    ground: f64,
    water: Option<f64>,
    terrain: String,
    warmth: f64,
}

impl<'a> Raised<'a> {
    fn of(content: &'a Content) -> Raised<'a> {
        let id = content
            .by_path::<AreaDef>(&path("area", "isle"))
            .expect("the isle loads");
        Raised {
            content,
            area: area::picture(content, area::Pictured::Area(id), area::Kept::All)
                .expect("the isle is pictured")
                .area,
            level: LEVEL,
        }
    }

    fn samples(&self) -> impl Iterator<Item = Sample> + '_ {
        let (columns, rows) = self.area.heights.samples();
        let at_level = |samples: u32| (samples - 1) >> self.level;
        (0..=at_level(rows)).flat_map(move |row| {
            (0..=at_level(columns)).map(move |column| {
                let level = self.level;
                let terrain = self.area.terrains
                    [usize::from(self.area.paint.value_at(level, column, row))]
                .path(self.content);
                let ground = self.area.heights.value_at(level, column, row).meters().0;
                let water = self
                    .area
                    .water
                    .value_at(level, column, row)
                    .height()
                    .map(|height| height.0);
                let north_to_south = f64::from(row) / f64::from(at_level(rows));
                let up = water
                    .map_or(ground, |water| water.max(ground))
                    .max(SEA_LEVEL)
                    / 1000.0;
                Sample {
                    ground,
                    water,
                    warmth: NORTH + (SOUTH - NORTH) * north_to_south - LAPSE * up,
                    terrain: terrain
                        .rsplit('/')
                        .next()
                        .and_then(|file| file.split('.').next())
                        .and_then(|name| name.strip_prefix("ground_"))
                        .unwrap_or(terrain)
                        .to_owned(),
                }
            })
        })
    }

    /// How many islands under [`ISLAND_MOST`] the sea holds: stretches of land above it that touch
    /// no other land.
    fn islands(&self) -> usize {
        let samples: Vec<Sample> = self.samples().collect();
        let side = (samples.len() as f64).sqrt() as usize;
        let spacing = TileKey::spacing(self.level).0;
        let dry = |at: usize| samples[at].ground >= SEA_LEVEL;
        let mut seen = vec![false; samples.len()];
        let mut islands = 0;
        for start in 0..samples.len() {
            if seen[start] || !dry(start) {
                continue;
            }
            seen[start] = true;
            let (mut open, mut size) = (vec![start], 0usize);
            while let Some(at) = open.pop() {
                size += 1;
                let (column, row) = ((at % side) as i64, (at / side) as i64);
                for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    let (x, y) = (column + dx, row + dy);
                    if x < 0 || y < 0 || x >= side as i64 || y >= side as i64 {
                        continue;
                    }
                    let beside = y as usize * side + x as usize;
                    if !seen[beside] && dry(beside) {
                        seen[beside] = true;
                        open.push(beside);
                    }
                }
            }
            if (size as f64) * spacing * spacing < ISLAND_MOST {
                islands += 1;
            }
        }
        islands
    }

    /// The share of the samples `holds` holds for.
    fn share(&self, holds: impl Fn(&Sample) -> bool) -> f64 {
        let (held, all) = self
            .samples()
            .fold((0usize, 0usize), |(held, all), sample| {
                (held + usize::from(holds(&sample)), all + 1)
            });
        held as f64 / all as f64
    }
}
