use bevy::math::Vec3;
use engine::core::content::Content;
use engine::core::ground::{GroundSize, Heightfield, LiquidSurface};
use engine::core::math::Pos;
use engine::core::units::{GroundCell, MeterSize, Meters};
use engine::core::work::wait_for;
use engine::systems::area::automatic::{AutomaticPiece, LaidAutomatic};
use engine::systems::area::{self, Area, AreaDef, PropSource, SnapSurfaces, StoodWork};
use serde_json::{Value, json};
use testkit::{Game, HEIGHTS, Map, POND, TURF, box_footprint, box_glb, path};

const SIZE: GroundSize = GroundSize {
    width: 48,
    height: 32,
};
/// How much the sloped yard rises a metre east.
const RISES: f64 = 0.1;

/// A floor that is the ground levels it inside its outline and lays its terrain there. Ground
/// that lay lower beside it is left as it lay, the floor's wall built down to it and what its
/// kind stands along a drop standing there; ground that lay higher comes back over its skirt.
/// A slab lays the terrain it names for the ground under it, and leaves the ground as it is
/// where it names none; so does a floor of ground, which still levels it. A deck laid against the floor's edge at its height is walked onto from
/// it, on whichever side it lies.
#[test]
fn a_floor_levels_the_ground_lays_its_terrain_and_holds_its_edge_where_the_ground_lies_lower() {
    let (west, east, north, south, height) = (16.0, 28.0, 10.0, 22.0, 2.2);
    let content = yard(json!([
        {
            "type": "floor",
            "floor": path("floor", "terrace"),
            "outline": outline(west, north, east, south),
            "height": height,
        },
        {
            "type": "floor",
            "floor": path("floor", "pier"),
            "outline": outline(west - 6.0, north + 1.0, west, north + 4.0),
            "height": height,
        },
    ]))
    .ground("yard", &sloped())
    .load();
    let slabbed = yard(json!([
        {
            "type": "floor",
            "floor": path("floor", "boards"),
            "outline": outline(36.0, 24.0, 40.0, 28.0),
            "height": 5.0,
        },
        {
            "type": "floor",
            "floor": path("floor", "pier"),
            "outline": outline(36.0, 2.0, 40.0, 6.0),
            "height": 5.0,
        },
        {
            "type": "floor",
            "floor": path("floor", "bare"),
            "outline": outline(36.0, 12.0, 40.0, 16.0),
            "height": 5.0,
        },
    ]))
    .ground("yard", &sloped())
    .load();
    let yard = standing(&content);
    let lies = |x: f64, y: f64| {
        yard.heights
            .whole(testkit::off())
            .height_at(Pos::new(x, y))
            .0
    };
    let lay = |x: f64| RISES * x;
    for (x, y) in [(17.0, 11.0), (22.0, 16.0), (27.5, 21.5)] {
        assert_eq!(lies(x, y), height, "the ground lies level inside the floor");
        assert_eq!(
            terrain_at(&content, yard, x, y),
            path("terrain", "setts"),
            "and is laid with the floor's terrain"
        );
    }
    assert_eq!(
        (lies(14.0, 16.0), terrain_at(&content, yard, 14.0, 16.0)),
        (
            sloped()
                .whole(testkit::off())
                .height_at(Pos::new(14.0, 16.0))
                .0,
            path("terrain", TURF)
        ),
        "ground that lay lower beside the floor is left as it lay"
    );
    let eased = lies(east + 1.0, 16.0);
    assert!(
        eased > height && eased < lay(east + 1.0) && lies(east + 3.0, 16.0) == lay(east + 3.0),
        "ground that lay higher comes back to itself over the floor's skirt: {eased}"
    );

    let (low, high) = world_bounds(&content, yard);
    assert!(
        low.y < lay(west) as f32 - 0.1 && low.x < west as f32 - 0.4,
        "the wall under its edge stands outside it, down to the ground beside it: {low}"
    );
    assert!(
        (high.y - (height as f32 + 1.0)).abs() < 0.01,
        "what stands along the drop stands on the floor's edge: {high}"
    );
    assert!(
        high.x < east as f32 - 1.0,
        "nothing is built along the edge the ground lies higher beside: {high}"
    );
    let walk = yard.whole(testkit::off()).walk();
    assert!(
        !walk.walkable(Pos::new(west - 0.25, 16.0)) && !walk.walkable(Pos::new(west + 0.1, 16.0)),
        "nobody steps over what stands along the drop"
    );
    assert!(
        walk.connects(Pos::new(22.0, 16.0), Pos::new(40.0, 16.0)),
        "the floor is walked onto from where the ground meets it"
    );
    assert!(
        walk.connects(Pos::new(22.0, 16.0), Pos::new(west - 5.0, north + 2.5)),
        "and the pier from the floor, across the edge it meets"
    );

    let slabs = standing(&slabbed);
    assert_eq!(
        (
            terrain_at(&slabbed, slabs, 38.0, 26.0),
            terrain_at(&slabbed, slabs, 38.0, 4.0)
        ),
        (path("terrain", "setts"), path("terrain", TURF)),
        "a slab lays the terrain it names for the ground under it, and none without"
    );
    assert_eq!(
        (
            slabs
                .heights
                .whole(testkit::off())
                .height_at(Pos::new(38.0, 14.0))
                .0,
            terrain_at(&slabbed, slabs, 38.0, 14.0)
        ),
        (5.0, path("terrain", TURF)),
        "a floor of ground naming no terrain levels the ground and keeps what is painted on it"
    );
}

