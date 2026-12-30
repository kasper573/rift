use engine::core::ground::{
    GROUND_TILES, GroundGrid, GroundHeight, GroundSize, GroundValue, Groundwork, Groundworks,
    Heightfield, LaidPaint, LiquidLevel, LiquidSurface, PaintMap, PaintedOver, Relief, TILE_PIXELS,
    TileKey, painted_over,
};
use engine::core::math::{Pos, Rect, Rng, Size};
use engine::core::units::{Bytes, GROUND_ORIGIN, Meters};
use engine::systems::area::{self, AreaDef};
use serde_json::json;
use testkit::{Game, HEIGHTS, Map, path};

#[test]
fn the_grounds_a_process_reads_keep_no_more_of_their_tiles_than_the_pool_may_however_many_there_are()
 {
    let size = GroundSize {
        width: 2048,
        height: 2048,
    };
    let fields: Vec<String> = (0..8).map(|field| format!("field{field}")).collect();
    let content = (fields.iter().zip(1u32..))
        .fold(Game::new(), |game, (name, slope)| {
            let heights = Heightfield::from_fn(size, HEIGHTS, |column, row| {
                Meters(f64::from((column * slope + row) % 1500) * 0.01)
            });
            (game.area_of_size(name, size, &Map::open(1, 1), json!([]))).ground(name, &heights)
        })
        .hero("field0", 1.0, 1.0)
        .load_to_play();
    let grounds: Vec<&Heightfield> = (fields.iter())
        .map(|name| {
            let id = (content.by_path::<AreaDef>(&path("area", name))).expect("the field loads");
            &area::load(&content, id).heights
        })
        .collect();

    GROUND_TILES.bound(Bytes(1));
    for ground in &grounds {
        ground
            .whole(testkit::off())
            .height_at(Pos::new(GROUND_ORIGIN.x + 700.0, GROUND_ORIGIN.y + 300.0));
    }
    let kept: Vec<usize> = grounds.iter().map(|ground| ground.held().tiles).collect();
    GROUND_TILES.bound(Bytes(0));

    assert_eq!(
        kept,
        vec![0; fields.len()],
        "a ground nobody reads any longer keeps tiles past what the pool may hold"
    );
}

/// What an edit says is kept at each level for the ground it covers there. Each level needs one small
/// patch of its own, so what is held still grows by that much a level: what is bounded is that a small
/// edit under a vast area holds less than one whole tile over all its levels together.
#[test]
fn an_edit_keeps_what_it_says_at_every_level_over_it_and_no_whole_tiles_of_them() {
    let held = |width: u32| {
        let size = GroundSize {
            width,
            height: width,
        };
        let mut ground = Heightfield::new(size, HEIGHTS);
        ground.put_block(0, (700, 700), 40, 40, |column, row| {
            Some(GroundHeight::of(Meters(f64::from(column % 5 + row % 3))))
        });
        let edited = Rect::new(
            Pos::new(GROUND_ORIGIN.x + 350.0, GROUND_ORIGIN.y + 350.0),
            Size::new(20.0, 20.0),
        );
        (ground.read_said_within(0, edited)).expect("nothing to read from files");
        (size.top(), ground.held())
    };
    let tile = Bytes(u64::from(TILE_PIXELS + 1).pow(2) * size_of::<GroundHeight>() as u64);
    let (levels, many) = held(4_000_000);
    let (fewer, few) = held(4_000);
    assert!(levels >= fewer + 8, "{levels} levels against {fewer}");
    assert!(many.tiles > few.tiles, "every level over the edit is kept");
    assert!(
        many.bytes < tile,
        "{levels} levels over an edit of 40 by 40 heights hold {:?}, a whole tile being {tile:?}",
        many.bytes
    );
}

