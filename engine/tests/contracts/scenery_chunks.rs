use bevy::color::LinearRgba;
use engine::core::ground::{
    ClumpField, Clumps, GroundSize, Heightfield, LaidGround, LiquidSurface, MadeTerrains, PaintMap,
    SAMPLES_PER_METER, WarmthMap,
};
use engine::core::math::{Pos, Rect, Rng, Size};
use engine::core::render::world::cover::{CHUNK_CELLS, Spread};
use engine::core::units::{GROUND_ORIGIN, MeterSize, Meters};
use engine::core::work::NoFrames;
use engine::systems::area::prop::{PropDef, Scatter, SizeRange, Strewn};
use engine::systems::area::scenery::expand::{
    LaidChunk, PaintChunk, SceneryChunk, StrewnCover, patch_strewn_in, strewn_in,
};
use engine::systems::area::{self, AreaDef, LaidModule, PropPlacement};
use serde_json::json;
use testkit::{Game, HEIGHTS, Map, box_footprint, path, round_footprint};

const GROUND: GroundSize = GroundSize {
    width: 160,
    height: 160,
};
const SCATTERS: usize = 20;
const PLACED: usize = 30;
const AREA_SCATTERS: usize = 20;
/// Where the hero stands, and how wide the strip beside it is that no drawn region reaches: the
/// start must be walkable on any seed, and a rock drawn onto it made the game refuse to load.
const START: (f64, f64) = (1.0, 1.0);
const CLEAR: u32 = 4;

