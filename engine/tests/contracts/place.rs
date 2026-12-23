use engine::core::math::Pos;
use engine::core::script::Value;
use engine::core::units::{Meters, Storey};
use engine::systems::area::AreaDef;
use engine::systems::area::object::{self, TrackUnderfoot};
use engine::systems::interact::{self, InteractRequest};
use engine::systems::memory::{self, MemoryDef};
use engine::systems::movement::{self, MoveRequest, MoveSeq, Position};
use engine::systems::npc;
use serde_json::json;
use testkit::{Game, Map, Sim, path};

/// Where the place's two pieces lie: one behind a wall nobody gets through, one in the open whose
/// north-east half is cut away.
const WALLED: Pos<Meters> = Pos::new(12.0, 3.0);
const OPEN: Pos<Meters> = Pos::new(2.0, 8.5);
const CUT_AWAY: Pos<Meters> = Pos::new(4.6, 6.4);

/// What happens to who enters a place happens to a body the server walked into one of its pieces:
/// never for a client that says it goes where it can't, that acts on the place from afar, or whose
/// body stands inside the box round a piece and not in it.
#[test]
fn a_place_is_entered_by_a_body_that_stands_in_it_whatever_its_client_asks() {
    let mut sim = yard();
    let hero = sim.join(1);
    let conn = sim.conn(1);
    let found = sim.id::<MemoryDef>("found");
    let entered = |sim: &Sim| memory::get(&sim.world, hero, found) == Value::Bool(true);
    let place =
        object::named(&sim.world, sim.id::<AreaDef>("yard"), "shrine", None).expect("the shrine");

    let walks_to = |sim: &mut Sim, pos: Pos<Meters>, seq: u32| {
        sim.send(
            conn,
            MoveRequest {
                pos,
                storey: Storey::GROUND,
                seq: MoveSeq(seq),
            },
        );
    };
    walks_to(&mut sim, WALLED, 1);
    sim.run(20.0);
    assert!(!entered(&sim), "no walk leads behind the wall");
    sim.send(conn, InteractRequest { target: place });
    sim.run(5.0);
    assert!(!entered(&sim), "acting on a place is not standing in it");

    sim.world.entity_mut(hero).insert(Position::at(CUT_AWAY));
    sim.run(1.0);
    assert!(
        !entered(&sim),
        "inside the box round a piece, and not in the piece"
    );

    walks_to(&mut sim, OPEN, 2);
    sim.run(20.0);
    assert!(entered(&sim), "the body walked in");
}

fn yard() -> Sim {
    let content = Game::new()
        .area(
            "yard",
            &Map::of(&[
                ".........#......",
                ".........#......",
                ".........#......",
                ".........#......",
                ".........#......",
                ".........#######",
                "................",
                "................",
                "................",
                "................",
            ]),
            json!([{
                "type": "place",
                "name": "shrine",
                "outlines": [
                    [{ "x": 11.0, "y": 2.0 }, { "x": 14.0, "y": 2.0 }, { "x": 14.0, "y": 4.0 }, { "x": 11.0, "y": 4.0 }],
                    [{ "x": 1.0, "y": 6.0 }, { "x": 5.0, "y": 9.5 }, { "x": 1.0, "y": 9.5 }],
                ],
                "scripts": [{ "script": path("script", "shrine_found") }],
            }]),
        )
        .hero("yard", 7.0, 2.0)
        .memory("found", "never")
        .script(
            "shrine_found",
            "object",
            json!({
                "entered": { "type": "on", "event": "entered", "by": "characters", "next": "found" },
                "found": { "type": "remember", "memory": path("memories", "found") },
            }),
        )
        .load();
    let mut sim = Sim::new(content);
    sim.serve("yard")
        .accept::<MoveRequest>()
        .accept::<InteractRequest>()
        .add((movement::move_request, interact::interact_request))
        .plan((
            engine::systems::roster::ListRoster::default(),
            TrackUnderfoot::default(),
            engine::core::script::run::FlowRunner::default(),
            npc::body::DriveBodies::default(),
            movement::AdvanceWalks::default(),
        ))
        .add(interact::interactions);
    engine::systems::spawn_scripts(&mut sim.world);
    sim
}
