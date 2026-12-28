use std::collections::BTreeSet;
use std::sync::Arc;

use bevy::math::Vec3;
use engine::core::content::{Content, FolderReader};
use engine::core::ground::{
    ClumpField, Clumps, GroundSize, Heightfield, LiquidSurface, PaintMap, SAMPLES_PER_METER,
};
use engine::core::math::Pos;
use engine::core::units::{GROUND_ORIGIN, MeterSize, Meters};
use engine::core::work::wait_for;
use engine::systems::area::scene::scene_file;
use engine::systems::area::scenery::expand::SceneryChunk;
use engine::systems::area::{self, AreaDef, PropPlacement};
use serde_json::{Value, json};
use testkit::{Game, Map, all_standing, box_glb, path, round_footprint};

/// The ground the wood grows on: two tiles side by side, the western turf and the eastern wood.
const WIDE: u32 = 512;
const DEEP: u32 = 256;
const WOOD_FROM: f64 = 256.0;
const PER_SQUARE_METER: f64 = 0.01;
const ROCK: Pos<Meters> = Pos::new(380.0, 120.0);
const ROCK_RADIUS: f64 = 6.0;
/// A track through the wood, laid in the wood's own terrain.
const TRACK: (Pos<Meters>, Pos<Meters>) = (Pos::new(300.0, 200.0), Pos::new(480.0, 200.0));
const TRACK_WIDTH: f64 = 4.0;

#[test]
fn a_terrains_stand_grows_its_props_wherever_it_paints_the_ground_as_densely_as_it_says_alike_every_time_clear_of_placed_props_ways_and_skips_and_the_walk_goes_round_them()
 {
    let content = woodland().load_to_play();
    let id = content
        .by_path::<AreaDef>(&path("area", "wood"))
        .expect("the wood");
    let wood = area::load(&content, id);
    let bounds = wood.size.bounds();
    let grown = |area: &area::Area| -> Vec<PropPlacement> {
        (SceneryChunk::all(bounds))
            .flat_map(|chunk| grown_in(area, chunk))
            .collect()
    };
    let trees = grown(wood);

    assert!(
        trees
            .iter()
            .all(|tree| tree.at.x >= WOOD_FROM + GROUND_ORIGIN.x),
        "it grows only where its terrain paints the ground"
    );
    let expected = (f64::from(WIDE) - WOOD_FROM) * f64::from(DEEP) * PER_SQUARE_METER;
    let count = trees.len() as f64;
    assert!(
        (expected * 0.85..expected * 1.15).contains(&count),
        "as densely as it says: {count} where {expected} are due"
    );
    assert!(
        trees
            .iter()
            .all(|tree| tree.at.distance_to(ROCK) > ROCK_RADIUS),
        "none where a placed prop stands"
    );
    assert!(
        trees.iter().all(|tree| {
            !(TRACK.0.x..=TRACK.1.x).contains(&tree.at.x)
                || (tree.at.y - TRACK.0.y).abs() > TRACK_WIDTH / 2.0
        }),
        "none on a way, whatever terrain it lays"
    );

    let again = woodland().load_to_play();
    let id_again = again
        .by_path::<AreaDef>(&path("area", "wood"))
        .expect("the wood");
    assert_eq!(
        grown(area::load(&again, id_again)),
        trees,
        "the same ground grows the same props on every reading"
    );

    let tree = trees
        .iter()
        .find(|tree| bounds.inflate(-8.0, -8.0).contains(tree.at))
        .expect("a tree away from the edges");
    assert!(
        !wood.whole(testkit::off()).walk().walkable(tree.at),
        "nobody walks through a tree it grows"
    );

    let skipped = woodland()
        .edit("area", "wood", |wood| {
            wood["left_out"] = json!([{ "x": tree.at.x + 0.5, "y": tree.at.y }]);
        })
        .load_to_play();
    let id_skipped = skipped
        .by_path::<AreaDef>(&path("area", "wood"))
        .expect("the wood");
    let thinned = area::load(&skipped, id_skipped);
    let left = grown(thinned);
    assert!(
        !left.contains(tree) && left.len() == trees.len() - 1,
        "a skip of the area's leaves out the one tree nearest it, and no other"
    );
    assert!(
        thinned.whole(testkit::off()).walk().walkable(tree.at),
        "and nobody bumps into the tree left out"
    );
}