/// A floor that is a slab stands over whatever lies under it, the ground left as it is: bodies
/// and props stand on it, over liquid however deep, and step onto it wherever what lies beside
/// it lies within a step of it.
#[test]
fn a_slab_is_stood_on_over_whatever_lies_under_it() {
    let (shore, level, deck) = (20.0, 0.0, 0.6);
    let heights = Heightfield::from_fn(SIZE, HEIGHTS, |column, _| {
        Meters(if f64::from(column) / 2.0 - 0.5 < shore {
            0.5
        } else {
            -3.0
        })
    });
    let liquid = LiquidSurface::from_fn(SIZE, HEIGHTS, |_, _| Meters(level));
    let content = yard(json!([
        {
            "type": "floor",
            "floor": path("floor", "pier"),
            "outline": outline(shore - 2.0, 14.0, shore + 10.0, 18.0),
            "height": deck,
        },
        { "type": "thing", "prop": path("prop", "crate"), "at": { "x": 25.0, "y": 16.0 } },
    ]))
    .ground("yard", &heights);
    let content = flooded(content, &liquid).load();
    let yard = standing(&content);
    let on_pier = Pos::new(25.0, 16.0);
    assert_eq!(
        yard.whole(testkit::off()).stood_at(on_pier).0,
        deck,
        "a body stands on the slab"
    );
    assert_eq!(
        yard.heights.whole(testkit::off()).height_at(on_pier).0,
        -3.0,
        "the ground under it lies as it lay"
    );
    assert!(
        yard.whole(testkit::off()).lying_at(on_pier).is_some()
            && yard
                .whole(testkit::off())
                .immersed(&content, on_pier)
                .is_none(),
        "whoever stands on it stands in none of the liquid under it"
    );
    assert_eq!(
        yard.whole(testkit::off()).footstep_at(on_pier),
        Some(content.by_path(&path("sound", "creak")).expect("the creak")),
        "a step on it sounds as its kind says"
    );
    let walk = yard.whole(testkit::off()).walk();
    assert!(
        walk.connects(Pos::new(10.0, 16.0), Pos::new(shore + 9.0, 16.0)),
        "it is walked onto from the shore and out over the liquid"
    );
    assert!(
        !walk.walkable(Pos::new(25.0, 20.0)) && !walk.walkable(Pos::new(25.0, 14.2)),
        "nobody walks the liquid beside it, nor stands over its edge"
    );
    let stood = yard
        .placed_props()
        .find(|placed| placed.prop.path(&content) == path("prop", "crate"))
        .expect("the crate");
    let on = yard.whole(testkit::off());
    assert_eq!(
        yard.parts
            .field::<SnapSurfaces>()
            .stand((on.heights, on.liquid), stood)
            .foot
            .0,
        deck,
        "a prop placed on it stands on it"
    );
    let (low, high) = world_bounds(&content, yard);
    assert!(
        low.y < -3.0,
        "its posts stand on the ground under the liquid: {low} to {high}"
    );
    let over = high.y - deck as f32;
    assert!(
        over > 0.0 && over < 0.01,
        "it is drawn a hair over where it is stood on, so ground as high never shows through it: \
         {over}"
    );
}

