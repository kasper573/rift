//! Costs that follow the scene and never the area: each test sets the same local scene in a small
//! area and far out in one over a million times larger, and holds what the same reads cost to the
//! same.

use bevy::prelude::{Dir3, Ray3d, Vec3};
use std::sync::Arc;

use engine::core::content::{Content, LoadPurpose, load_again};
use engine::core::ground::{
    GroundHeight, GroundHeld, GroundSize, Heightfield, SAMPLES_PER_METER, TILE_PIXELS,
};
use engine::core::math::{Pos, Rect, Size};
use engine::core::render::camera::{Lens, ground_hit};
use engine::core::render::world::gpu::arena::ModelSize;
use engine::core::render::{GroundHeights, Pointed, RenderOrigin};
use engine::core::units::{Degrees, MeterSize, Meters};
use engine::systems::area;
use engine::systems::area::prop::PropDef;
use engine::systems::area::scenery::tree::{self, SceneryNode, Thinning};
use engine::systems::held_ground::{self, HeldGround};
use engine::systems::input::claims::{self, ClickClaim};
use engine::systems::item::plates::PointedItem;
use engine::systems::movement::Position;
use engine::systems::movement::field::WalkChunk;
use engine::systems::player::ClientId;
use engine::systems::player::session::{MyCharacter, MyClient};
use engine::systems::skill::aim::Aiming;
use engine::systems::sleep;
use serde_json::{Value, json};
use testkit::{Game, HEIGHTS, Map, Sim, path, round_footprint};

/// How far out in the larger area each scene is set: whole small areas from its corner, so the
/// scene lies on the levels of both alike.
const FAR: u32 = SMALL * 100_000;
const SMALL: u32 = 4096;
const LARGE: u32 = 1 << 30;

#[test]
fn ground_read_the_same_way_costs_the_same_however_large_its_area_and_far_out_the_scene() {
    let cost = |side: u32, far: u32| -> (u8, GroundHeld) {
        let size = GroundSize {
            width: side,
            height: side,
        };
        let from = far * SAMPLES_PER_METER;
        let mut laid = Heightfield::new(size, HEIGHTS);
        // A hill said sample by sample, and a ridge said three levels up beside it.
        laid.set_samples((from + 700, from + 700), 300, 300, |column, row| {
            Some(Meters(f64::from((column + row) % 40) * 0.1))
        });
        for column in 40..60 {
            laid.put_on(3, (from >> 3) + column, (from >> 3) + 150, {
                GroundHeight::of(Meters(12.0))
            });
        }
        let content = Game::new()
            .area_of_size("field", size, &Map::open(4, 4), json!([]))
            .ground("field", &laid)
            .hero("field", 1.0, 1.0)
            .load_to_play();
        let field = content
            .by_path::<area::AreaDef>(&path("area", "field"))
            .expect("the area loads");
        let heights = &area::load(&content, field).heights;
        let corner = f64::from(far);
        heights.whole(testkit::off()).block_at(
            0,
            (i64::from(from) + 600, i64::from(from) + 600),
            500,
            500,
        );
        for step in 0..400 {
            heights
                .whole(testkit::off())
                .height_at(Pos::new(corner + 150.0 + f64::from(step), corner + 600.0));
        }
        let above = Pos::new(corner + 300.0, corner + 300.0);
        let origin = RenderOrigin::around(above);
        let heading = Dir3::new(Vec3::new(0.6, -0.3, 0.7)).expect("a heading");
        let ray = Ray3d::new(origin.world_point(above, Meters(60.0)), heading);
        ground_hit(
            heights.whole(testkit::off()),
            size.bounds(),
            origin.ray(ray),
        )
        .expect("the ray lands");
        (heights.top(), heights.held())
    };
    let (small_top, small) = cost(SMALL, 0);
    let (large_top, large) = cost(LARGE, FAR);
    let levels = usize::from(large_top - small_top);
    assert_eq!(
        large.blocks, small.blocks,
        "the same reads work out the same blocks of ground"
    );
    assert_eq!(
        large.tiles,
        small.tiles + levels,
        "and read the same tiles, and one more over the scene for each level more"
    );
    let tile = u64::from(TILE_PIXELS + 1).pow(2) * size_of::<GroundHeight>() as u64;
    assert!(
        large.bytes.0 <= small.bytes.0 + levels as u64 * tile,
        "keeping {} bytes where the small area keeps {}",
        large.bytes.0,
        small.bytes.0
    );
}