/// A wood sown thicker than its trees have room for grows as a wood does: no two trees closer
/// than the room the stand keeps between them, yet as close as that lets them; thick in groves
/// and bare over the glades between, which the bushes that grow in the open fill, none of them
/// into a tree's trunk; the birches, which keep to the edges, fringing the groves whose hearts
/// the oaks and pines hold; and oak and pine each keeping to patches of its own, though the two
/// are as common over the whole wood.
#[test]
fn a_wood_sown_thick_grows_spaced_apart_in_groves_with_bushes_in_its_glades_and_its_kinds_in_patches()
 {
    let content = copse().load_to_play();
    let id = content
        .by_path::<AreaDef>(&path("area", "copse"))
        .expect("the copse");
    let copse = area::load(&content, id);
    let bounds = copse.size.bounds();
    let grown: Vec<PropPlacement> = (SceneryChunk::all(bounds))
        .flat_map(|chunk| grown_in(copse, chunk))
        .collect();
    let of = |prop: &str| -> Vec<&PropPlacement> {
        grown
            .iter()
            .filter(|placed| placed.prop.path(&content) == path("prop", prop))
            .collect()
    };
    let (oaks, pines, birches, bushes) = (of("oak"), of("pine"), of("birch"), of("bush"));
    let trees: Vec<(&PropPlacement, f64)> = oaks
        .iter()
        .map(|oak| (*oak, OAK_WIDE))
        .chain(pines.iter().map(|pine| (*pine, PINE_WIDE)))
        .chain(birches.iter().map(|birch| (*birch, BIRCH_WIDE)))
        .collect();
    let wide = |(tree, width): &(&PropPlacement, f64)| width * f64::from(tree.scale);
    let nearest = |tree: &(&PropPlacement, f64)| {
        trees
            .iter()
            .filter(|other| other.0.at != tree.0.at)
            .min_by(|a, b| {
                a.0.at
                    .distance_to(tree.0.at)
                    .total_cmp(&b.0.at.distance_to(tree.0.at))
            })
            .expect("another tree")
    };

    let mut crowded = 0;
    let mut close = 0;
    for tree in &trees {
        let other = nearest(tree);
        let room = APART * (wide(tree) + wide(other)) / 2.0;
        let apart = other.0.at.distance_to(tree.0.at);
        crowded += usize::from(apart < room - 1e-6);
        close += usize::from(apart < 2.0 * room);
    }
    assert_eq!(crowded, 0, "no tree stands in the room of another");
    assert!(
        close * 10 > trees.len() * 7,
        "the wood grows as thick as its room lets it: {close} of {} trees have a neighbour within twice their room",
        trees.len()
    );

    let thick = ClumpField::thick(GROVES);
    let glade = |at: Pos<Meters>| thick.at(at) == 0.0;
    let cells = (GROVE_SIDE / 8) as usize;
    let open = (0..cells * cells)
        .filter(|cell| {
            glade(Pos::new(
                (cell % cells) as f64 * 8.0 + 4.0,
                (cell / cells) as f64 * 8.0 + 4.0,
            ))
        })
        .count() as f64
        / (cells * cells) as f64;
    assert!(
        (f64::from(GROVES.open) - 0.1..f64::from(GROVES.open) + 0.1).contains(&open),
        "the glades take the share of the ground the terrain says: {open}"
    );
    assert!(
        trees.iter().all(|(tree, _)| !glade(tree.at)),
        "no tree stands in a glade"
    );
    let in_glades = bushes.iter().filter(|bush| glade(bush.at)).count();
    assert!(
        in_glades * 10 > bushes.len() * 6 && bushes.iter().all(|bush| thick.at(bush.at) < 1.0),
        "the bushes fill the glades and their rims: {in_glades} of {} in a glade",
        bushes.len()
    );

    let in_a_trunk = bushes
        .iter()
        .filter(|bush| {
            trees.iter().any(|(tree, width)| {
                let trunk = match *width {
                    OAK_WIDE => OAK_TRUNK,
                    PINE_WIDE => PINE_TRUNK,
                    _ => BIRCH_TRUNK,
                };
                tree.at.distance_to(bush.at) < trunk * f64::from(tree.scale) + BUSH_WIDE / 2.0
            })
        })
        .count();
    assert_eq!(in_a_trunk, 0, "no bush grows into the trunk of a tree");

    let birch_share = |heart: bool| {
        let there = |at: Pos<Meters>| (thick.at(at) >= 1.0) == heart;
        let birches = birches.iter().filter(|birch| there(birch.at)).count() as f64;
        birches / trees.iter().filter(|(tree, _)| there(tree.at)).count() as f64
    };
    assert!(
        birch_share(false) > 4.0 * birch_share(true) && birch_share(true) < 0.01,
        "the birches keep to the edges of the groves: {} of the trees there, {} in their hearts",
        birch_share(false),
        birch_share(true)
    );

    let trees: Vec<(&PropPlacement, f64)> = trees
        .into_iter()
        .filter(|(_, width)| *width != BIRCH_WIDE)
        .collect();
    let nearest = |tree: &(&PropPlacement, f64)| {
        trees
            .iter()
            .filter(|other| other.0.at != tree.0.at)
            .min_by(|a, b| {
                a.0.at
                    .distance_to(tree.0.at)
                    .total_cmp(&b.0.at.distance_to(tree.0.at))
            })
            .expect("another tree")
    };
    let share = oaks.len() as f64 / trees.len() as f64;
    assert!(
        (0.3..0.7).contains(&share),
        "both kinds are common over the whole wood: {share} oaks"
    );
    let alike = trees
        .iter()
        .filter(|tree| nearest(tree).1 == tree.1)
        .count() as f64
        / trees.len() as f64;
    let by_chance = share * share + (1.0 - share) * (1.0 - share);
    assert!(
        alike > by_chance + 0.15,
        "a tree's nearest neighbour is of its own kind far oftener than chance has it: {alike} to {by_chance}"
    );
}