/// A wall stands along its line over the ground it runs across, and stops whom its kind says.
/// One made of pieces stands its model again and again along each straight stretch, the last
/// cut to what is left, with its post at every corner and end.
#[test]
fn a_wall_stands_along_its_line_and_stops_whom_its_kind_says() {
    let run = |wall: &str, from: (f64, f64), to: (f64, f64)| {
        json!({
            "type": "wall",
            "wall": path("wall", wall),
            "points": [{ "x": from.0, "y": from.1 }, { "x": to.0, "y": to.1 }],
        })
    };
    let content = yard(json!([
        run("fence", (6.0, 8.0), (40.0, 8.0)),
        run("kerb", (6.0, 16.0), (40.0, 16.0)),
        run("rail", (10.0, 24.0), (17.0, 24.0)),
        run("kerb_stones", (20.0, 24.0), (30.0, 24.0)),
    ]))
    .ground("yard", &sloped())
    .load();
    let yard = standing(&content);
    let lay = |x: f64| RISES * x;
    let tops = |near: f64| {
        corners(&content, yard)
            .into_iter()
            .filter(|at| (f64::from(at.x) - near).abs() < 0.3 && (at.z - 8.0).abs() < 1.0)
            .map(|at| f64::from(at.y))
            .fold(f64::MIN, f64::max)
    };
    for x in [6.0, 23.0, 40.0] {
        assert!(
            (tops(x) - (lay(x) + 1.5)).abs() < 0.01,
            "the fence stands as high over the ground at {x} as anywhere: {}",
            tops(x)
        );
    }
    let walk = yard.whole(testkit::off()).walk();
    assert!(
        !walk.walkable(Pos::new(20.0, 8.0)) && !walk.walkable(Pos::new(20.0, 8.3)),
        "a wall that stops whoever goes on foot keeps a body's width clear"
    );
    assert!(
        walk.walkable(Pos::new(20.0, 16.0)),
        "a wall that stops nobody is walked over"
    );
    assert!(
        !walk.walkable(Pos::new(13.0, 24.0)) && walk.walkable(Pos::new(25.0, 24.0)),
        "a wall of pieces stops as its kind says too, whatever ground its pieces take alone"
    );

    let piece = path("prop", "rail");
    let pieces: Vec<_> = (yard.parts.every::<PropSource>().into_iter())
        .filter(|(_, source)| {
            (source.placed()).is_some_and(|prop| prop.prop.path(&content) == piece)
        })
        .map(|(by, _)| by)
        .collect();
    assert_eq!(
        pieces.len(),
        4,
        "a piece stands in every two metres of its seven"
    );
    assert_eq!(
        pieces
            .iter()
            .filter(|source| yard.openings_in(**source).is_some())
            .count(),
        1,
        "and the last of them is cut to the metre left"
    );
    let posts: Vec<f64> = yard
        .placed_props()
        .filter(|placed| placed.prop.path(&content) == path("prop", "post"))
        .map(|placed| placed.at.x)
        .collect();
    assert_eq!(posts, [10.0, 17.0], "its post stands at each end");
}

