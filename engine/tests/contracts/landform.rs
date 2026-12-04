use std::sync::Arc;

use engine::core::content::Content;
use engine::core::ground::Air;
use engine::core::ground::{
    GroundSize, Heightfield, Level, TILE_PIXELS, TileKey, WaterLevel, WaterSurface,
};
use engine::core::units::{Celsius, Meters};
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
/// it is, and blends the land into it: the land meets the kept ground at every edge without a
/// step, stands on its own past the blend, and lays no lake where it dips toward water the area
/// keeps, since what runs into that water drains there. Only the samples lying on the ground the
/// area holds are kept, however the level the land is raised at lines up with its tiles.
#[test]
fn raised_land_keeps_the_ground_an_area_holds_finer_and_blends_into_it() {
    let area = kept_isle(KEPT_LEVEL, 1024, 1, true);
    let spacing = TileKey::spacing(0).0;
    let (first, last) = (TILE_PIXELS, 2 * TILE_PIXELS);
    let height = |column: u32, row: u32| area.heights.value_at(0, column, row).meters().0;
    let middle = (first + last) / 2;
    for (column, row) in [(first, first), (last, first), (middle, last)] {
        assert_eq!(
            height(column, row),
            KEPT_HEIGHT,
            "the ground the area holds stands at sample ({column}, {row})"
        );
    }
    for (column, row) in [(middle, first - 1), (last + 1, middle), (middle, last + 1)] {
        let beside = height(column, row);
        assert!(
            (beside - KEPT_HEIGHT).abs() <= 1.0,
            "the land meets the kept ground without a step: {beside} m at ({column}, {row}) \
             beside its {KEPT_HEIGHT} m"
        );
    }
    let shift = KEPT_LEVEL;
    let (raised_first, raised_last) = (first >> shift, last >> shift);
    let reach = (2.0 * BLEND / TileKey::spacing(KEPT_LEVEL).0) as u32;
    let pooled = (raised_first - reach..=raised_last + reach)
        .flat_map(|row| {
            (raised_first - reach..=raised_last + reach).map(move |column| (column, row))
        })
        .filter(|&(column, row)| {
            !(raised_first..=raised_last).contains(&column)
                || !(raised_first..=raised_last).contains(&row)
        })
        .filter(|&(column, row)| {
            let ground = area.heights.value_at(KEPT_LEVEL, column, row).meters().0;
            area.water
                .value_at(KEPT_LEVEL, column, row)
                .height()
                .is_some_and(|surface| surface.0 > ground)
        })
        .count();
    assert_eq!(
        pooled, 0,
        "what runs into the kept water drains there: {pooled} samples round it lie under a lake"
    );
    let past_blend = (last + (2.0 * BLEND / spacing) as u32..1024 * 2)
        .map(|column| (height(column, middle) - KEPT_HEIGHT).abs())
        .fold(0.0, f64::max);
    assert!(
        past_blend >= 2.0,
        "past the blend the land stands on its own, rising {past_blend} m off the kept ground at \
         most"
    );

    let coarse = kept_isle(COARSE_LEVEL, COARSE_SIDE, COARSE_TILE, false);
    let on_tile = |sample: u32| {
        let at = f64::from(sample) * TileKey::spacing(COARSE_LEVEL).0;
        let (from, to) = (
            f64::from(COARSE_TILE) * TILE_SIDE,
            f64::from(COARSE_TILE + 1) * TILE_SIDE,
        );
        (from..=to).contains(&at)
    };
    let around = ((COARSE_TILE * TILE_PIXELS) >> COARSE_LEVEL).saturating_sub(2)
        ..=(((COARSE_TILE + 1) * TILE_PIXELS) >> COARSE_LEVEL) + 2;
    for row in around.clone() {
        for column in around.clone() {
            if on_tile(column) && on_tile(row) {
                continue;
            }
            let raised = coarse
                .heights
                .value_at(COARSE_LEVEL, column, row)
                .meters()
                .0;
            assert!(
                raised >= KEPT_HEIGHT - 0.5,
                "the land is raised at ({column}, {row}) off the ground the area holds, not kept \
                 at the {raised} m it says nothing of"
            );
        }
    }
}

