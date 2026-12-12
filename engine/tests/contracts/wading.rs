use engine::core::ground::{GroundSize, LiquidSurface};
use engine::core::math::Rng;
use engine::core::units::Meters;
use engine::systems::area::{self, AreaDef, AreaModule, PropPlacement};
use serde_json::json;
use testkit::{Game, HEIGHTS, Map, path};

const WIDTH: u32 = 97;
const HEIGHT: u32 = 68;
/// Where the scatters lie across the shore, clear of where the hero comes in.
const STREWN_FROM: f64 = 2.0;
const STREWN_DOWN: f64 = 64.0;
/// Where the liquid's edge lies across the shore, and how far past it the liquid deepens by a metre.
const SHORE: f64 = 16.0;
const DEEPENS_OVER: f64 = 24.0;
const CLUMPS: f64 = 4.0;
const DEEPEST: f64 = 2.0;
const ASHORE: f64 = 0.3;
const STREWN: f64 = 1.9;
/// How wide the squares are that each strew is split into, a scatter of its own seed each, as many
/// as a scatter may strew.
const TILE: f64 = 16.0;
const CELL: f64 = 2.0;

/// Plants keep out of the liquid unless they wade. Those that wade grow in it in clumps, fewer as
/// it deepens and none past their deepest, and thinly on the dry ground beside it; and their
/// clumps lie by place alone, so the scatters a strew of them is split into join up, and two strews clump alike whatever
/// their seeds.
#[test]
fn only_plants_that_wade_grow_in_liquid_in_clumps_that_thin_as_it_deepens() {
    let seed = testkit::drawn_seed();
    let mut rng = Rng::new(seed);
    let size = GroundSize {
        width: WIDTH,
        height: HEIGHT,
    };
    let liquid = LiquidSurface::from_fn(size, HEIGHTS, |column, _| {
        Meters(depth_at(f64::from(column) / 2.0))
    });
    let tiles = (0..(f64::from(WIDTH - 1) / TILE) as u32).flat_map(|column| {
        (0..(STREWN_DOWN / TILE) as u32).map(move |row| {
            json!({
                "x": f64::from(column) * TILE,
                "y": STREWN_FROM + f64::from(row) * TILE,
                "w": TILE,
                "h": TILE,
            })
        })
    });
    let strew = |prop: &str, rng: &mut Rng, wading: &serde_json::Value| {
        tiles
            .clone()
            .map(|region| {
                let mut scatter = json!({
                    "type": "scatter",
                    "props": [path("prop", prop)],
                    "region": region,
                    "per_square_meter": STREWN,
                    "seed": rng.rand_range(0..u32::MAX),
                });
                if !wading.is_null() {
                    scatter["wading"] = wading.clone();
                }
                scatter
            })
            .collect::<Vec<_>>()
    };
    let wading = json!({ "clumps": CLUMPS, "deepest": DEEPEST, "ashore": ASHORE });
    let strews = [
        strew("grass", &mut rng, &serde_json::Value::Null),
        strew("reed", &mut rng, &wading),
        strew("reed", &mut rng, &wading),
    ];
    let each = strews[0].len();
    let scene = json!(strews.concat());
    let content = Game::new()
        .prop("grass", json!({ "type": "circle", "radius": 0.05 }))
        .prop("reed", json!({ "type": "circle", "radius": 0.05 }))
        .area("shore", &Map::open(WIDTH as usize, HEIGHT as usize), scene)
        .liquid("shore", &liquid)
        .hero("shore", 1.0, 1.0)
        .load();
    let id = content
        .by_path::<AreaDef>(&path("area", "shore"))
        .expect("the shore loads");
    let shore = area::load(&content, id);
    let scatters: Vec<_> = area::placed(&content, id)
        .iter()
        .filter_map(|placed| match &placed.module {
            AreaModule::Scatter(scatter) => Some(scatter),
            _ => None,
        })
        .collect();
    let strewn: Vec<Vec<PropPlacement>> = scatters
        .chunks(each)
        .map(|strew| {
            strew
                .iter()
                .flat_map(|scatter| scatter.expand(&shore.scatter_clearing))
                .collect()
        })
        .collect();
    let [grass, reeds, more_reeds] = &strewn[..] else {
        panic!("the shore holds three strews");
    };
    let depth = |placed: &PropPlacement| depth_at(placed.at.x);

    assert!(
        grass.iter().all(|placed| depth(placed) <= 0.0),
        "grass grows on dry ground alone (test seed {seed})"
    );
    assert!(
        !grass.is_empty(),
        "grass grows on the dry ground (test seed {seed})"
    );
    assert!(
        reeds.iter().all(|placed| depth(placed) < DEEPEST),
        "no reed grows past its deepest (test seed {seed})"
    );
    let per_square_meter = |shallowest: f64, deepest: f64| {
        let (from, to) = (
            SHORE + shallowest * DEEPENS_OVER,
            SHORE + deepest * DEEPENS_OVER,
        );
        let count = reeds
            .iter()
            .filter(|placed| (from..to).contains(&placed.at.x))
            .count();
        count as f64 / ((to - from) * STREWN_DOWN)
    };
    let (shallow, deep) = (per_square_meter(0.0, 1.0), per_square_meter(1.0, DEEPEST));
    assert!(
        deep < shallow,
        "reeds grow fewer in deep liquid, {deep:.2} per m², than in shallow, {shallow:.2} (test seed {seed})"
    );
    let ashore =
        reeds.iter().filter(|placed| depth(placed) <= 0.0).count() as f64 / (SHORE * STREWN_DOWN);
    assert!(
        ashore > 0.0 && ashore < shallow,
        "reeds grow on the dry ground beside the liquid, more thinly, {ashore:.2} per m², than in its shallows, {shallow:.2} (test seed {seed})"
    );

    let wet_cells = cells(SHORE, SHORE + DEEPENS_OVER);
    let holding = |strewn: &[PropPlacement]| {
        wet_cells
            .iter()
            .map(|&(x, y)| {
                strewn.iter().any(|placed| {
                    (x..x + CELL).contains(&placed.at.x) && (y..y + CELL).contains(&placed.at.y)
                })
            })
            .collect::<Vec<bool>>()
    };
    let (held, held_too) = (holding(reeds), holding(more_reeds));
    let bare = held.iter().filter(|held| !**held).count() as f64 / held.len() as f64;
    assert!(
        (0.1..0.9).contains(&bare),
        "reeds in the shallows grow in clumps, leaving bare liquid between: {:.0}% of {CELL} m squares bare, where an even strew of {STREWN} per m² leaves next to none (test seed {seed})",
        bare * 100.0
    );
    let alike =
        held.iter().zip(&held_too).filter(|(a, b)| a == b).count() as f64 / held.len() as f64;
    assert!(
        alike > 0.8,
        "two scatters of reeds clump in the same places whatever their seeds: {:.0}% of squares alike, where clumps of each seed's own would leave about 60% (test seed {seed})",
        alike * 100.0
    );
}

/// How deep the liquid lies `x` metres across the shore, below nothing on the dry ground.
fn depth_at(x: f64) -> f64 {
    (x - SHORE) / DEEPENS_OVER
}

/// The corners of the squares `CELL` across over the shore from `from` to `to` metres across.
fn cells(from: f64, to: f64) -> Vec<(f64, f64)> {
    let across = ((to - from) / CELL) as u32;
    let down = (STREWN_DOWN / CELL) as u32;
    (0..across)
        .flat_map(|column| {
            (0..down).map(move |row| {
                (
                    from + f64::from(column) * CELL,
                    STREWN_FROM + f64::from(row) * CELL,
                )
            })
        })
        .collect()
}