/// A stand that grows in clumps of its own grows there alone, the largest at their hearts, and
/// a stand whose clumps share its seed and leave less of the ground open lies round it: an
/// outcrop's crags, and the loose stone about them.
#[test]
fn a_stand_grows_in_clumps_of_its_own_and_one_of_the_same_clumps_lies_round_it() {
    let content = copse().load_to_play();
    let id = content
        .by_path::<AreaDef>(&path("area", "copse"))
        .expect("the copse");
    let copse = area::load(&content, id);
    let bounds = copse.size.bounds();
    let grown: Vec<PropPlacement> = (SceneryChunk::all(bounds))
        .flat_map(|chunk| grown_in(copse, chunk))
        .collect();
    let of = |prop: &str| -> Vec<&PropPlacement> {
        grown
            .iter()
            .filter(|placed| placed.prop.path(&content) == path("prop", prop))
            .collect()
    };
    let (crags, stones) = (of("crag"), of("stone"));
    let (heart, skirt) = (ClumpField::thick(CRAGS), ClumpField::thick(STONES));
    assert!(
        crags.len() > 20 && stones.len() > crags.len(),
        "crags crop out, and more loose stone than crags lies about: {} and {}",
        crags.len(),
        stones.len()
    );
    assert!(
        crags.iter().all(|crag| heart.at(crag.at) > 0.0)
            && stones.iter().all(|stone| skirt.at(stone.at) > 0.0),
        "each grows in its own clumps alone"
    );
    assert!(
        crags.iter().all(|crag| skirt.at(crag.at) > 0.0),
        "every crag stands within the stone lying round it"
    );
    let outside = stones
        .iter()
        .filter(|stone| heart.at(stone.at) == 0.0)
        .count();
    assert!(
        outside * 4 > stones.len(),
        "the stone lies out past the crags: {outside} of {} beyond them",
        stones.len()
    );
    let (least, most) = (f64::from(CRAG_SCALE.0), f64::from(CRAG_SCALE.1));
    assert!(
        crags.iter().all(|crag| {
            f64::from(crag.scale) <= least + heart.at(crag.at) * (most - least) + 1e-4
        }),
        "a crag grows no larger than its place in the clump allows"
    );
    let largest = crags.iter().map(|crag| crag.scale).fold(0.0, f32::max);
    assert!(
        f64::from(largest) > least + 0.8 * (most - least),
        "the hearts grow crags near the largest: {largest}"
    );
}