/// A ground that goes on from an earlier one reads at every level just as one that never saw it,
/// whatever was edited between the two, however coarse, and however much of each was read.
#[test]
fn a_ground_that_goes_on_from_an_earlier_one_reads_as_one_made_anew() {
    let rough = Relief {
        detail: 500,
        roughness: 300,
        ..HEIGHTS
    };
    let heights = |by: i32| GroundHeight::of(Meters(f64::from(by % 7) * 0.5));
    let liquids = |by: i32| LiquidLevel::of(Meters(f64::from(by % 5) * 0.5));
    let outline = |from: f64, side: f64| -> Vec<Pos<Meters>> {
        [(0.0, 0.0), (side, 0.0), (side, side), (0.0, side)]
            .map(|(x, y)| Pos::new(GROUND_ORIGIN.x + from + x, GROUND_ORIGIN.y + from + y))
            .to_vec()
    };
    let floors: Vec<Groundwork> = [(20.0, 30.0), (240.0, 60.0)]
        .map(|(from, side)| Groundwork::Level {
            outline: outline(from, side),
            height: Meters(2.0),
            skirt: Meters(4.0),
            drops: false,
        })
        .to_vec();
    let floored = |heights: &Heightfield| {
        Groundworks::over(heights, &floors).map_or_else(|| heights.clone(), |works| works.heights())
    };
    let painted = |paint: &PaintMap| {
        let laid = LaidPaint {
            terrain: 5,
            over: PaintedOver::Outline(outline(200.0, 80.0)),
        };
        painted_over(paint, vec![laid])
    };
    let sized = Heightfield::resized;
    goes_on(&GroundGrid::new(WIDE, rough), heights, sized, floored);
    let sized = LiquidSurface::resized;
    goes_on(
        &GroundGrid::new(WIDE, rough),
        liquids,
        sized,
        GroundGrid::clone,
    );
    let paint = PaintMap::plain(WIDE);
    goes_on(&paint, |by| (by % 3) as u8, PaintMap::resized, painted);
}

/// What a small edit changes of the ground as played is told where the edit lies and as far as what
/// is made from it reaches, however much ground what is worked into it takes in.
#[test]
fn a_small_edit_on_ground_things_are_worked_into_is_told_no_wider_than_it_reads() {
    let size = GroundSize {
        width: 1000,
        height: 1000,
    };
    let at = |x: f64, y: f64| Pos::new(GROUND_ORIGIN.x + x, GROUND_ORIGIN.y + y);
    let floor = Groundwork::Level {
        outline: vec![
            at(300.0, 300.0),
            at(310.0, 300.0),
            at(310.0, 310.0),
            at(300.0, 310.0),
        ],
        height: Meters(2.0),
        skirt: Meters(4.0),
        drops: false,
    };
    let files = Heightfield::new(size, HEIGHTS);
    let works = Groundworks::over(&files, &[floor]).expect("a floor on the ground");
    let played = works.heights();
    let mut edited = files.clone();
    edited.put_block(0, (900, 900), 16, 16, |_, _| {
        Some(GroundHeight::of(Meters(3.0)))
    });
    let now = (played.laid_over(&files, &edited)).expect("the floor stays as it lies");
    let apart = now.apart_from(&played, |key| !now.changed(&played, key));
    let reaches = Rect::new(at(450.0, 450.0), Size::new(8.0, 8.0)).inflate(8.0, 8.0);
    assert!(!apart.is_empty(), "the edit is told");
    for told in apart {
        assert_eq!(
            told.intersection(&reaches),
            Some(told),
            "told past where the edit is read"
        );
    }
}

const WIDE: GroundSize = GroundSize {
    width: 900,
    height: 700,
};

/// What the ground is cut to and grown back from: as many levels, and fewer.
const CUT: [GroundSize; 2] = [
    GroundSize {
        width: 700,
        height: 530,
    },
    GroundSize {
        width: 500,
        height: 400,
    },
];

/// The limits the ground is held within, from what every edit lies within to what some lie past.
const HELD: [(Meters, Meters); 3] = [
    (HEIGHTS.lowest, HEIGHTS.highest),
    (HEIGHTS.lowest, Meters(2.0)),
    (Meters(-1.0), Meters(2.0)),
];