/// A wide node of the tree an area's props stand in costs what it holds, never the ground under
/// it: a forest a kilometre across stands as many props in the node over it, and works out the
/// same few blocks of ground for them, in a small area and far out in one over a million times
/// larger, a block more for each level more at the most; never the thousand blocks of finest
/// ground that lie under the node.
#[test]
fn a_wide_node_of_props_costs_the_same_however_large_its_area_and_far_out_the_node() {
    const NODE_LEVEL: u8 = 5;
    const MOST: u32 = 2048;
    let cost = |side: u32, far: u32| -> (u8, usize, usize) {
        let size = GroundSize {
            width: side,
            height: side,
        };
        let content = Game::new()
            .prop("pine", json!([]))
            .area_of_size("forest", size, &Map::open(4, 4), json!([]))
            .edit("terrain", testkit::TURF, |turf| {
                turf["stands"] = json!([{
                    "props": [{ "prop": path("prop", "pine") }],
                    "per_square_meter": 0.05,
                    "seed": 7,
                    "apart": 0.8,
                }]);
            })
            .hero("forest", 1.0, 1.0)
            .load_to_play();
        let id = content
            .by_path::<area::AreaDef>(&path("area", "forest"))
            .expect("the forest loads");
        let forest = area::load(&content, id);
        let ground = forest.size.bounds();
        let pine = content
            .by_path::<PropDef>(&path("prop", "pine"))
            .expect("the pine loads");
        let extents = [(
            pine,
            ModelSize {
                extent: Meters(8.0),
                tall: Meters(8.0),
                radius: Meters(4.0),
            },
        )]
        .into_iter()
        .collect();
        let within = Pos::new(f64::from(far) + 2500.0, f64::from(far) + 2500.0);
        let node = SceneryNode::within(ground, NODE_LEVEL, Rect::new(within, Size::zero()))
            .next()
            .expect("a node over the forest");
        let held = || forest.heights.held().blocks + forest.paint.held().blocks;
        let before = held();
        let props = tree::node_props(
            forest,
            (forest.laid(), testkit::off()),
            (ground, node),
            &extents,
            Thinning::of(NODE_LEVEL, Lens::new(1080.0, Degrees(60.0)), MOST),
        );
        (forest.heights.top(), props.len(), held() - before)
    };
    let (small_top, small_props, small_blocks) = cost(SMALL, 0);
    let (large_top, large_props, large_blocks) = cost(LARGE, FAR);
    let levels = usize::from(large_top - small_top);
    let most = MOST as usize;
    assert!(
        (most / 2..=2 * most).contains(&small_props)
            && (most / 2..=2 * most).contains(&large_props),
        "the node holds about its count of the forest's props in both: {small_props} and \
         {large_props} of {most}"
    );
    assert!(
        small_blocks < 200,
        "the node works out {small_blocks} blocks of ground, not the finest under it"
    );
    assert!(
        (small_blocks..=small_blocks + 8 * levels).contains(&large_blocks),
        "the node works out {large_blocks} blocks far out in the larger area, {small_blocks} in \
         the small one and no more than a few for each of the {levels} levels more"
    );
}

#[test]
fn walks_asked_the_same_way_cost_the_same_however_large_their_area_and_far_out_the_scene() {
    let cost = |side: u32, far: u32| {
        let corner = f64::from(far);
        let rocks: Vec<Value> = (0..12)
            .map(|rock| {
                let at = (
                    corner + 300.0 + 7.0 * f64::from(rock),
                    corner + 308.0 + 3.0 * f64::from(rock % 4),
                );
                json!({ "type": "thing", "prop": path("prop", "boulder"), "at": { "x": at.0, "y": at.1 } })
            })
            .collect();
        let size = GroundSize {
            width: side,
            height: side,
        };
        let content = Game::new()
            .prop("boulder", round_footprint(2.5))
            .area_of_size("field", size, &Map::open(4, 4), json!(rocks))
            .hero("field", 1.0, 1.0)
            .load_to_play();
        let field = content
            .by_path::<area::AreaDef>(&path("area", "field"))
            .expect("the area loads");
        let field = area::load(&content, field);
        let walk = field.whole(testkit::off()).walk();
        let (from, to) = (
            Pos::new(corner + 290.0, corner + 312.0),
            Pos::new(corner + 388.0, corner + 311.0),
        );
        let from_scene = |at: Pos<Meters>| {
            (
                ((at.x - corner) * 1000.0).round() as i64,
                ((at.y - corner) * 1000.0).round() as i64,
            )
        };
        let route: Vec<(i64, i64)> = walk
            .route(from, to)
            .expect("a way round the rocks")
            .into_iter()
            .map(from_scene)
            .collect();
        assert!(route.len() > 1, "the rocks stand in the way: {route:?}");
        let beside = walk
            .nearest(Pos::new(corner + 300.0, corner + 308.0))
            .map(from_scene);
        (route, beside, field.walks_held())
    };
    let small = cost(SMALL, 0);
    let large = cost(LARGE, FAR);
    assert_eq!(
        large, small,
        "the same walk, the same chunks worked out and the same bytes kept"
    );
}