/// An isle `side` metres wide, raised at `level` round the one finest tile it holds, the
/// `tile`th each way: its ground at the kept height, with a channel of water sunk under it from
/// its middle out across its western edge where `channel` says so.
fn kept_isle(level: u8, side: u32, tile: u32, channel: bool) -> Arc<Area> {
    let size = GroundSize {
        width: side,
        height: side,
    };
    let (first, last) = (tile * TILE_PIXELS, (tile + 1) * TILE_PIXELS);
    let middle = (first + last) / 2;
    let mut kept = Heightfield::new(size, testkit::HEIGHTS);
    let mut water = WaterSurface::dry(size, testkit::HEIGHTS);
    for row in first..=last {
        for column in first..=last {
            if channel && column <= middle && row.abs_diff(middle) <= CHANNEL_HALF {
                kept.set_sample(column, row, Meters(KEPT_HEIGHT - 2.0 * CHANNEL_DEPTH));
                water.put_on(
                    0,
                    column,
                    row,
                    WaterLevel::of(Meters(KEPT_HEIGHT - CHANNEL_DEPTH)),
                );
            } else {
                kept.set_sample(column, row, Meters(KEPT_HEIGHT));
            }
        }
    }
    let game = Game::new()
        .area_of_size("isle", size, &Map::open(32, 32), json!([]))
        .ground("isle", &kept);
    let game = if channel {
        game.water("isle", &water)
    } else {
        game
    };
    let content = game
        .land("isle", design(json!({
            "level": level,
            "relief": { "lowlands": LAND_HEIGHT, "rolling": 0.0, "swells": 220.0, "ranges": 0.0, "apart": 640.0, "peaks": 0.0, "ridges": 200.0, "warp": 0.0 },
            "lakes": { "water": path("water", POND), "deeper_than": 0.5 },
            "wear": { "rain": 0.0, "rest": 38.0 },
            "blend": BLEND,
        })))
        .raised("isle")
        .hero("isle", 2.0, 2.0)
        .load();
    let id = content
        .by_path::<AreaDef>(&path("area", "isle"))
        .expect("the isle loads");
    area::picture(&content, area::Pictured::Area(id), area::Kept::All)
        .expect("the isle is pictured")
        .area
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
/// The level land is raised at round finer ground an area holds, the height it holds that ground
/// at, how deep a channel of its water runs and how far it is sunk under the rest, how many
/// samples it reaches either side of its middle, how high the land lies round it, and how far out
/// the land blends into it. And an area raised at a level coarser than its tiles, so wide, holding
/// the tile so many tiles in each way, which its samples don't line up with.
const KEPT_LEVEL: u8 = 2;
const KEPT_HEIGHT: f64 = 3.0;
const CHANNEL_DEPTH: f64 = 1.0;
const CHANNEL_HALF: u32 = 12;
const LAND_HEIGHT: f64 = 12.0;
const BLEND: f64 = 40.0;
const COARSE_LEVEL: u8 = 10;
const COARSE_SIDE: u32 = 262_144;
const COARSE_TILE: u32 = 3;
const TILE_SIDE: f64 = 256.0;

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
        Air {
            warmth: Celsius(NORTH as f32),
            lapse: Celsius(LAPSE as f32),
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
            "climate": { "warmth": { "north_west": NORTH, "north_east": NORTH, "south_west": SOUTH, "south_east": SOUTH }, "damp": 20000.0, "shadow": 1500.0, "soaks": 400.0 },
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
        "climate": { "warmth": { "north_west": 12.0, "north_east": 12.0, "south_west": 12.0, "south_east": 12.0 }, "damp": 20000.0, "shadow": 1500.0, "soaks": 400.0 },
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
                let air = self.area.climate.air.expect("the isle's air");
                let at_zero = self
                    .area
                    .warmth
                    .value_at(level, column, row)
                    .celsius()
                    .expect("the land lays the air's warmth over every sample");
                let surface = Meters(water.map_or(ground, |water| water.max(ground)));
                Sample {
                    ground,
                    water,
                    warmth: f64::from(air.warmth(Some(at_zero), surface).0),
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