/// A way lays its terrain along itself, crosses liquid too deep for it on its deck, climbs
/// what is steeper than it holds on its steps, and opens every wall it passes through, the
/// wall's gate standing in the gap. What its kind stands along its sides stands there but in
/// the mouth of a way it meets.
#[test]
fn a_way_gets_over_liquid_up_steep_ground_and_through_walls() {
    let scene = |ways: Value| {
        let mut scene = vec![
            json!({
                "type": "floor",
                "floor": path("floor", "terrace"),
                "outline": outline(36.0, 10.0, 46.0, 22.0),
                "height": 2.0,
            }),
            json!({
                "type": "wall",
                "wall": path("wall", "fence"),
                "points": [{ "x": 14.0, "y": 3.0 }, { "x": 14.0, "y": 29.0 }],
            }),
        ];
        scene.extend(ways.as_array().expect("ways").iter().cloned());
        Value::Array(scene)
    };
    let lane = |from: (f64, f64), to: (f64, f64)| {
        json!({
            "type": "way",
            "way": path("way", "lane"),
            "points": [{ "x": from.0, "y": from.1 }, { "x": to.0, "y": to.1 }],
        })
    };
    let (start, end) = (Pos::new(6.0, 16.0), Pos::new(44.0, 16.0));
    let bare = river(yard(scene(json!([])))).load();
    assert!(
        !standing(&bare)
            .whole(testkit::off())
            .walk()
            .connects(start, end),
        "nobody crosses the river nor climbs the terrace without a way"
    );

    let laid = || {
        river(yard(scene(json!([
            lane((4.0, 16.0), (45.0, 16.0)),
            lane((8.0, 16.0), (8.0, 28.0)),
        ]))))
    };
    let content = laid().load();
    let yard_laid = standing(&content);
    let walk = yard_laid.whole(testkit::off()).walk();
    assert!(
        walk.connects(start, end),
        "the way leads over the river and up onto the terrace"
    );
    assert_eq!(
        (
            terrain_at(&content, yard_laid, 10.0, 16.0),
            terrain_at(&content, yard_laid, 26.0, 16.0)
        ),
        (path("terrain", "setts"), path("terrain", TURF)),
        "its terrain lies along it wherever it lies dry"
    );
    let bridge = Pos::new(26.0, 16.0);
    assert!(
        yard_laid
            .whole(testkit::off())
            .immersed(&content, bridge)
            .is_none()
            && (yard_laid.whole(testkit::off()).stood_at(bridge).0 - 0.2).abs() < 1e-6
            && yard_laid.heights.whole(testkit::off()).height_at(bridge).0 == -2.0,
        "its deck lies on the banks over the liquid, the bed left as it lay"
    );
    let steps = Pos::new(34.0, 16.0);
    assert!(
        (yard_laid.whole(testkit::off()).stood_at(steps).0 - 1.0).abs() < 0.01
            && yard_laid.whole(testkit::off()).pace_at(&content, steps) == 1.0,
        "its steps rise to the terrace as steeply as their kind says, walked at one's pace"
    );
    assert!(
        !walk.walkable(Pos::new(34.0, 12.0))
            || yard_laid
                .whole(testkit::off())
                .stood_at(Pos::new(34.0, 12.0))
                .0
                < 0.1,
        "the steps are as wide as the way and no wider"
    );
    assert!(
        walk.walkable(Pos::new(14.0, 16.0)) && !walk.walkable(Pos::new(14.0, 10.0)),
        "the wall it passes through stands open where it passes"
    );
    let steep = wait_for(|off| yard_laid.whole(off).too_steep(yard_laid.size.bounds()));
    assert!(
        !steep.is_empty() && (steep.iter()).all(|(cell, _)| !walk.walkable(cell.center())),
        "nobody walks the banks, told as too steep: {steep:?}"
    );
    assert!(
        (6..=44).all(|x| wait_for(|off| {
            let ground = yard_laid.whole(off);
            ground.too_steep_at(Pos::new(f64::from(x), 16.0))
        })
        .is_none()),
        "ground a deck or steps carry bodies over is not told as too steep"
    );
    let gate = yard_laid
        .placed_props()
        .find(|placed| placed.prop.path(&content) == path("prop", "gate"))
        .expect("the gate");
    assert_eq!(
        (gate.at, gate.yaw.0),
        (Pos::new(14.0, 16.0), 90.0),
        "the wall's gate stands in the gap, along the wall"
    );
    let kerbs = corners(&content, yard_laid);
    let kerb_at = |x: f64, y: f64| {
        kerbs.iter().any(|at| {
            (f64::from(at.x) - x).abs() < 0.6 && (f64::from(at.z) - y).abs() < 0.3 && at.y > 0.1
        })
    };
    assert!(
        kerb_at(20.0, 14.4) && kerb_at(20.0, 17.6),
        "what its kind stands along its sides stands along both"
    );
    assert!(
        !kerb_at(8.0, 17.6) && kerb_at(8.0, 14.4),
        "but in the mouth of the way it meets"
    );

    let refused = laid()
        .edit("way", "lane", |lane| {
            lane.as_object_mut().expect("a way").remove("deck");
        })
        .try_load()
        .err()
        .expect("a way with no deck through the river to be refused");
    assert!(
        refused
            .to_string()
            .contains("a way through liquid too deep for it"),
        "a way kind with no deck is refused liquid deeper than it fords: {refused}"
    );
    let forded = laid()
        .edit("way", "lane", |lane| {
            lane.as_object_mut().expect("a way").remove("deck");
            lane["ford"] = json!(2.0);
        })
        .load();
    assert!(
        standing(&forded)
            .whole(testkit::off())
            .immersed(&forded, bridge)
            .is_some(),
        "a way that fords the liquid runs through it"
    );
}