#[test]
fn a_check_after_an_edit_walks_the_ground_near_the_edit_however_large_its_area() {
    let cost = |side: u32, far: u32| {
        let corner = f64::from(far);
        let at = |x: f64, y: f64| json!({ "x": corner + x, "y": corner + y });
        let game = |boulder: bool| {
            let mut scene = vec![
                json!({ "type": "life", "who": [{ "what": path("npc", "hermit") }], "at": at(300.0, 300.0) }),
                json!({ "type": "life", "who": [{ "what": path("npc", "warden") }], "at": at(3300.0, 3300.0) }),
            ];
            if boulder {
                scene.push(json!({ "type": "thing", "prop": path("prop", "boulder"), "at": at(310.0, 300.0) }));
            }
            let size = GroundSize {
                width: side,
                height: side,
            };
            Game::new()
                .npc("hermit", 10.0, json!({}))
                .npc("warden", 10.0, json!({}))
                .prop("boulder", round_footprint(2.5))
                .area_of_size("field", size, &Map::open(4, 4), json!(scene))
                .hero("field", 1.0, 1.0)
        };
        let field = |content: &Content| {
            let field = content.by_path::<area::AreaDef>(&path("area", "field"));
            field.expect("the area loads")
        };
        let walked = |content: &Content| area::load(content, field(content)).walks_held().parts;
        let earlier = game(false).load();
        let edited = game(true);
        let again = load_again(
            edited.registry(),
            Arc::new(edited.folder()),
            "the edited game did not load",
            LoadPurpose::Check,
            Some(earlier.clone()),
            testkit::off(),
        )
        .unwrap_or_else(|report| panic!("{report}"));
        let work = area::work_since(&again, &earlier, &[field(&again)]);
        let went = work[std::any::type_name::<WalkChunk>()].changed;
        let kept = walked(&earlier) - went;
        (walked(&again) - kept, walked(&game(true).load()))
    };
    let (small, small_alone) = cost(SMALL, 0);
    let (large, _) = cost(LARGE, FAR);
    assert_eq!(
        large, small,
        "the check after the edit walks the same ground in both"
    );
    assert!(
        small < small_alone,
        "and less than a check of the game alone, which walks out from every resident: {small} chunks \
         of {small_alone}"
    );
}