/// A copse all of one terrain, which lies in groves and grows two stands: oaks and pines sown
/// thick in the groves, each kind in patches of its own, with birches at their edges, and
/// bushes in the open; and an outcrop's crags in clumps of their own, with stone round them.
fn copse() -> Game {
    let green = [0.2, 0.5, 0.2, 1.0];
    Game::new()
        .terrains()
        .prop_of(
            "oak",
            box_glb(
                Vec3::new(OAK_WIDE as f32, 8.0, OAK_WIDE as f32),
                "leaves",
                green,
            ),
            json!({ "footprint": round_footprint(OAK_TRUNK) }),
        )
        .prop_of(
            "pine",
            box_glb(
                Vec3::new(PINE_WIDE as f32, 10.0, PINE_WIDE as f32),
                "leaves",
                green,
            ),
            json!({ "footprint": round_footprint(PINE_TRUNK) }),
        )
        .prop_of(
            "birch",
            box_glb(
                Vec3::new(BIRCH_WIDE as f32, 9.0, BIRCH_WIDE as f32),
                "leaves",
                green,
            ),
            json!({ "footprint": round_footprint(BIRCH_TRUNK) }),
        )
        .prop_of(
            "bush",
            box_glb(
                Vec3::new(BUSH_WIDE as f32, 1.0, BUSH_WIDE as f32),
                "leaves",
                green,
            ),
            json!({ "footprint": [] }),
        )
        .prop_of(
            "crag",
            box_glb(Vec3::new(3.0, 3.0, 3.0), "stone", [0.5, 0.5, 0.5, 1.0]),
            json!({ "footprint": [] }),
        )
        .prop_of(
            "stone",
            box_glb(Vec3::new(0.8, 0.5, 0.8), "stone", [0.5, 0.5, 0.5, 1.0]),
            json!({ "footprint": [] }),
        )
        .area(
            "copse",
            &Map::open(GROVE_SIDE as usize, GROVE_SIDE as usize),
            json!([]),
        )
        .edit("terrain", testkit::TURF, |turf| {
            turf["clumps"] = json!(GROVES);
            turf["stands"] = json!([
                {
                    "props": [
                        { "prop": path("prop", "oak"), "keeps_to": "heart" },
                        { "prop": path("prop", "pine"), "keeps_to": "heart" },
                        { "prop": path("prop", "birch"), "share": 0.5, "keeps_to": "edge" },
                    ],
                    "per_square_meter": 0.1,
                    "size": [0.8, 1.2],
                    "seed": 5,
                    "apart": APART,
                    "among": "clumps",
                    "patches": { "across": 96.0, "dominance": 2000.0 },
                },
                {
                    "props": [{ "prop": path("prop", "bush") }],
                    "per_square_meter": 0.05,
                    "seed": 9,
                    "among": "glades",
                },
                {
                    "props": [{ "prop": path("prop", "crag") }],
                    "per_square_meter": 0.05,
                    "size": [CRAG_SCALE.0, CRAG_SCALE.1],
                    "seed": 11,
                    "clumps": CRAGS,
                },
                {
                    "props": [{ "prop": path("prop", "stone") }],
                    "per_square_meter": 0.1,
                    "seed": 13,
                    "clumps": STONES,
                },
            ]);
        })
        .hero("copse", 4.0, 4.0)
}