/// What a module's kind works out and lays with it (a wall's gates, the wall down a floor's edge
/// and what stands along it, a way's steps) is left out where the module says so: only the
/// piece of that sort lying nearest the spot it names, and all of that piece, so a flight left out is
/// climbed by nobody.
#[test]
fn what_is_left_out_of_a_module_is_the_piece_it_worked_out_nearest_there() {
    let scene = |terrace: Value, fence: Value, lane: Value| {
        json!([
            {
                "type": "floor",
                "floor": path("floor", "terrace"),
                "outline": outline(36.0, 10.0, 46.0, 22.0),
                "height": 2.0,
                "left_out": terrace,
            },
            {
                "type": "wall",
                "wall": path("wall", "fence"),
                "points": [{ "x": 14.0, "y": 3.0 }, { "x": 14.0, "y": 29.0 }],
                "left_out": fence,
            },
            {
                "type": "way",
                "way": path("way", "lane"),
                "points": [{ "x": 6.0, "y": 16.0 }, { "x": 45.0, "y": 16.0 }],
                "left_out": lane,
            },
            {
                "type": "way",
                "way": path("way", "lane"),
                "points": [{ "x": 8.0, "y": 24.0 }, { "x": 20.0, "y": 24.0 }],
            },
        ])
    };
    let worked = |content: &Content, module: u32, piece: AutomaticPiece| -> Vec<Pos<Meters>> {
        (worked_out(standing(content)).into_iter())
            .filter(|(by, laid)| *by == module && laid.piece == piece)
            .map(|(_, laid)| laid.middle())
            .collect()
    };
    let content = yard(scene(json!([]), json!([]), json!([]))).load();
    let (edge, gates, steps) = (
        worked(&content, 0, AutomaticPiece::Wall),
        worked(&content, 1, AutomaticPiece::Prop),
        worked(&content, 2, AutomaticPiece::Steps),
    );
    assert_eq!(
        (edge.is_empty(), gates.len(), steps.len()),
        (false, 2, 1),
        "what the kinds work out is told apart from what was drawn: the terrace's edge, the \
         fence's two gates, the lane's steps"
    );
    let left_out = |piece: &str, at: &[Pos<Meters>]| -> Value {
        at.iter()
            .map(|at| json!({ "x": at.x + 0.5, "y": at.y, "piece": piece }))
            .collect()
    };
    let gate_left_out = *gates
        .iter()
        .find(|gate| gate.y > 20.0)
        .expect("the gate of the second lane");
    // With no steps landing on it, the terrace's edge runs on unbroken where they landed.
    let stepless = |terrace: Value| {
        yard(scene(
            terrace,
            left_out("prop", &[gate_left_out]),
            left_out("steps", &steps),
        ))
        .load()
    };
    let edge = worked(&stepless(json!([])), 0, AutomaticPiece::Wall);
    let skipped = stepless(left_out("wall", &edge));
    let left = standing(&skipped);
    let standing_gates: Vec<Pos<Meters>> = left
        .placed_props()
        .filter(|placed| placed.prop.path(&skipped) == path("prop", "gate"))
        .map(|placed| placed.at)
        .collect();
    assert_eq!(
        standing_gates,
        [Pos::new(14.0, 16.0)],
        "only the gate nearest what is left out goes"
    );
    let (_, high) = world_bounds(&skipped, left);
    assert!(
        high.y < 2.5,
        "nothing stands along the terrace's edge where its wall is left out: {high}"
    );
    assert!(
        (worked_out(left).iter()).all(|(_, laid)| laid.piece == AutomaticPiece::Prop),
        "and what is left out is no longer told as worked out"
    );
    let foot = Pos::new(34.0, 16.0);
    assert!(
        left.whole(testkit::off()).stood_at(foot).0 < 0.1
            && !left
                .whole(testkit::off())
                .walk()
                .connects(Pos::new(20.0, 16.0), Pos::new(44.0, 16.0)),
        "nobody climbs the lane's steps where they are left out"
    );
}

