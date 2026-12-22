use std::ops::ControlFlow;
use std::sync::Arc;

use engine::core::content::{Content, FolderReader};
use engine::core::ground::Air;
use engine::core::ground::{
    GroundSize, Heightfield, Level, LiquidLevel, LiquidSurface, PaintMap, TILE_PIXELS, TileKey,
};
use engine::core::units::{Celsius, Meters};
use engine::systems::area::landform::{AreaLand, LandStage, NamedLand};
use engine::systems::area::{self, Area, AreaDef, AreaModule};
use engine::systems::population::Lives;
use serde_json::{Value, json};
use testkit::{Game, Map, POND, path};

/// Generating a land file lays its sea, its ranges and its grounds as weather would: the sea covers
/// the share of the area the file gives it, small islands lie scattered over it, the ranges rise
/// toward the peaks it gives them, snow lies on their tops and only where the climate is cold
/// enough to hold it, and the sea floor is sand or gravel. Its ground holds its liquids: no sample without liquid lies under the
/// surface of a river, a lake or the sea beside it, where the liquid would stand as a wall. And
/// the same file generates the same land every time, whatever land was generated over the area before.
#[test]
fn generating_land_lays_its_sea_ranges_and_grounds_as_weather_would_the_same_every_time() {
    let content = isle().load();
    let land = Generated::of(&content);
    let below_sea = land.share(|sample| sample.ground < SEA_LEVEL);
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
        if sample.ground < SEA_LEVEL - 1.0 {
            assert!(
                sample
                    .liquid
                    .is_some_and(|liquid| liquid >= SEA_LEVEL - 0.01),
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
    let wet = land.share(|sample| sample.liquid.is_some() && sample.ground >= SEA_LEVEL);
    assert!(wet > 0.0, "rivers and lakes lie on the land");
    let unheld = land.unheld();
    assert_eq!(
        unheld, 0,
        "{unheld} samples hold liquid over the ground of a dry sample beside them"
    );
    let islands = land.islands();
    assert!(
        islands >= ISLANDS_LEAST,
        "{islands} small islands lie scattered over the sea, of at least {ISLANDS_LEAST}"
    );
    let again = isle().load();
    let again = Generated::of(&again);
    assert!(
        land.samples().eq(again.samples()),
        "the same file generates the same land"
    );
    let over_another = isle_over_another().load();
    let over_another = Generated::of(&over_another);
    let stale = land
        .samples()
        .zip(over_another.samples())
        .filter(|(alone, over)| alone != over)
        .count();
    assert_eq!(
        stale, 0,
        "{stale} samples of a land generated over another's differ from the land generated alone"
    );
}

/// A generation lays shoals in the liquids whose land file asks for them: the beds of a share of its
/// lakes' and rivers' samples rise toward their liquid's surface, by no more than the shoals'
/// rise, never over it and never lower than they lay, and the liquid stands where it stood. Where
/// the liquid was shallow, banks then lie close under its surface, many more than without them,
/// and still no liquid stands as a wall over dry ground beside it.
#[test]
fn generated_shoals_lay_shallow_banks_under_the_liquids_surface() {
    let plain = isle().load();
    let shoaled =
        frozen_round(Game::new().landscape("isle", ISLE, isle_air(), shoaled_land())).load();
    let (plain, shoaled) = (Generated::of(&plain), Generated::of(&shoaled));
    let (mut lifted, mut inland) = (0usize, 0usize);
    for (before, after) in plain.samples().zip(shoaled.samples()) {
        assert_eq!(
            before.liquid, after.liquid,
            "shoals leave the liquid where it stood: {before:?} against {after:?}"
        );
        assert!(
            after.ground >= before.ground && after.ground <= before.ground + SHOAL_RISE + 0.001,
            "a shoal rises over its bed by no more than its rise: {before:?} against {after:?}"
        );
        let on_land = before
            .liquid
            .is_some_and(|liquid| liquid > SEA_LEVEL + HELD_WITHIN);
        inland += usize::from(on_land);
        if after.ground > before.ground {
            assert!(
                on_land,
                "only a lake's or a river's bed is lifted: {before:?}"
            );
            assert!(
                after.liquid.is_some_and(|liquid| liquid >= after.ground),
                "a shoal stands under its liquid's surface: {after:?}"
            );
            lifted += 1;
        }
    }
    let most = (SHOAL_SHARE * inland as f64).ceil() as usize;
    assert!(
        lifted > 0 && lifted <= most,
        "{lifted} beds of {inland} lifted, of at most the {SHOAL_SHARE} share the file gives"
    );
    let banks = |land: &Generated| {
        land.samples()
            .filter(|sample| {
                sample.liquid.is_some_and(|liquid| {
                    liquid > SEA_LEVEL + HELD_WITHIN
                        && liquid > sample.ground
                        && liquid - sample.ground < SHOAL_RISE / 2.0
                })
            })
            .count()
    };
    let (plain_banks, shoaled_banks) = (banks(&plain), banks(&shoaled));
    assert!(
        shoaled_banks * 2 >= plain_banks * 3,
        "{shoaled_banks} samples lie close under the surface, against {plain_banks} without \
         shoals: half as many again at least"
    );
    let unheld = shoaled.unheld();
    assert_eq!(
        unheld, 0,
        "{unheld} samples hold liquid over dry ground beside them"
    );
}

/// Generating land over an area that holds ground of its own at a finer level keeps that ground as
/// it is, and blends the land into it: the land meets the kept ground at every edge without a
/// step, stands on its own past the blend, and lays no lake where it dips toward liquid the area
/// keeps, since what runs into that liquid drains there. Only the samples lying on the ground the
/// area holds are kept, however the level the land is generated at lines up with its tiles; and the
/// land meets that ground at the height it has where it ends, however little of it the land's
/// level samples, and under the terrain it is painted with there, which the land's own takes over
/// from within the blend.
#[test]
fn generated_land_keeps_the_ground_an_area_holds_finer_and_blends_into_it() {
    let area = kept_isle(KEPT_LEVEL, 1024, 1, KeptTile::Channelled, BLEND);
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
            area.liquid
                .value_at(KEPT_LEVEL, column, row)
                .height()
                .is_some_and(|surface| surface.0 > ground)
        })
        .count();
    assert_eq!(
        pooled, 0,
        "what runs into the kept liquid drains there: {pooled} samples round it lie under a lake"
    );
    let past_blend = (last + (2.0 * BLEND / spacing) as u32..1024 * 2)
        .map(|column| (height(column, middle) - KEPT_HEIGHT).abs())
        .fold(0.0, f64::max);
    assert!(
        past_blend >= 2.0,
        "past the blend the land stands on its own, rising {past_blend} m off the kept ground at \
         most"
    );

    let coarse = kept_isle(
        COARSE_LEVEL,
        COARSE_SIDE,
        COARSE_TILE,
        KeptTile::Level,
        BLEND,
    );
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
            let generated = coarse
                .heights
                .value_at(COARSE_LEVEL, column, row)
                .meters()
                .0;
            assert!(
                generated >= KEPT_HEIGHT - 0.5,
                "the land is generated at ({column}, {row}) off the ground the area holds, not kept \
                 at the {generated} m it says nothing of"
            );
        }
    }

    let turf = |column: u32, row: u32| area.paint.value_at(KEPT_LEVEL, column, row) == TURF;
    let beside = (raised_first..raised_last)
        .filter(|&row| turf(raised_first - 1, row))
        .count();
    assert!(
        beside * 10 >= (raised_last - raised_first) as usize * 9,
        "the land beside the kept ground lies under the terrain that ground is painted with: \
         {beside} of the {} pixels along its western edge",
        raised_last - raised_first
    );
    let far = raised_first - reach - 1;
    let past = (raised_first..raised_last)
        .filter(|&row| turf(far, row))
        .count();
    assert_eq!(
        past,
        0,
        "and past the blend under its own: {past} pixels {} m out are painted as the kept ground",
        f64::from(raised_first - far) * TileKey::spacing(KEPT_LEVEL).0
    );

    let tilted = kept_isle(
        COARSE_LEVEL,
        COARSE_SIDE,
        COARSE_TILE,
        KeptTile::Tilted,
        WIDE_BLEND,
    );
    let (west_of, south_edge) = (
        (COARSE_TILE * TILE_PIXELS) >> COARSE_LEVEL,
        ((COARSE_TILE + 1) * TILE_PIXELS) >> COARSE_LEVEL,
    );
    let beside = tilted
        .heights
        .value_at(COARSE_LEVEL, west_of, south_edge)
        .meters()
        .0;
    assert!(
        (beside - (KEPT_HEIGHT - TILT)).abs() <= 1.0,
        "the land beside the kept ground's western edge stands {beside} m, at the {} m that edge \
         lies, though the only sample the land's level has of that ground lies {TILT} m higher",
        KEPT_HEIGHT - TILT
    );
}