/// How wide the widest edit that says only some of the values under it is.
const PATCH: u32 = 60;

/// Edits `bare` over and over with what `value` makes of numbers, `sized` cutting it and `lay`
/// working in what lies on it, its limits moved now and then, each ground going on from the last,
/// some of whose tiles are read before the next.
fn goes_on<T: GroundValue>(
    bare: &GroundGrid<T>,
    value: impl Fn(i32) -> T + Sync,
    sized: impl Fn(&GroundGrid<T>, GroundSize) -> GroundGrid<T>,
    lay: impl Fn(&GroundGrid<T>) -> GroundGrid<T>,
) {
    let mut rng = Rng::new(testkit::drawn_seed());
    let mut edits: Vec<(u8, (u32, u32), u32, i32)> = Vec::new();
    let put = |ground: &mut GroundGrid<T>, (level, first, side, by): (u8, (u32, u32), u32, i32)| {
        let whole = side >= PATCH;
        ground.put_block(level, first, side, side, |column, row| {
            (whole || (column + row) % 4 != 0).then(|| value(by + (column / 3) as i32))
        });
    };
    let limited = |ground: GroundGrid<T>, held: usize| {
        let (lowest, highest) = HELD[held];
        let relief = Relief {
            lowest,
            highest,
            ..bare.relief()
        };
        if ground.relief() == relief {
            ground
        } else {
            ground.with_relief(relief)
        }
    };
    let made = |edits: &[(u8, (u32, u32), u32, i32)], size: GroundSize, held: usize| {
        // Copied before it is edited, so it keeps nothing the grounds before it read.
        let mut ground = bare.clone();
        for &edit in edits {
            put(&mut ground, edit);
        }
        let ground = limited(ground, held);
        if size == WIDE {
            ground
        } else {
            sized(&ground, size)
        }
    };
    let ends = |(level, first, side, _): (u8, (u32, u32), u32, i32), size: GroundSize| {
        ((first.0 + side) << level) <= size.width * 2
            && ((first.1 + side) << level) <= size.height * 2
    };
    let keys_of = |size: GroundSize| -> Vec<TileKey> {
        (0..=size.top())
            .flat_map(|level| size.keys_within(level, size.bounds()))
            .collect()
    };
    let read = |ground: &GroundGrid<T>, key: TileKey| ground.tile_values(key).expect("a tile");
    let mut size = WIDE;
    let mut held = rng.rand_range(0..HELD.len() as u32) as usize;
    let mut files = made(&edits, size, held);
    let mut last = lay(&files);
    for _ in 0..12 {
        let level = rng.rand_range(0..u32::from(WIDE.top()) + 1) as u8;
        let within = |along: u32| ((along * 2) >> level).saturating_sub(1).max(1);
        let takes_back = !edits.is_empty() && rng.rand_float() < 0.25;
        if takes_back {
            edits.remove(rng.rand_range(0..edits.len() as u32) as usize);
        } else {
            // A patch leaves values of its tiles to the level above; what is wider leaves none.
            let side = if rng.rand_float() < 0.7 {
                rng.rand_range(1..PATCH)
            } else {
                rng.rand_range(PATCH..1100)
            };
            edits.push((
                level,
                (
                    rng.rand_range(0..within(WIDE.width)),
                    rng.rand_range(0..within(WIDE.height)),
                ),
                side,
                rng.rand_range(0..100) as i32,
            ));
        }
        let keys = keys_of(size);
        for &key in &keys {
            if rng.rand_float() < 0.6 {
                read(&last, key);
            }
        }
        let was = size;
        if rng.rand_float() < 0.3 {
            size = [WIDE, CUT[0], CUT[1]][rng.rand_range(0..3) as usize];
        }
        if rng.rand_float() < 0.4 {
            held = rng.rand_range(0..HELD.len() as u32) as usize;
        }
        for _ in 0..40 {
            let column = rng.rand_range(0..WIDE.width * 2);
            last.whole(testkit::off())
                .value_at(0, column, rng.rand_range(0..WIDE.height * 2));
        }
        let edited = match edits.last() {
            // As a stroke goes on: over the ground as it was last read, and nowhere past its end,
            // where it writes nothing.
            Some(&edit)
                if !takes_back && size == was && ends(edit, size) && rng.rand_float() < 0.5 =>
            {
                for &key in keys.iter().filter(|_| rng.rand_float() < 0.6) {
                    read(&files, key);
                }
                let mut stroked = files.clone();
                put(&mut stroked, edit);
                limited(stroked, held)
            }
            _ => made(&edits, size, held),
        };
        let now = if size == was && rng.rand_float() < 0.5 {
            (last.laid_over(&files, &edited)).expect("what lies on it stays as it lies")
        } else {
            lay(&edited)
        };
        let alike = |key: TileKey| !now.changed(&last, key);
        let told = [now.apart_from(&last, alike), now.differing(&last)];
        for _ in 0..400 {
            // Past both grounds there is none: a read there gives what lies at the edge.
            let within = if rng.rand_float() < 0.5 { was } else { size };
            let (column, row) = (
                rng.rand_range(0..within.width * 2),
                rng.rand_range(0..within.height * 2),
            );
            let read =
                |ground: &GroundGrid<T>| ground.whole(testkit::off()).value_at(0, column, row);
            let at = Pos::new(
                GROUND_ORIGIN.x + f64::from(column) / 2.0,
                GROUND_ORIGIN.y + f64::from(row) / 2.0,
            );
            let is_told = |told: &Vec<Rect<Meters>>| told.iter().any(|on| on.contains(at));
            assert!(
                read(&now) == read(&last) || told.iter().all(is_told),
                "({column}, {row}) reads otherwise and isn't told after {edits:?} at {size:?} held {held}"
            );
        }
        let (now, _) = now.keeping(&last, alike);
        let anew = lay(&made(&edits, size, held));
        if rng.rand_float() < 0.7 {
            for key in keys_of(size) {
                assert!(
                    read(&now, key) == read(&anew, key),
                    "{} of {} after {edits:?} at {size:?} held {held}",
                    key.name(),
                    std::any::type_name::<T>()
                );
            }
            for _ in 0..400 {
                let (column, row) = (
                    rng.rand_range(0..WIDE.width * 2),
                    rng.rand_range(0..WIDE.height * 2),
                );
                assert!(
                    now.whole(testkit::off()).value_at(0, column, row)
                        == anew.whole(testkit::off()).value_at(0, column, row),
                    "({column}, {row}) after {edits:?} at {size:?} held {held}"
                );
            }
        }
        last = now;
        files = edited;
    }
}