/// What is laid where nobody can use it is a flaw: the game loads with it, so its designer can
/// mend it on the stage, and is held to it all the same. A floor is one where liquid stands
/// over it, and a way where something standing on it closes it.
#[test]
fn a_floor_under_liquid_and_a_way_something_closes_are_flaws_the_game_loads_with() {
    let lane = json!({
        "type": "way",
        "way": path("way", "lane"),
        "points": [{ "x": 4.0, "y": 16.0 }, { "x": 20.0, "y": 16.0 }],
    });
    let wagon = |x: f64, y: f64| json!({ "type": "thing", "prop": path("prop", "wagon"), "at": { "x": x, "y": y } });
    let with_wagon = |scene: Value| yard(scene).prop("wagon", box_footprint(4.0, 4.0));
    assert_eq!(
        with_wagon(json!([lane, wagon(12.0, 16.0)])).flaws(),
        ["a way something closes"]
    );
    assert_eq!(
        with_wagon(json!([lane, wagon(12.0, 24.0)])).flaws(),
        [""; 0],
        "what stands beside a way closes nothing"
    );
    let sunk = |height: f64| {
        river(yard(json!([{
            "type": "floor",
            "floor": path("floor", "terrace"),
            "outline": outline(22.0, 10.0, 30.0, 14.0),
            "height": height,
        }])))
    };
    assert_eq!(sunk(-1.0).flaws(), ["a floor under liquid"]);
    assert_eq!(
        sunk(0.5).flaws(),
        [""; 0],
        "a floor over the liquid's level lies dry"
    );
}

/// Each piece the modules of `area` worked out by themselves, with the module that laid it.
fn worked_out(area: &Area) -> Vec<(u32, &LaidAutomatic)> {
    let works = area.parts.every::<StoodWork>().into_iter();
    let laid = works.flat_map(|(by, stood)| {
        let module = area.place_of(by.node).expect("a module laid it");
        stood.work.automatic.iter().map(move |laid| (module, laid))
    });
    laid.collect()
}

fn standing(content: &Content) -> &Area {
    let id = content
        .by_path::<AreaDef>(&path("area", "yard"))
        .expect("the yard");
    area::load(content, id)
}

/// The path of the terrain lying at a point of `yard`.
fn terrain_at(content: &Content, yard: &Area, x: f64, y: f64) -> String {
    let index = yard.laid().at(Pos::new(x, y));
    yard.terrains[usize::from(index)].path(content).to_owned()
}

/// Every corner of everything the engine builds in `yard`, where it stands.
fn corners(content: &Content, yard: &Area) -> Vec<Vec3> {
    yard.pieces()
        .flat_map(|piece| {
            let at = Vec3::new(piece.at.x as f32, piece.foot.0 as f32, piece.at.y as f32);
            let model = piece.shape.model(content);
            model
                .parts
                .into_iter()
                .flat_map(|part| part.vertices)
                .map(move |vertex| at + Vec3::from_array(vertex.position))
        })
        .collect()
}