/// Generating land floods ground an area keeps under the sea's level only where the sea reaches
/// it: a pit dug in the kept ground inland holds no sea and is no way out to the sea for the
/// land's liquid, whether the land laid nothing over it before or a lake, as generating it again
/// finds it; one dug on the coast the sea floods.
#[test]
fn generated_land_floods_ground_kept_under_the_seas_level_only_where_the_sea_reaches() {
    for (tile, lies, kept, reached) in [
        (
            SUNK_TILE,
            KeptTile::Sunk,
            "inland with nothing laid over it",
            false,
        ),
        (
            SUNK_TILE,
            KeptTile::SunkUnderLake,
            "inland under a lake laid before",
            false,
        ),
        (0, KeptTile::Sunk, "on the coast", true),
    ] {
        let area = kept_isle(KEPT_LEVEL, SUNK_SIDE, tile, lies, BLEND);
        let middle = (tile * TILE_PIXELS + TILE_PIXELS / 2) >> KEPT_LEVEL;
        let surface = area
            .liquid
            .value_at(KEPT_LEVEL, middle, middle)
            .height()
            .map(|surface| surface.0);
        let sea = surface.is_some_and(|surface| (surface - SEA_LEVEL).abs() <= HELD_WITHIN);
        assert_eq!(
            sea, reached,
            "the pit the isle keeps {kept} under the sea's level holds liquid at {surface:?}"
        );
    }
}