/// Ground held within wider limits than the one it goes on from is made within its own, whatever
/// the one before makes after, though that one goes on from yet another meanwhile.
#[test]
fn ground_within_wider_limits_takes_nothing_made_within_the_narrower_ones_later() {
    let narrow = Relief {
        detail: 500,
        roughness: 300,
        ..HEIGHTS
    };
    let wide = Relief {
        highest: Meters(HEIGHTS.highest.0 + 50.0),
        ..narrow
    };
    let made = |relief: Relief| {
        let mut heights = Heightfield::flat(WIDE, relief);
        heights.put_level(heights.top(), |_, _| {
            Some(GroundHeight::of(HEIGHTS.highest))
        });
        heights
    };
    let read = |ground: &Heightfield| {
        ground
            .whole(testkit::off())
            .block_kept(0, (100, 100), 64, 64)
    };
    let (before, other) = (made(narrow), made(narrow));
    let widened = before.with_relief(wide);
    let kept = before.kept_from(&other, |_| true);
    before.take_in(&kept.expect("the two say the same"));
    let within_narrow = read(&before);
    let anew = read(&made(wide));
    assert!(
        within_narrow != anew,
        "the narrower limits hold nothing here"
    );
    assert!(
        read(&widened) == anew,
        "ground within wider limits reads what was made within the narrower ones"
    );
}