/// What pointing asks of the ground follows how far the game lets the player's character act,
/// never how far the camera sees: where a walk may be headed the pointer finds the ground and
/// claims the walk, and past it, it points at no ground, claims no walk and leaves the ground it
/// would have met unread.
#[test]
fn pointing_asks_the_ground_only_where_the_character_may_act_however_far_the_camera_sees_and_large_the_area()
 {
    let cost = |side: u32, far: u32| {
        let corner = f64::from(far);
        let size = GroundSize {
            width: side,
            height: side,
        };
        let stands: Pos<Meters> = Pos::new(corner + 1000.0, corner + 1000.0);
        let content = Game::new()
            .area_of_size("field", size, &Map::open(4, 4), json!([]))
            .hero("field", stands.x, stands.y)
            .load_to_play();
        let mut sim = Sim::new(content);
        sim.serve("field");
        let hero = sim.join(1);
        sim.world.insert_resource(MyClient(Some(ClientId(1))));
        sim.world.insert_resource(MyCharacter(Some(hero)));
        sim.world.init_resource::<Aiming>();
        sim.world.init_resource::<PointedItem>();
        let origin = RenderOrigin::around(stands);
        sim.world.insert_resource(origin);
        let field = area::shared(sim.content(), sim.id::<area::AreaDef>("field")).clone();
        sim.world.insert_resource(GroundHeights {
            heights: field.heights.clone(),
            liquid: field.liquid.clone(),
            stood: field.stood_on().clone(),
            bounds: field.size.bounds(),
        });
        sim.add((held_ground::hold_ground_around_me, claims::reach_pointer));
        sim.tick();
        sim.tick();

        let eye = origin.world_point(stands, Meters(30.0));
        let mut points = |east: f32, down: f32| {
            let heading = Dir3::new(Vec3::new(east, -down, 0.0)).expect("a heading");
            let pointed = Pointed::along(&sim.world, Ray3d::new(eye, heading));
            (pointed, claims::claim_at(&mut sim.world, Some(&pointed)))
        };
        let (near, walk) = points(20.0, 30.0);
        let asked = field.heights.held().blocks;
        let (beyond, nothing) = points(1500.0, 30.0);
        let landing: Pos<Meters> = Pos::new(stands.x + 1500.0, stands.y);
        let unread = !field.heights.is_warm(Rect::new(
            Pos::new(landing.x - 16.0, landing.y - 16.0),
            Size::new(32.0, 32.0),
        ));
        let from_scene = |at: Pos<Meters>| {
            (
                ((at.x - stands.x) * 100.0).round() as i64,
                ((at.y - stands.y) * 100.0).round() as i64,
            )
        };
        let walk = match walk {
            ClickClaim::Walk { at, .. } => Some(from_scene(at)),
            _ => None,
        };
        let found = (near.ground.map(from_scene), walk);
        let past = (
            beyond.ground,
            matches!(nothing, ClickClaim::Walk { .. }),
            unread,
            field.heights.held().blocks - asked,
        );
        (found, past, asked)
    };
    let (found, past, small) = cost(SMALL, 0);
    assert_eq!(
        found,
        (Some((2000, 0)), Some((2000, 0))),
        "ground a walk may be headed for is found under the pointer and claims the walk"
    );
    assert_eq!(
        past,
        (None, false, true, 0),
        "ground farther off than the character may act is pointed at, claimed and read by nobody"
    );
    let (found_far_out, past_far_out, large) = cost(LARGE, FAR);
    assert_eq!(
        (found_far_out, past_far_out),
        (found, past),
        "the same in an area a million times the size"
    );
    assert_eq!(large, small, "the same blocks of ground worked out");
}

/// What a server holds for a player is that player's share, the same wherever they stand and
/// however much land lies around them: players spread over a continent cost their number of
/// shares, never the land between them. Where bodies walk on a share is held with it, so it
/// stays at hand however long its player stands still.
#[test]
fn players_each_alone_hold_their_number_of_shares_of_ground_however_large_the_area_and_far_apart_they_stand()
 {
    let cost = |side: u32, far: u32, players: u32| {
        let corner = f64::from(far);
        let size = GroundSize {
            width: side,
            height: side,
        };
        let content = Game::new()
            .area_of_size("field", size, &Map::open(4, 4), json!([]))
            .hero("field", corner + 1000.0, corner + 1000.0)
            .load_to_play();
        let mut sim = Sim::new(content.clone());
        sim.serve("field").add((sleep::settle, held_ground::settle));
        for player in 0..players {
            let hero = sim.join(player + 1);
            let apart = 1000.0 * f64::from(player);
            sim.world.entity_mut(hero).insert(Position::at(Pos::new(
                corner + 1000.0 + apart,
                corner + 1000.0,
            )));
        }
        sim.tick();
        sim.tick_until(|world| held_ground::settled(world));
        let field = content
            .by_path::<area::AreaDef>(&path("area", "field"))
            .expect("the area loads");
        let walks = area::load(&content, field).walks_held();
        (
            sim.world.resource::<HeldGround>().held(),
            walks.parts,
            walks.held,
        )
    };
    let (one, three) = (cost(SMALL, 0, 1), cost(SMALL, 0, 3));
    assert!(
        one.0 > 0 && one.1 > 0 && one.2 > 0,
        "a player holds ground: {one:?}"
    );
    assert_eq!(
        three,
        (one.0 * 3, one.1 * 3, one.2 * 3),
        "three players apart hold three shares"
    );
    assert_eq!(
        (cost(LARGE, FAR, 1), cost(LARGE, FAR, 3)),
        (one, three),
        "the same shares in an area a million times the size"
    );
}