/// How the tile an isle keeps lies, painted [`TURF`] all over: level at the kept height; level
/// with a channel of liquid sunk under it from its middle out across its western edge; falling
/// from the kept height along its eastern edge to [`TILT`] under it along its western; or sunk
/// to [`SUNK_HEIGHT`], under the sea's level, on an isle whose sea lies round its edges, the
/// land's level holding nothing over it yet or a lake [`FLOODED_OVER`] the sea's level.
#[derive(Clone, Copy, PartialEq)]
enum KeptTile {
    Level,
    Channelled,
    Tilted,
    Sunk,
    SunkUnderLake,
}

/// An isle `side` metres wide, generated at `level` round the one finest tile it holds, the
/// `tile`th each way, lying as `lies` has it, the land blending into it over `blend` metres.
fn kept_isle(level: u8, side: u32, tile: u32, lies: KeptTile, blend: f64) -> Arc<Area> {
    let size = GroundSize {
        width: side,
        height: side,
    };
    let (first, last) = (tile * TILE_PIXELS, (tile + 1) * TILE_PIXELS);
    let middle = (first + last) / 2;
    let channel = lies == KeptTile::Channelled;
    let mut kept = Heightfield::new(size, testkit::HEIGHTS);
    let mut liquid = LiquidSurface::dry(size, testkit::HEIGHTS);
    for row in first..=last {
        for column in first..=last {
            if channel && column <= middle && row.abs_diff(middle) <= CHANNEL_HALF {
                kept.set_sample(column, row, Meters(KEPT_HEIGHT - 2.0 * CHANNEL_DEPTH));
                liquid.put_on(
                    0,
                    column,
                    row,
                    LiquidLevel::of(Meters(KEPT_HEIGHT - CHANNEL_DEPTH)),
                );
            } else if matches!(lies, KeptTile::Sunk | KeptTile::SunkUnderLake) {
                kept.set_sample(column, row, Meters(SUNK_HEIGHT));
            } else if lies == KeptTile::Tilted {
                let west = f64::from(last - column) / f64::from(last - first);
                kept.set_sample(column, row, Meters(KEPT_HEIGHT - TILT * west));
            } else {
                kept.set_sample(column, row, Meters(KEPT_HEIGHT));
            }
        }
    }
    let game = Game::new()
        .area_of_size("isle", size, &Map::open(32, 32), json!([]))
        .ground("isle", &kept);
    if lies == KeptTile::SunkUnderLake {
        let lake = LiquidLevel::of(Meters(SEA_LEVEL + FLOODED_OVER));
        for row in first >> level..=last >> level {
            for column in first >> level..=last >> level {
                liquid.put_on(level, column, row, lake);
            }
        }
    }
    let game = if channel || lies == KeptTile::SunkUnderLake {
        game.liquid("isle", &liquid)
    } else {
        game
    };
    let mut paint = PaintMap::plain(size);
    paint.put_block(0, (first, first), TILE_PIXELS, TILE_PIXELS, |_, _| {
        Some(TURF)
    });
    let game = game.tiles("isle", area::PAINT, &paint);
    let sea = matches!(lies, KeptTile::Sunk | KeptTile::SunkUnderLake).then(|| {
        json!({
            "liquid": path("liquid", POND), "share": SUNK_SEA_SHARE, "level": SEA_LEVEL,
            "depth": 20.0, "lands": 2000.0, "edges": SUNK_SEA_EDGES,
        })
    });
    let content = game
        .land("isle", design(json!({
            "level": level,
            "relief": { "lowlands": LAND_HEIGHT, "rolling": 0.0, "swells": 220.0, "ranges": 0.0, "apart": 640.0, "peaks": 0.0, "ridges": 200.0, "warp": 0.0 },
            "lakes": { "liquid": path("liquid", POND), "deeper_than": 0.5 },
            "sea": sea,
            "wear": { "rain": 0.0, "rest": 38.0 },
            "blend": blend,
        })))
        .generated("isle")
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
/// kilometre up; the warmth the testkit's grounds lay snow under, the warmth its liquid freezes
/// under, and how far the fray wanders the warmth either way.
const SEA_SHARE: f64 = 0.3;
/// The shoals a generation lays in the isle's lakes and rivers: how far across, their share of each
/// liquid, and how far they rise over their beds and lie under the surface at the most.
const SHOAL_ACROSS: f64 = 400.0;
const SHOAL_SHARE: f64 = 0.25;
const SHOAL_RISE: f64 = 2.0;
const SEA_LEVEL: f64 = 0.0;
const LOWLANDS: f64 = 150.0;
const PEAKS: f64 = 2_800.0;
const NORTH: f64 = -6.0;
const SOUTH: f64 = 14.0;
const LAPSE: f64 = 6.5;
const SNOW_WARMTH: f64 = -2.0;
const FRAY_WARMTH: f64 = 1.5;
/// How many small islands, each under a square kilometre, the isle's sea holds at the least.
const ISLANDS_LEAST: usize = 3;
/// How far under a surface beside it dry ground may lie and still hold it: what a height loses
/// kept to the millimetre.
const HELD_WITHIN: f64 = 0.01;
const ISLAND_MOST: f64 = 1.0e6;
/// The level land is generated at round finer ground an area holds, the height it holds that ground
/// at, how deep a channel of its liquid runs and how far it is sunk under the rest, how many
/// samples it reaches either side of its middle, how high the land lies round it, and how far out
/// the land blends into it. And an area generated at a level coarser than its tiles, so wide, holding
/// the tile so many tiles in each way, which its samples don't line up with; a blend wide enough
/// to reach that level's samples, and how far a tilted tile's western edge lies under its
/// eastern.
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
const WIDE_BLEND: f64 = 4096.0;
/// The place among a declared area's terrains of its turf, which the land lays nowhere.
const TURF: u8 = 0;
const TILT: f64 = 8.0;
/// An isle wide enough that a tile in its middle lies well inland of a sea held round its edges
/// so far in, covering so much of it, and how far under the sea's level the tile is dug there.
const SUNK_SIDE: u32 = 4096;
const SUNK_TILE: u32 = 3;
const SUNK_SEA_EDGES: f64 = 150.0;
const SUNK_SEA_SHARE: f64 = 0.15;
const SUNK_HEIGHT: f64 = SEA_LEVEL - 5.0;
const FLOODED_OVER: f64 = 3.0;

/// Generating a land tells each of its stages as it begins and can be stopped at any of them:
/// stopped, it leaves the area just as it was, and let run, it lays the land. A recipe that can't
/// be generated is refused before any of it begins, with the file to mend.
#[test]
fn generating_a_land_stopped_at_any_stage_leaves_the_area_as_it_was() {
    let reader_of = |game: &Game| FolderReader::new(game.registry(), Arc::new(game.folder()));
    let game = isle();
    let reader = reader_of(&game);
    let area_path = path("area", "isle");
    let area: AreaDef = reader.read(&area_path).expect("the isle reads");
    let named = NamedLand::of(&reader, &area).expect("the isle names a land");
    let files = |area: &AreaDef| {
        reader
            .write(&area_path, area)
            .expect("the isle writes")
            .files
    };
    let before = files(&area);
    let last = LandStage::ALL.len() - 1;
    for stop in [0, last / 2, last] {
        let mut stopped = area.clone();
        let mut told = Vec::new();
        let flow = named.generate(&mut stopped, &mut |stage| {
            told.push(stage);
            if stage == LandStage::ALL[stop] {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        assert!(flow.is_break() && told == LandStage::ALL[..=stop]);
        assert!(
            files(&stopped) == before,
            "stopped as {:?} begins, the area is as it was",
            LandStage::ALL[stop]
        );
    }
    let mut again = area.clone();
    again.land = again.land.map(|land| AreaLand {
        seed: land.seed + 1,
        ..land
    });
    let reseeded = NamedLand::of(&reader, &again).expect("the isle names a land");
    assert!(
        reseeded
            .generate(&mut again, &mut |_| ControlFlow::Continue(()))
            .is_continue()
            && files(&again) != before,
        "let run, it lays the land"
    );

    let unmade = isle().edit("land", "isle", |land| {
        land["grounds"][0]["terrain"] = json!(path("terrain", "heath"));
    });
    let refused = NamedLand::of(&reader_of(&unmade), &area)
        .err()
        .expect("a recipe naming a terrain the game lacks is refused");
    assert_eq!(refused.file, Some(path("land", "isle")), "{}", refused.why);
}

/// The level of its ground the isle is generated at.
const LEVEL: u8 = 7;

/// An isle 40 km wide generated from a land file: ranges, the sea round them, rivers and lakes.
fn isle() -> Game {
    frozen_round(Game::new().landscape("isle", ISLE, isle_air(), isle_land(3, POND)))
}

/// `game` with its isle's liquid frozen over where the air lies cold, and its hero on that ice in
/// the isle's cold corner.
fn frozen_round(game: Game) -> Game {
    game.row("liquid", "ice", {
        let mut ice = testkit::still_liquid("Ice");
        ice["footing"] = json!({ "type": "solid" });
        ice
    })
    .edit("liquid", POND, |sea| {
        sea["freezes"] = json!({ "below": ICE_BELOW, "into": path("liquid", "ice") });
    })
    .hero("isle", 2.0, 2.0)
}

/// A recipe lists what lives on its land, and generating lays each over the whole of the area: what
/// the generation before laid goes with it, so a recipe changed and generated again leaves the area with
/// what it lists now, each once.
#[test]
fn generating_lays_the_populations_a_recipe_lists_over_the_whole_area_in_place_of_those_before() {
    let moor = GroundSize {
        width: 2048,
        height: 2048,
    };
    let land = |populations: &[&str]| {
        let listed: Vec<String> = (populations.iter())
            .map(|name| path("population", name))
            .collect();
        design(json!({
            "level": 4,
            "relief": { "lowlands": 20.0, "rolling": 0.0, "swells": 220.0, "ranges": 0.0, "apart": 640.0, "peaks": 0.0, "ridges": 200.0, "warp": 0.0 },
            "wear": { "rain": 0.0, "rest": 38.0 },
            "populations": listed,
        }))
    };
    let lives = |npc: &str| json!({ "spawns": [{ "type": "npc", "npc": path("npc", npc) }], "per_square_km": 4.0 });
    let content = Game::new()
        .npc("gull", 5.0, json!([]))
        .npc("crab", 5.0, json!([]))
        .population("gulls", lives("gull"))
        .population("crabs", lives("crab"))
        .landscape("moor", moor, isle_air(), land(&["gulls"]))
        .land("moor", land(&["crabs", "gulls"]))
        .generated("moor")
        .hero("moor", 2.0, 2.0)
        .load();
    let id = content
        .by_path::<AreaDef>(&path("area", "moor"))
        .expect("the moor loads");
    let laid: Vec<&str> = area::placed(&content, id)
        .iter()
        .filter_map(|placed| match &placed.module {
            AreaModule::Population(Lives::Everywhere { population }) => {
                Some(population.path(&content))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        laid,
        [path("population", "crabs"), path("population", "gulls")]
    );
}

/// How cold the air lies where the isle's sea lies frozen over, which the isle's hero stands on.
const ICE_BELOW: f64 = -3.0;

/// The isle generated over an area a land of another seed, laying another liquid, was generated over.
fn isle_over_another() -> Game {
    frozen_round(
        Game::new()
            .row("liquid", TARN, testkit::still_liquid("Tarn"))
            .landscape("isle", ISLE, isle_air(), isle_land(4, TARN))
            .land("isle", isle_land(3, POND))
            .generated("isle"),
    )
}

const ISLE: GroundSize = GroundSize {
    width: 40_000,
    height: 40_000,
};
const TARN: &str = "tarn";

fn isle_air() -> Air {
    Air {
        warmth: Celsius(NORTH as f32),
        lapse: Celsius(LAPSE as f32),
    }
}

/// The isle's land file of `seed`, its sea, rivers and lakes all the liquid `liquid`.
fn isle_land(seed: u32, liquid: &str) -> Value {
    design(json!({
        "seed": seed,
        "level": LEVEL,
        "relief": {
            "lowlands": LOWLANDS, "rolling": 120.0, "ranges": 0.4, "peaks": PEAKS,
            "ridges": 9000.0, "apart": 28800.0, "swells": 9900.0, "warp": 3000.0,
        },
        "sea": { "liquid": path("liquid", liquid), "share": SEA_SHARE, "level": SEA_LEVEL, "depth": 300.0, "lands": 30000.0, "islands": { "across": 1500.0, "scatter": 0.4 } },
        "rivers": { "liquid": path("liquid", liquid), "gathers": 60.0, "depth": 1.5, "cuts": 12.0, "deepest": 200.0 },
        "lakes": { "liquid": path("liquid", liquid), "deeper_than": 3.0 },
        "climate": { "warmth": { "north_west": NORTH, "north_east": NORTH, "south_west": SOUTH, "south_east": SOUTH }, "damp": 20000.0, "shadow": 1500.0, "soaks": 400.0 },
    }))
}

/// The isle's land file with shoals in its lakes and rivers.
fn shoaled_land() -> Value {
    let mut land = isle_land(3, POND);
    let shoals = json!({ "across": SHOAL_ACROSS, "share": SHOAL_SHARE, "rise": SHOAL_RISE });
    land["lakes"]["shoals"] = shoals.clone();
    land["rivers"]["shoals"] = shoals;
    land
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

/// The land of the isle at the level it was generated at.
struct Generated<'a> {
    content: &'a Content,
    area: Arc<Area>,
    level: u8,
}

/// A sample of generated land: its ground's height, its liquid's, the liquid the area's map names
/// there, the name of its terrain, and how warm the isle's climate has it where it lies, or the
/// liquid over it.
#[derive(Debug, PartialEq)]
struct Sample {
    ground: f64,
    liquid: Option<f64>,
    named: String,
    terrain: String,
    warmth: f64,
}

impl<'a> Generated<'a> {
    fn of(content: &'a Content) -> Generated<'a> {
        let id = content
            .by_path::<AreaDef>(&path("area", "isle"))
            .expect("the isle loads");
        Generated {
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
                let laid =
                    self.area
                        .laid()
                        .block_at(level, (i64::from(column), i64::from(row)), 1, 1)[0];
                let terrain = self.area.terrains[usize::from(laid)].path(self.content);
                let ground = self.area.heights.value_at(level, column, row).meters().0;
                let liquid = self
                    .area
                    .liquid
                    .value_at(level, column, row)
                    .height()
                    .map(|height| height.0);
                let pixel = |sample: u32, samples: u32| sample.min(at_level(samples) - 1);
                let named = self.area.liquids[usize::from(self.area.liquid_map.value_at(
                    level,
                    pixel(column, columns),
                    pixel(row, rows),
                ))]
                .path(self.content);
                let air = self.area.climate.air.expect("the isle's air");
                let at_zero = self
                    .area
                    .warmth
                    .value_at(level, column, row)
                    .celsius()
                    .expect("the land lays the air's warmth over every sample");
                let surface = Meters(liquid.map_or(ground, |liquid| liquid.max(ground)));
                Sample {
                    ground,
                    liquid,
                    named: named.to_owned(),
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

    /// How many samples hold liquid whose surface stands over the ground of a sample beside them
    /// that holds none.
    fn unheld(&self) -> usize {
        let samples: Vec<Sample> = self.samples().collect();
        let side = (samples.len() as f64).sqrt() as i64;
        (0..samples.len())
            .filter(|&at| {
                let Some(surface) = samples[at].liquid else {
                    return false;
                };
                let (column, row) = (at as i64 % side, at as i64 / side);
                (-1..=1)
                    .flat_map(|dy| (-1..=1).map(move |dx| (column + dx, row + dy)))
                    .filter(|&(x, y)| x >= 0 && y >= 0 && x < side && y < side)
                    .map(|(x, y)| &samples[(y * side + x) as usize])
                    .any(|beside| beside.liquid.is_none() && beside.ground < surface - HELD_WITHIN)
            })
            .count()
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