/// An edit in the midst of ground the files say value by value is told where it lies and no wider,
/// though the levels over it say otherwise with it: they make nothing of what a finer one says.
#[test]
fn an_edit_on_ground_said_all_over_is_told_no_wider_than_it_reads_otherwise() {
    let size = GroundSize {
        width: 1024,
        height: 1024,
    };
    // Round a value that every level but the coarsest holds one on.
    let (middle, side) = (1024 - 24, 48);
    let heights = Heightfield::from_fn(size, HEIGHTS, |column, row| {
        Meters(f64::from((column / 7 + row / 5) % 9) * 0.25)
    });
    let mut raised = heights.clone();
    raised.put_block(0, (middle, middle), side, side, |_, _| {
        Some(GroundHeight::of(Meters(6.0)))
    });
    told_no_wider(&heights, &raised, "a stroke that raises");

    let paint = PaintMap::from_fn(size, |column, row| ((column / 90 + row / 70) % 3) as u8 + 1);
    let mut painted = paint.clone();
    painted.put_block(0, (middle, middle), side, side, |_, _| Some(7));
    told_no_wider(&paint, &painted, "a stroke that paints");

    let way = |width: f64| {
        let corner = |x: f64, y: f64| Pos::new(GROUND_ORIGIN.x + x, GROUND_ORIGIN.y + y);
        let (upper, lower) = (512.0 - width / 2.0, 512.0 + width / 2.0);
        let outline = [
            (300.0, upper),
            (700.0, upper),
            (700.0, lower),
            (300.0, lower),
        ];
        let laid = LaidPaint {
            terrain: 5,
            over: PaintedOver::Outline(outline.map(|(x, y)| corner(x, y)).to_vec()),
        };
        painted_over(&paint, vec![laid])
    };
    told_no_wider(&way(24.0), &way(40.0), "a way made wider");
}

/// Holds that what `now` reads otherwise than `was` is told, and no square of the ground more than
/// one off a square that does.
fn told_no_wider<T: GroundValue>(was: &GroundGrid<T>, now: &GroundGrid<T>, edit: &str) {
    const SIDE: u32 = 32;
    const ACROSS: u32 = 2048 / SIDE;
    let block = |ground: &GroundGrid<T>, column: u32, row: u32| {
        let first = (i64::from(column * SIDE), i64::from(row * SIDE));
        ground.whole(testkit::off()).block(first, SIDE, SIDE)
    };
    let squares = || (0..ACROSS).flat_map(|row| (0..ACROSS).map(move |column| (column, row)));
    let otherwise: Vec<(u32, u32)> = squares()
        .filter(|&(column, row)| block(was, column, row) != block(now, column, row))
        .collect();
    assert!(!otherwise.is_empty(), "{edit} changes nothing");
    let alike = |key: TileKey| !now.changed(was, key);
    for (door, told) in [
        ("differing", now.differing(was)),
        ("apart_from", now.apart_from(was, alike)),
        ("keeping", now.keeping(was, alike).1),
    ] {
        let along = f64::from(SIDE) / 2.0;
        let told: Vec<(u32, u32)> = squares()
            .filter(|&(column, row)| {
                let corner = Pos::new(
                    GROUND_ORIGIN.x + f64::from(column) * along,
                    GROUND_ORIGIN.y + f64::from(row) * along,
                );
                let square = Rect::new(corner, Size::new(along, along));
                told.iter().any(|on| on.intersects(&square))
            })
            .collect();
        let beside = |&(x, y): &(u32, u32)| {
            (otherwise.iter()).any(|&(column, row)| column.abs_diff(x) <= 1 && row.abs_diff(y) <= 1)
        };
        assert!(
            otherwise.iter().all(|square| told.contains(square)) && told.iter().all(beside),
            "{edit} is told by {door} on {} squares and reads otherwise on {}",
            told.len(),
            otherwise.len()
        );
    }
}