const GROVE_SIDE: u32 = 384;
const OAK_WIDE: f64 = 6.0;
const PINE_WIDE: f64 = 3.0;
const BIRCH_WIDE: f64 = 4.0;
const OAK_TRUNK: f64 = 0.4;
const PINE_TRUNK: f64 = 0.3;
const BIRCH_TRUNK: f64 = 0.2;
const BUSH_WIDE: f64 = 1.5;
const APART: f64 = 0.8;
const GROVES: Clumps = Clumps {
    across: Meters(64.0),
    open: 0.3,
    rim: 0.15,
    seed: 3,
};
const CRAG_SCALE: (f32, f32) = (1.0, 2.0);
const CRAGS: Clumps = Clumps {
    across: Meters(48.0),
    open: 0.85,
    rim: 0.05,
    seed: 21,
};
const STONES: Clumps = Clumps { open: 0.7, ..CRAGS };

/// An area that follows an edit of its files stands as one loaded with it, however much of it was
/// worked out before the edit: its ground lies and is painted as high and in what it says now, and
/// what its terrains grow keeps clear of what is laid now and comes back where that is gone.
#[test]
fn an_area_that_follows_an_edit_of_it_stands_as_one_loaded_with_it() {
    let moved = |scene: &mut Value| scene[0]["at"]["x"] = json!(420.0);
    let bent = |scene: &mut Value| scene[1]["points"][1]["y"] = json!(140.0);
    let gone = |scene: &mut Value| {
        scene.as_array_mut().expect("nodes").pop();
    };
    let raised = |game: Game, to: f64| {
        let size = GroundSize {
            width: WIDE,
            height: DEEP,
        };
        let mut heights = Heightfield::new(size, testkit::HEIGHTS);
        heights.set_samples((700, 200), 60, 60, |_, _| Some(Meters(to)));
        game.ground("wood", &heights)
    };
    let edits = [
        ("the rock moved", woodland().edit_scene("wood", moved)),
        (
            "the track bent",
            woodland()
                .edit_scene("wood", moved)
                .edit_scene("wood", bent),
        ),
        ("the track gone", woodland().edit_scene("wood", gone)),
        ("a hill raised", raised(woodland(), 3.0)),
        ("raised higher", raised(woodland(), 4.0)),
        ("as it was", woodland()),
        ("a wood only along a pool", wooded_strand(200.0)),
        ("the pool run wider", wooded_strand(240.0)),
    ];

    let id = |content: &Content| {
        let wood = content.by_path::<AreaDef>(&path("area", "wood"));
        wood.expect("the wood")
    };
    let stands = |content: &Content| {
        let wood = area::load(content, id(content));
        let bounds = wood.size.bounds();
        let grown: Vec<_> = (SceneryChunk::all(bounds))
            .map(|chunk| grown_in(wood, chunk))
            .collect();
        let reads = (0..WIDE).step_by(3).flat_map(|x| {
            let down = (0..DEEP).step_by(3);
            down.map(move |y| Pos::new(f64::from(x), f64::from(y)))
        });
        let ground: Vec<_> = reads
            .map(|at| {
                (
                    at,
                    wood.heights.whole(testkit::off()).height_at(at),
                    wood.paint.whole(testkit::off()).at(at),
                )
            })
            .collect();
        let size = wood.heights.size();
        let tiles: Vec<_> = (0..=size.top())
            .flat_map(|level| size.keys_within(level, bounds))
            .map(|key| (wood.heights.tile_values(key), wood.paint.tile_values(key)))
            .map(|(heights, paint)| (heights.expect("heights"), paint.expect("paint")))
            .collect();
        (grown, (ground, tiles))
    };
    let mut files = woodland().folder().files;
    let mut content = woodland().load();
    stands(&content);
    for (what, edited) in edits {
        let now = edited.folder().files;
        let of_either: BTreeSet<&String> = files.keys().chain(now.keys()).collect();
        let changed = (of_either.into_iter()).filter(|file| files.get(*file) != now.get(*file));
        let changed: Vec<String> = changed.cloned().collect();
        let reader = FolderReader::new(edited.registry(), Arc::new(edited.folder()));
        let followed =
            wait_for(|off| reader.following(&content, &changed, Vec::new(), |_| None, off));
        assert!(followed.left.is_empty(), "{what}: {:?}", followed.left);
        content = all_standing(&followed.content);
        let (grown, ground) = stands(&content);
        let (grown_anew, ground_anew) = stands(&edited.load());
        assert!(grown == grown_anew, "{what}: something else grows");
        assert!(ground == ground_anew, "{what}: the ground lies otherwise");
        files = now;
    }
}