/// The box round everything the engine builds in `yard`.
fn world_bounds(content: &Content, yard: &Area) -> (Vec3, Vec3) {
    corners(content, yard).into_iter().fold(
        (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
        |(low, high), at| (low.min(at), high.max(at)),
    )
}

fn outline(west: f64, north: f64, east: f64, south: f64) -> Value {
    json!([
        { "x": west, "y": north },
        { "x": east, "y": north },
        { "x": east, "y": south },
        { "x": west, "y": south },
    ])
}

/// Ground rising evenly eastward.
fn sloped() -> Heightfield {
    Heightfield::from_fn(SIZE, HEIGHTS, |column, _| {
        Meters(RISES * (f64::from(column) / 2.0 - 0.5))
    })
}

/// `game` with a river two metres deep across its yard from north to south, too deep to wade.
fn river(game: Game) -> Game {
    let bed = |column: u32| (24.0..28.0).contains(&(f64::from(column) / 2.0 - 0.5));
    let heights = Heightfield::from_fn(SIZE, HEIGHTS, |column, _| {
        Meters(if bed(column) { -2.0 } else { 0.0 })
    });
    let liquid = LiquidSurface::from_fn(SIZE, HEIGHTS, |_, _| Meters(-0.2));
    flooded(game.ground("yard", &heights), &liquid)
}

/// `game` with `liquid` lying on its yard, waded no deeper than a metre.
fn flooded(game: Game, liquid: &LiquidSurface) -> Game {
    game.liquid("yard", liquid).edit("liquid", POND, |pond| {
        pond["wading"] = json!({ "slowest": 1.0, "deepest": 0.5, "too_deep": 1.0 });
    })
}

/// A yard whose scene holds `scene`, with the kinds its floors, walls and ways are of.
fn yard(scene: Value) -> Game {
    let grey = [0.5, 0.5, 0.5, 1.0];
    let stone = path("material", "stone");
    let faced = |height: f64, thick: f64, stops: &str| json!({ "made_of": stone, "height": height, "thick": thick, "stops": stops });
    Game::new()
        .terrains()
        .sfx("creak")
        .row(
            "terrain",
            "setts",
            json!({
                "color": [120, 120, 120, 255],
                "footstep": path("sound", testkit::STEP),
            }),
        )
        .shader_on("stone", engine::systems::area::stages::PROP)
        .row(
            "material",
            "stone",
            json!({
                "drawn_by": { "shader": path("shader", "stone") },
                "footstep": path("sound", "creak"),
            }),
        )
        .row("wall", "retaining", faced(1.0, 0.5, "everything"))
        .row("wall", "parapet", faced(1.0, 0.5, "on_foot"))
        .row("wall", "kerb", faced(0.15, 0.2, "nobody"))
        .row("wall", "fence", {
            let mut fence = faced(1.5, 0.2, "on_foot");
            fence["gate"] = json!(path("prop", "gate"));
            fence
        })
        .row(
            "wall",
            "rail",
            json!({
                "made_of": path("prop", "rail"),
                "apart": 2.0,
                "post": path("prop", "post"),
                "height": 1.0,
                "thick": 0.2,
                "stops": "on_foot",
            }),
        )
        .row(
            "floor",
            "terrace",
            json!({
                "made_of": path("terrain", "setts"),
                "edge": path("wall", "retaining"),
                "along": [{ "stands": path("wall", "parapet") }],
                "skirt": 2.0,
            }),
        )
        .row("floor", "bare", json!({}))
        .row(
            "floor",
            "boards",
            json!({ "made_of": stone, "ground": path("terrain", "setts") }),
        )
        .row(
            "floor",
            "pier",
            json!({
                "made_of": stone,
                "posts": { "material": stone, "thick": 0.3, "apart": 3.0 },
            }),
        )
        .row(
            "way",
            "lane",
            json!({
                "width": 3.0,
                "terrain": path("terrain", "setts"),
                "steepest": 8.0,
                "shoulder": 2.0,
                "along": [{ "stands": path("wall", "kerb") }],
                "steps": { "made_of": stone, "rise": 0.2, "going": 0.4 },
                "deck": path("floor", "pier"),
                "ford": 0.3,
            }),
        )
        .prop_of(
            "rail",
            box_glb(Vec3::new(2.0, 1.0, 0.1), "wood", grey),
            json!({ "footprint": [], "carvable": true }),
        )
        .prop("post", json!([]))
        .prop("kerb_stone", box_footprint(2.0, 0.4))
        .row(
            "wall",
            "kerb_stones",
            json!({
                "made_of": path("prop", "kerb_stone"),
                "apart": 2.0,
                "height": 0.3,
                "thick": 0.4,
                "stops": "nobody",
            }),
        )
        .prop("gate", json!([]))
        .prop("crate", json!([]))
        .area(
            "yard",
            &Map::open(SIZE.width as usize, SIZE.height as usize),
            scene,
        )
        .hero("yard", 2.0, 2.0)
}
