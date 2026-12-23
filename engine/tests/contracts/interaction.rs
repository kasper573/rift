use bevy::ecs::entity::Entity;
use engine::core::content::Content;
use engine::core::math::Pos;
use engine::core::time::{UnixMillis, UtcHour, WallClock};
use engine::core::units::Meters;
use engine::systems::actor::plate;
use engine::systems::area::object::AreaObject;
use engine::systems::dialogue::{self, Conversation, ConversationRequest};
use engine::systems::held_ground;
use engine::systems::interact::{self, InteractRequest};
use engine::systems::movement;
use engine::systems::player::commands_locked;
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, dialogue, path};

const DAY: u64 = 24 * 3_600_000;

#[test]
fn a_map_object_opens_its_conversation_and_a_chest_gives_each_player_its_gold_once_a_day() {
    let mut sim = beach();
    let first = sim.join(1);
    let second = sim.join(2);
    let board = sim.object("board");
    let chest = sim.object("chest");

    let read = sim.open_with(1, board);
    assert_eq!(
        sim.lines(&read),
        vec!["Notices flap on the post.".to_owned()]
    );
    assert_eq!(read.with, Some(board));
    assert!(commands_locked(&sim.world, first));
    sim.leave(1);

    for client in [1, 2] {
        let conn = sim.conn(client);
        sim.send(conn, InteractRequest { target: chest });
    }
    assert!(sim.run_until(20.0, |world| {
        world.get::<Conversation>(first).is_some() && world.get::<Conversation>(second).is_some()
    }));
    for (client, player) in [(1, first), (2, second)] {
        let opened = sim.conversation(client).expect("open");
        assert_eq!(
            sim.lines(&opened),
            vec!["Five coins glint in the sand.".to_owned()],
            "each player opens the chest for themselves"
        );
        assert_eq!(sim.count(player, "gold"), 5);
        sim.leave(client);
    }

    let empty = sim.open_with(1, chest);
    assert_eq!(sim.lines(&empty), vec!["Only sand.".to_owned()]);
    assert_eq!(sim.count(first, "gold"), 5);
    sim.leave(1);

    sim.world.insert_resource(WallClock {
        now: UnixMillis(DAY),
        reset: UtcHour::MIDNIGHT,
    });
    let refilled = sim.open_with(1, chest);
    assert_eq!(
        sim.lines(&refilled),
        vec!["Five coins glint in the sand.".to_owned()]
    );
    assert_eq!(sim.count(first, "gold"), 10);
}

/// A client may ask to use anything at any time: the server has it stand within reach first, and
/// does nothing with what isn't there for that player.
#[test]
fn a_thing_is_used_only_from_within_its_reach_and_while_it_is_there_for_the_player() {
    let mut sim = beach();
    let player = sim.join(1);
    let conn = sim.conn(1);
    let far = sim.object("cairn");
    let from = stands(&sim, player).distance_to(Pos::new(8.0, 8.0));
    assert!(from > 1.5, "it stands out of reach at first");
    sim.send(conn, InteractRequest { target: far });
    assert!(sim.run_until(20.0, |world| world.get::<Conversation>(player).is_some()));
    let away = stands(&sim, player).distance_to(Pos::new(8.0, 8.0));
    assert!(away <= 1.6, "used from {away:?}");
    sim.leave(1);

    let hidden = sim.object("shell");
    sim.send(conn, InteractRequest { target: hidden });
    assert!(
        !sim.run_until(20.0, |world| world.get::<Conversation>(player).is_some()),
        "nobody uses what isn't there for them"
    );
    let chest = sim.object("chest");
    sim.open_with(1, chest);
    sim.leave(1);
    let shell = sim.open_with(1, hidden);
    assert_eq!(shell.with, Some(hidden), "there once the chest is looted");
}

#[test]
fn a_map_object_wears_its_title_on_a_plate_only_where_it_asks_for_one() {
    let mut sim = beach();
    let mut plate = |name: &str| {
        let object = sim.object(name);
        let content = sim.world.resource::<Content>().clone();
        plate::label_of(&sim.world, &content, object).and_then(|label| label.name)
    };
    assert_eq!(plate("board").as_deref(), Some("Notice board"));
    assert_eq!(plate("chest"), None, "a title alone names it only in words");

    let untitled = Game::new()
        .area(
            "beach",
            &Map::open(9, 9),
            json!([{
                "type": "thing",
                "at": { "x": 2.0, "y": 4.0 }, "use": { "plate": true },
            }]),
        )
        .hero("beach", 4.0, 4.0)
        .try_load()
        .err()
        .expect("refused");
    assert!(
        untitled.to_string().contains("nameplate without a title"),
        "{untitled}"
    );
}