/// An area keeps all that was worked out of where bodies walk on it while only what lives there is
/// edited.
#[test]
fn an_area_keeps_where_bodies_walk_while_only_what_lives_there_is_edited() {
    let lived_in = || {
        woodland()
            .item("feather", json!({ "category": "material" }))
            .npc(
                "crow",
                10.0,
                json!({ "drops": [{ "item": path("item", "feather"), "chance": 1.0 }] }),
            )
            .edit_scene("wood", |scene| {
                let nodes = scene.as_array_mut().expect("nodes");
                nodes.push(json!({
                    "type": "life",
                    "who": [{ "what": path("npc", "crow") }],
                    "at": { "x": 20.0, "y": 20.0 },
                }));
            })
    };
    let renamed = |row: &mut Value| row["name"] = json!("Raven");
    let edits = [
        ("a creature there", lived_in().edit("npc", "crow", renamed)),
        ("what it drops", lived_in().edit("item", "feather", renamed)),
    ];
    let wood = |content: &Content| {
        let wood = content.by_path::<AreaDef>(&path("area", "wood"));
        area::shared(content, wood.expect("the wood")).clone()
    };
    let was = lived_in().folder().files;
    let content = lived_in().load();
    assert!(
        wood(&content)
            .whole(testkit::off())
            .walk()
            .walkable(Pos::new(30.0, 30.0))
    );
    let held = wood(&content).walks_held();
    assert!(held.parts > 0);
    for (what, edited) in edits {
        let now = edited.folder().files;
        let changed = now
            .iter()
            .filter(|(file, holds)| was.get(*file) != Some(holds));
        let changed: Vec<String> = changed.map(|(file, _)| file.clone()).collect();
        let reader = FolderReader::new(edited.registry(), Arc::new(edited.folder()));
        let followed =
            wait_for(|off| reader.following(&content, &changed, Vec::new(), |_| None, off));
        assert!(followed.left.is_empty(), "{what}: {:?}", followed.left);
        let content = all_standing(&followed.content);
        assert_eq!(wood(&content).walks_held(), held, "{what} edited");
    }
}