/// A chunk's scenery is worked out from the chunk alone: the props an area stands in a chunk, and
/// those a scatter strews there clear of the ground the area's placed props take, come out the same, bit for bit and in order, as the whole area's
/// or the whole scatter's that stand there, every prop in one chunk; and a cover's copies in a chunk
/// come out the same whatever the ground around the chunk holds, a piece that lies in drifts
/// strewing them in its drifts alone.
#[test]
fn a_chunks_scenery_is_worked_out_from_the_chunk_alone() {
    let seed = testkit::drawn_seed();
    let mut rng = Rng::new(seed);
    let ground = GROUND.bounds();
    let mut scene = Vec::new();
    for _ in 0..PLACED {
        let at = region(&mut rng, ground).center();
        scene.push(
            json!({ "type": "thing", "prop": path("prop", "rock"), "at": { "x": at.x, "y": at.y } }),
        );
    }
    for _ in 0..AREA_SCATTERS {
        let region = region(&mut rng, ground);
        scene.push(json!({
            "type": "place",
            "outlines": [testkit::box_border([
                region.origin.x, region.origin.y, region.size.width, region.size.height,
            ])],
            "scatter": {
                "props": [path("prop", "pine"), path("prop", "rock")],
                "per_square_meter": ((0.1 + f64::from(rng.rand_float()) * 0.9) * 60.0 / region.area()).min(2.0),
                "seed": seed_of(&mut rng),
            },
        }));
    }
    let content = Game::new()
        .prop("pine", round_footprint(0.5))
        .prop("rock", box_footprint(3.0, 2.0))
        .area(
            "field",
            &Map::open(GROUND.width as usize, GROUND.height as usize),
            json!(scene),
        )
        .hero("field", START.0, START.1)
        .load();
    let id = content
        .by_path::<AreaDef>(&path("area", "field"))
        .expect("the field loads");
    let field = area::load(&content, id);
    let field_ground = field.size.bounds();
    let modules = || {
        area::placed(&content, id)
            .iter()
            .map(|placed| &placed.module)
    };
    let filed = &field.sources_by_chunk;
    let whole = SceneryChunk::within(field_ground, field_ground);
    let over_the_whole = filed.sourced_props_within(&whole);
    let expanded: Vec<PropPlacement> = modules()
        .flat_map(|module| match module {
            LaidModule::Prop(prop) => vec![prop.clone()],
            LaidModule::Strewn(scatter) => scatter.expand(&field.strew_clearing).collect(),
            _ => Vec::new(),
        })
        .collect();
    let mut found = 0;
    for chunk in SceneryChunk::all(field_ground) {
        let held: Vec<_> = expanded
            .iter()
            .filter(|placed| chunk.holds(field_ground, placed.at))
            .cloned()
            .collect();
        let from_filed: Vec<_> = filed
            .sourced_props_in(chunk)
            .into_iter()
            .map(|(_, placed)| placed)
            .collect();
        assert_eq!(
            from_filed, held,
            "the sources filed by chunk stand the same props in chunk {chunk:?} (test seed {seed})"
        );
        let from_the_whole: Vec<_> = over_the_whole
            .iter()
            .filter(|(_, in_chunk, _)| *in_chunk == chunk)
            .map(|(_, _, placed)| placed.clone())
            .collect();
        assert_eq!(
            from_the_whole, held,
            "the whole ground worked out at once stands the same props in chunk {chunk:?} (test seed {seed})"
        );
        found += from_filed.len();
    }
    assert_eq!(
        found,
        expanded.len(),
        "every prop of the field lies in one chunk (test seed {seed})"
    );

    let prop = |name| {
        content
            .by_path::<PropDef>(&path("prop", name))
            .expect("the prop loads")
    };
    let props = vec![prop("pine"), prop("rock")];
    for _ in 0..SCATTERS {
        let scatter = Strewn::over(
            region(&mut rng, ground),
            Scatter {
                props: props.clone(),
                per_square_meter: rng.rand_float() * 0.2,
                size: SizeRange { min: 0.5, max: 2.0 },
                wading: None,
                seed: seed_of(&mut rng),
            },
        );
        let whole: Vec<_> = scatter.expand(&field.strew_clearing).collect();
        let mut found = 0;
        for chunk in SceneryChunk::all(ground) {
            let held: Vec<_> = whole
                .iter()
                .filter(|placed| chunk.holds(ground, placed.at))
                .cloned()
                .collect();
            let worked_out = patch_strewn_in(&scatter, &field.strew_clearing, ground, chunk);
            assert_eq!(
                worked_out, held,
                "the scatter seeded {} strews the same in chunk {chunk:?} (test seed {seed})",
                scatter.scatter.seed
            );
            found += worked_out.len();
        }
        assert_eq!(
            found,
            whole.len(),
            "every prop of the scatter seeded {} lies in one chunk (test seed {seed})",
            scatter.scatter.seed
        );
    }
    let (across, down) = (
        (ground.size.width / SceneryChunk::SIDE.0).ceil() as u32,
        (ground.size.height / SceneryChunk::SIDE.0).ceil() as u32,
    );
    assert_eq!(
        SceneryChunk::at(ground, Pos::new(ground.max_x(), ground.max_y())),
        Some(SceneryChunk {
            column: across - 1,
            row: down - 1,
        }),
        "a prop strewn onto the ground's far corner lies in its last chunk"
    );
    assert_eq!(
        SceneryChunk::at(ground, Pos::new(ground.max_x() + 0.01, ground.max_y())),
        None,
        "a point past the ground lies in no chunk"
    );
    let heights = Heightfield::from_fn(GROUND, HEIGHTS, |column, row| {
        Meters((column + row) as f64 / SAMPLES_PER_METER as f64 / 8.0)
    });
    let chunk = PaintChunk { column: 3, row: 2 };
    let (first, last) = (
        chunk.first_cell(),
        (
            chunk.first_cell().0 + CHUNK_CELLS,
            chunk.first_cell().1 + CHUNK_CELLS,
        ),
    );
    let inside = |column: u32, row: u32| {
        (first.0..last.0).contains(&column) && (first.1..last.1).contains(&row)
    };
    let checkered = |column: u32, row: u32| u8::from((column / 3 + row / 5).is_multiple_of(2));
    let paint = PaintMap::from_fn(GROUND, checkered);
    let elsewhere = PaintMap::from_fn(GROUND, |column, row| {
        if inside(column, row) {
            checkered(column, row)
        } else {
            1 - checkered(column, row)
        }
    });
    let spread = Spread {
        piece: 1,
        per_square_meter: 12.0,
        size: (0.5, 1.5),
        color: (LinearRgba::BLACK, LinearRgba::WHITE),
    };
    let cover = StrewnCover { slot: 1, seed: 9 };
    let (warmth, made) = (WarmthMap::climates(GROUND), MadeTerrains::default());
    let liquid = LiquidSurface::new(GROUND, HEIGHTS);
    let waits = NoFrames::default();
    let laid = |paint| LaidGround {
        paint,
        heights: &heights,
        warmth: &warmth,
        liquid: &liquid,
        made: &made,
    };
    let strewn = strewn_in(
        &LaidChunk::of(laid(&paint), chunk, waits.off()),
        cover,
        &spread,
        None,
    );
    assert!(!strewn.is_empty(), "the chunk's painted cells strew copies");
    assert_eq!(
        strewn,
        strewn_in(
            &LaidChunk::of(laid(&elsewhere), chunk, waits.off()),
            cover,
            &spread,
            None
        ),
        "paint outside the chunk changes nothing in it"
    );
    let bounds = chunk.bounds();
    assert!(
        strewn.iter().all(|place| { bounds.contains(place.at) }),
        "every copy stands in its chunk"
    );
    assert_ne!(
        strewn,
        strewn_in(
            &LaidChunk::of(laid(&paint), chunk, waits.off()),
            StrewnCover { seed: 10, ..cover },
            &spread,
            None,
        ),
        "another cover seed strews anew"
    );
    let drifts = ClumpField::thick(Clumps {
        across: Meters(8.0),
        open: 0.6,
        rim: 0.0,
        seed: 4,
    });
    let drifted = strewn_in(
        &LaidChunk::of(laid(&paint), chunk, waits.off()),
        cover,
        &spread,
        Some(&drifts),
    );
    assert!(
        !drifted.is_empty() && drifted.len() * 3 < strewn.len() * 2,
        "a piece lying in drifts strews fewer copies: {} of {}",
        drifted.len(),
        strewn.len()
    );
    let cell = 1.0 / f64::from(SAMPLES_PER_METER);
    let middle = |at: f64, origin: f64| origin + (((at - origin) / cell).floor() + 0.5) * cell;
    assert!(
        drifted.iter().all(|place| {
            let within = Pos::new(
                middle(place.at.x, GROUND_ORIGIN.x),
                middle(place.at.y, GROUND_ORIGIN.y),
            );
            drifts.at(within) > 0.0
        }),
        "every copy lies in a drift"
    );
}

/// A region of `ground` on its half-metre grid, so many of its edges lie on chunks' edges.
fn region(rng: &mut Rng, ground: Rect<Meters>) -> Rect<Meters> {
    let half_metres = |rng: &mut Rng, upto: u32| rng.rand_range(0..upto * 2) as f64 / 2.0;
    let origin = Pos::new(
        ground.origin.x + f64::from(CLEAR) + half_metres(rng, GROUND.width - 1 - CLEAR),
        ground.origin.y + half_metres(rng, GROUND.height - 1),
    );
    let room = ground.max() - origin;
    Rect::new(
        origin,
        Size::new(
            (half_metres(rng, 120) + 0.5).min(room.x),
            (half_metres(rng, 120) + 0.5).min(room.y),
        ),
    )
}

fn seed_of(rng: &mut Rng) -> u64 {
    (u64::from(rng.rand_range(0..u32::MAX)) << 32) | u64::from(rng.rand_range(0..u32::MAX))
}