/// A script of a thing in a copy of a saved group means by a name the thing of its own copy. An
/// area itself holds a name a script says no more than once.
#[test]
fn a_name_said_in_a_copy_means_the_thing_of_that_copy_and_is_held_once_by_an_area() {
    let yard = |x: f64, y: f64| json!({ "type": "place", "name": "yard", "outlines": [testkit::box_border([x, y, 4.0, 4.0])], "scripts": [{ "script": path("script", "watches") }] });
    let cell = |x: f32| json!({ "type": "group", "based_on": path("group", "cell"), "at": { "x": x, "y": 4.0 } });
    let yards = |nodes: Value| {
        Game::new()
            .area("beach", &Map::open(16, 9), nodes)
            .script(
                "tells",
                "object",
                json!({
                    "interacted": { "type": "on", "event": "interacted", "next": "where" },
                    "where": { "type": "if", "test": { "type": "inside", "object": "yard" }, "yes": "in", "no": "out" },
                    "in": said("You stand in the yard."),
                    "out": said("You stand outside."),
                }),
            )
            .script(
                "watches",
                "object",
                json!({ "entered": { "type": "on", "event": "entered", "by": "characters" } }),
            )
            .group(
                "cell",
                json!([yard(-2.0, -2.0), object("lever", 0.0, 0.0, "tells")]),
            )
            .hero("beach", 8.0, 4.0)
            .prop("look", json!([]))
    };

    let mut sim = served(yards(json!([cell(3.0), cell(13.0)])).load());
    sim.join(1);
    for x in [3.0_f64, 13.0] {
        let lever = sim
            .world
            .query::<(Entity, &AreaObject)>()
            .iter(&sim.world)
            .find(|(_, object)| {
                object.name.as_deref() == Some("lever") && object.shape.center().x == x
            })
            .map(|(entity, _)| entity)
            .expect("a lever in each cell");
        let told = sim.open_with(1, lever);
        assert_eq!(
            sim.lines(&told),
            ["You stand in the yard."],
            "told by the lever at {x}"
        );
        sim.leave(1);
    }

    let own = |script: bool| {
        let mut nodes = vec![yard(2.0, 2.0), yard(8.0, 2.0)];
        if script {
            nodes.push(object("lever", 4.0, 4.0, "tells"));
        }
        yards(Value::Array(nodes)).try_load()
    };
    assert!(own(false).is_ok(), "a name nothing says may be held twice");
    let refused = own(true).err().expect("a name said is held once");
    assert!(refused.to_string().contains("duplicate name"), "{refused}");
}

fn beach() -> Sim {
    let content = Game::new()
        .area(
            "beach",
            &Map::open(9, 9),
            json!([
                plated(object("board", 2.0, 4.0, "board_read"), "Notice board"),
                object("chest", 6.0, 4.0, "chest_open"),
                object("cairn", 8.0, 8.0, "board_read"),
                while_looted(object("shell", 1.0, 7.0, "board_read")),
            ]),
        )
        .script(
            "board_read",
            "object",
            json!({
                "interacted": { "type": "on", "event": "interacted", "next": "read" },
                "read": said("Notices flap on the post."),
            }),
        )
        .script(
            "chest_open",
            "object",
            json!({
                "interacted": { "type": "on", "event": "interacted", "next": "looted" },
                "looted": {
                    "type": "if",
                    "test": { "type": "memory", "memory": "chest_looted" },
                    "yes": "empty",
                    "no": "loot",
                },
                "loot": {
                    "type": "items",
                    "give": [{ "item": "gold.item.json", "count": 5 }],
                    "done": "remember",
                },
                "remember": { "type": "remember", "memory": "chest_looted", "next": "found" },
                "found": said("Five coins glint in the sand."),
                "empty": said("Only sand."),
            }),
        )
        .hero("beach", 4.0, 4.0)
        .item("gold", json!({ "category": "material", "stack": 1000 }))
        .memory("chest_looted", "daily")
        .prop("look", json!([]))
        .load();
    served(content)
}

fn served(content: Content) -> Sim {
    let mut sim = Sim::new(content);
    sim.serve("beach")
        .accept::<InteractRequest>()
        .accept::<ConversationRequest>()
        .add((interact::interact_request, dialogue::requests))
        .plan((
            engine::core::script::run::FlowRunner::default(),
            movement::AdvanceWalks::default(),
        ))
        .add((interact::interactions, dialogue::hold, dialogue::refresh));
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    sim
}

fn object(name: &str, x: f32, y: f32, script: &str) -> Value {
    json!({
        "type": "thing",
        "name": name,
        "at": { "x": x, "y": y }, "use": { "title": name, "verb": "open", "reach": 1.5 },
        "prop": path("prop", "look"),
        "scripts": [{ "script": path("script", script) }],
    })
}

fn plated(mut object: Value, title: &str) -> Value {
    object["use"] = json!({ "title": title, "verb": "read", "reach": 1.5, "plate": true });
    object
}

fn stands(sim: &Sim, player: Entity) -> Pos<Meters> {
    let at = sim.world.get::<movement::Position>(player);
    at.expect("a player stands somewhere").pos
}

fn while_looted(mut object: Value) -> Value {
    object["when"] = json!({ "type": "memory", "memory": "chest_looted" });
    object
}

fn said(text: &str) -> Value {
    dialogue(text, json!([{ "label": "Step back." }]))
}