/// Whoever asks for an area whose files changed has it as it last stood, until it is stood again: a
/// view asks on its frame. What asked before goes on with what it was given.
#[test]
fn an_area_whose_files_changed_stands_as_it_did_until_it_is_stood_again() {
    let bare = |scene: &mut Value| *scene = json!([]);
    let edited = woodland().edit_scene("wood", bare);
    let was = woodland().load();
    let reader = FolderReader::new(edited.registry(), Arc::new(edited.folder()));
    let changed = [scene_file(&path("area", "wood"))];
    let followed = wait_for(|off| reader.following(&was, &changed, Vec::new(), |_| None, off));
    let content = followed.content;
    let wood = content.by_path::<AreaDef>(&path("area", "wood"));
    let wood = wood.expect("the wood");
    let stands = |content: &Content| area::shared(content, wood).clone();

    assert!(area::is_behind(&content, wood) && area::laid(&content, wood).is_empty());
    assert!(Arc::ptr_eq(&stands(&content), &stands(&was)));
    assert!(
        !area::placed(&content, wood).is_empty(),
        "as the area given has it"
    );

    let again = all_standing(&content);
    assert!(!area::is_behind(&again, wood) && area::placed(&again, wood).is_empty());
    assert!(stands(&again).placed_props().next().is_none());
    assert!(Arc::ptr_eq(&stands(&content), &stands(&was)));
}

/// Turf to the west, a wood to the east whose terrain grows a stand of trees, and a rock placed
/// in the wood.
fn woodland() -> Game {
    let size = GroundSize {
        width: WIDE,
        height: DEEP,
    };
    let paint = PaintMap::from_fn(size, |column, _| {
        u8::from(f64::from(column / SAMPLES_PER_METER) >= WOOD_FROM) * 2
    });
    unpainted_wood().tiles("wood", area::PAINT, &paint)
}

/// The wood on nothing but the strand of a pool that covers the ground west of `east`.
fn wooded_strand(east: f64) -> Game {
    let size = GroundSize {
        width: WIDE,
        height: DEEP,
    };
    let pool = LiquidSurface::from_fn(size, testkit::HEIGHTS, |x, _| {
        let is_in = f64::from(x) / f64::from(SAMPLES_PER_METER) < east;
        Meters(if is_in { 0.5 } else { -0.5 })
    });
    unpainted_wood()
        .edit("area", "wood", |area| {
            let strand = json!({ "terrain": path("terrain", "woodland"), "shore": 100.0 });
            area["made"] = json!({ "rules": [strand] });
        })
        .liquid("wood", &pool)
}

/// What [`woodland`] is of, on ground no paint says anything of.
fn unpainted_wood() -> Game {
    Game::new()
        .terrains()
        .prop("tree", round_footprint(0.5))
        .prop("rock", round_footprint(ROCK_RADIUS))
        .row(
            "terrain",
            "woodland",
            json!({
                "color": [60, 90, 40, 255],
                "footstep": path("sound", testkit::STEP),
                "stands": [{
                    "props": [{ "prop": path("prop", "tree") }],
                    "per_square_meter": PER_SQUARE_METER,
                    "seed": 7,
                }],
            }),
        )
        .row(
            "way",
            "track",
            json!({
                "width": TRACK_WIDTH,
                "terrain": path("terrain", "woodland"),
                "steepest": 8.0,
                "shoulder": 1.0,
            }),
        )
        .area(
            "wood",
            &Map::open(WIDE as usize, DEEP as usize),
            json!([
                {
                    "type": "thing",
                    "prop": path("prop", "rock"),
                    "at": { "x": ROCK.x, "y": ROCK.y },
                },
                {
                    "type": "way",
                    "way": path("way", "track"),
                    "points": [
                        { "x": TRACK.0.x, "y": TRACK.0.y },
                        { "x": TRACK.1.x, "y": TRACK.1.y },
                    ],
                },
            ]),
        )
        .edit("area", "wood", |row| {
            row["terrains"] = json!({ "0": path("terrain", testkit::TURF), "1": path("terrain", testkit::ROCK), "2": path("terrain", "woodland") });
        })
        .hero("wood", 4.0, 50.0)
}

fn grown_in(area: &area::Area, chunk: SceneryChunk) -> Vec<PropPlacement> {
    let grown = area.grown_in(chunk, testkit::off());
    grown
        .props
        .iter()
        .map(|grown| grown.placed.clone())
        .collect()
}
