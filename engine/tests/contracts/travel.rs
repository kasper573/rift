use bevy_ecs::message::MessageCursor;
use bevy_ecs::prelude::*;
use bevy_replication::ToClient;
use engine::core::content::Content;
use engine::core::math::Pos;
use engine::core::time::WallClock;
use engine::core::units::{MeterPos, Meters, Seconds, Storey};
use engine::systems::area::Place;
use engine::systems::area::transition::Crossing;
use engine::systems::area::warp::warp;
use engine::systems::area::{self, AreaDef};
use engine::systems::dialogue::{self, Conversation, ConversationRequest};
use engine::systems::held_ground;
use engine::systems::interact::{self, InteractRequest};
use engine::systems::memory::{self, MemoryDef};
use engine::systems::movement::{self, MoveRequest, MoveSeq, Position, moving, position};
use engine::systems::player::{self, AreaDrawn, JoinRequest, Welcome, Xp, commands_locked};
use engine::systems::skill::using::SkillAim;
use engine::systems::{notification, npc, stat};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, dialogue, script, told};

const ROAD: Pos<Meters> = Pos::new(13.0, 6.0);

#[test]
fn an_arrival_holds_until_the_client_reports_its_area_drawn_however_long_that_takes() {
    let mut sim = harbour();
    let player = arriving(&mut sim);
    sim.run(60.0);
    assert!(commands_locked(&sim.world, player));
    notification::error(&mut sim.world, player, "Mind the gap");
    sim.tick();
    assert_eq!(
        sim.errors(1),
        Vec::<String>::new(),
        "what an arrival is told waits while it is held"
    );

    let conn = sim.conn(1);
    sim.send(conn, AreaDrawn);
    sim.tick();
    assert!(!commands_locked(&sim.world, player));
    assert_eq!(sim.errors(1), ["Mind the gap"]);

    let start = position(&sim.world, player).expect("placed");
    let aside = Place::ground(
        sim.id::<AreaDef>("harbour"),
        Pos::new(start.x - 2.0, start.y),
    );
    warp(&mut sim.world, player, aside).expect("a warp within the area");
    assert!(
        commands_locked(&sim.world, player),
        "a warp within the area went unheld"
    );
    sim.send(conn, AreaDrawn);
    sim.tick();
    assert!(!commands_locked(&sim.world, player));
}

#[test]
fn a_client_is_welcomed_by_the_clock_of_the_tick_that_greets_it() {
    let mut sim = harbour();
    sim.message::<ToClient<Welcome>>().add(player::welcome);
    let mut heard = MessageCursor::default();
    let stood_still = sim.world.resource::<WallClock>().now;

    sim.connect(1);
    let mut clock = sim.world.resource_mut::<WallClock>();
    clock.now = clock.now.after(Seconds(3600.0));
    sim.tick();

    let welcomes = sim.read::<ToClient<Welcome>>(&mut heard);
    let [welcome] = welcomes.as_slice() else {
        panic!("one welcome for the one client: {welcomes:?}");
    };
    assert!(
        welcome.message.day.now.since(stood_still) >= Seconds(3600.0),
        "a world that stood still for an hour tells the time of the hour after: {welcome:?}"
    );
}

#[test]
fn a_warp_leaves_you_standing_where_it_put_you_counted_as_a_jump_where_a_walk_is_not() {
    {
        let mut sim = harbour();
        let player = sim.join(1);
        let start = position(&sim.world, player).expect("placed");
        let away = Pos::new(start.x - 2.0, start.y);
        let jumps = |sim: &Sim| sim.world.get::<Position>(player).expect("placed").jumps;
        let before = jumps(&sim);

        walk(&mut sim, away);
        assert!(
            sim.run_until(5.0, |world| position(world, player) == Some(away)),
            "you never got there"
        );
        assert_eq!(jumps(&sim), before, "the walk counted as a jump");
        let back = Place::ground(sim.id::<AreaDef>("harbour"), start);
        warp(&mut sim.world, player, back).expect("a warp within the area");
        assert_ne!(jumps(&sim), before, "the warp went uncounted");
    }
    {
        let mut sim = harbour();
        let player = sim.join(1);
        let start = position(&sim.world, player).expect("placed");
        let away = Pos::new(start.x, start.y + 5.0);
        let there = Pos::new(start.x - 2.0, start.y);

        walk(&mut sim, away);
        assert!(
            sim.run_until(5.0, |world| { position(world, player) != Some(start) }),
            "you never set off"
        );
        let to = Place::ground(sim.id::<AreaDef>("harbour"), there);
        warp(&mut sim.world, player, to).expect("a warp within the area");
        sim.later(2.0);
        assert_eq!(position(&sim.world, player), Some(there));
        assert!(!moving(&sim.world, player));
    }
}

/// A place, and a point a skill is aimed at, cross the wire between server and client as they
/// were written, on the ground or on a storey over it.
#[test]
fn a_place_or_a_point_reaches_the_other_side_as_written_on_the_ground_or_a_storey_over_it() {
    let sim = harbour();
    let on_the_ground = Place::ground(sim.id::<AreaDef>("harbour"), Pos::new(3.0, 4.0));
    let upstairs = Place {
        storey: Storey(2),
        ..on_the_ground
    };
    for sent in [on_the_ground, upstairs] {
        let wire = postcard::to_allocvec(&sent).expect("a place serializes");
        let received: Place = postcard::from_bytes(&wire).expect("it deserializes");
        assert_eq!(received, sent);
    }
    for sent in [on_the_ground.stands(), upstairs.stands()] {
        let wire = postcard::to_allocvec(&SkillAim::Point(sent)).expect("an aim serializes");
        let received: SkillAim = postcard::from_bytes(&wire).expect("it deserializes");
        assert_eq!(received, SkillAim::Point(sent));
    }
}

#[test]
fn the_road_halts_you_without_a_pass_opens_with_one_and_is_no_business_of_the_wardens_on_the_way_elsewhere()
 {
    {
        let across = (
            Some(Pos::new(ROAD.x, ROAD.y + 3.0)),
            Pos::new(ROAD.x, ROAD.y - 2.0),
        );
        let past = (None, Pos::new(ROAD.x - 2.0, ROAD.y - 1.0));
        for (from, to) in [across, past] {
            let mut sim = harbour();
            let player = sim.join(1);
            if let Some(from) = from {
                movement::relocate(&mut sim.world, player, from);
            }

            walk(&mut sim, to);
            assert!(arrived(&mut sim, player, to), "the road stopped you");
            assert!(sim.world.get::<Crossing>(player).is_none());
            assert!(sim.conversation(1).is_none());
        }
    }
    {
        let mut sim = harbour();
        let player = sim.join(1);
        let warden = sim.npc("warden");

        walk(&mut sim, ROAD);
        assert!(halted(&mut sim, player), "the warden never stopped you");
        let halt = sim.conversation(1).expect("halted");
        assert_eq!(halt.with, Some(warden));
        assert!(position(&sim.world, player).is_some_and(|at| at.distance(ROAD) < Meters(0.5)));
        assert!(commands_locked(&sim.world, player));
        assert!(!sim.labels(&halt).contains(&"I have a pass.".to_owned()));
        assert!(sim.locked(&halt, "I'm ready for the road."));
        sim.pick(1, "I'm ready for the road.");
        assert_eq!(sim.errors(1), vec!["Needs Level 3".to_owned()]);

        sim.leave(1);
        walk(&mut sim, ROAD);
        assert!(
            !crossed(&mut sim, player, 3.0),
            "the warp took you without a pass"
        );
        assert!(sim.conversation(1).is_none());

        let off = Pos::new(ROAD.x - 2.0, ROAD.y);
        walk(&mut sim, off);
        assert!(arrived(&mut sim, player, off));
        walk(&mut sim, ROAD);
        assert!(halted(&mut sim, player), "the warden let you try twice");

        sim.world.get_mut::<Xp>(player).expect("xp").gain(100_000);
        sim.tick();
        sim.pick(1, "I'm ready for the road.");
        assert_eq!(sim.count(player, "pass"), 1);
    }
    {
        let mut sim = harbour();
        let player = sim.join(1);
        sim.give(player, "pass", 1);

        walk(&mut sim, ROAD);
        assert!(crossed(&mut sim, player, 15.0), "the warp never took you");
        let crossing = *sim.world.get::<Crossing>(player).expect("crossing");
        assert_eq!(crossing.dest_area, sim.id::<AreaDef>("forest"));
        assert!(sim.conversation(1).is_none());
    }
}

#[test]
fn the_warden_gives_a_pass_for_a_fish_or_to_friends_of_the_clan_and_the_ferryman_sails_on_it_or_for_gold()
 {
    {
        let mut sim = harbour();
        let player = sim.join(1);
        sim.give(player, "fish", 1);

        let greeting = sim.talk(1, "warden");
        assert!(
            !sim.labels(&greeting)
                .contains(&"The clan walks with me.".to_owned())
        );
        let traded = sim
            .pick(1, "Would a fish change your mind?")
            .expect("talking");
        assert_eq!(sim.lines(&traded), vec!["Fine. Take the pass.".to_owned()]);
        assert_eq!(sim.count(player, "pass"), 1);
        assert_eq!(sim.count(player, "fish"), 0);
        sim.leave(1);

        let ferry = sim.talk(1, "ferryman");
        assert!(!sim.locked(&ferry, "The warden gave me this pass."));
        sim.pick(1, "The warden gave me this pass.");
        let crossing = *sim
            .world
            .get::<Crossing>(player)
            .expect("sailing for the forest");
        assert_eq!(crossing.dest_area, sim.id::<AreaDef>("forest"));
        assert_eq!(sim.count(player, "pass"), 1);
    }
    {
        let mut sim = harbour();
        let player = sim.join(1);
        let sided = sim.id::<MemoryDef>("sided");
        memory::set(
            &mut sim.world,
            player,
            sided,
            engine::core::script::Value::Bool(true),
        );

        sim.talk(1, "warden");
        let passed = sim.pick(1, "The clan walks with me.").expect("talking");
        assert_eq!(sim.lines(&passed), vec!["Then go.".to_owned()]);
        assert_eq!(sim.count(player, "pass"), 1);
    }
    {
        let mut sim = harbour();
        let player = sim.join(1);
        sim.give(player, "gold", 25);

        let ferry = sim.talk(1, "ferryman");
        assert!(
            !sim.labels(&ferry)
                .contains(&"The warden gave me this pass.".to_owned())
        );
        sim.pick(1, "Sail to the forest.");

        assert_eq!(sim.count(player, "gold"), 5);
        assert!(sim.world.get::<Crossing>(player).is_some());
        let sails = sim.spoken(sails());
        assert!(sim.told(1).contains(&sails));
    }
}

fn sails() -> Value {
    json!({
        "text": "The ferry scrapes onto the forest shore.",
        "as": { "narration": { "heading": "The ferry", "sound": "hull.sound" } },
    })
}

fn harbour() -> Sim {
    let content = Game::new()
        .area(
            "harbour",
            &Map::open(20, 12),
            json!([
                { "type": "life", "who": [{ "what": "warden.npc.json" }], "at": { "x": 11.0, "y": 3.0 } },
                { "type": "life", "who": [{ "what": "ferryman.npc.json" }], "at": { "x": 4.0, "y": 9.0 } },
                {
                    "type": "place",
                    "name": "road",
                    "outlines": [testkit::box_border([12.5, 5.5, 1.0, 1.0])],
                    "script": script(json!({
                        "when_entered": { "when_entered": {}, "to": { "next": "if" } },
                        "if": { "if": { "holds": carries_pass("visitor") }, "to": { "yes": "send_to" } },
                        "send_to": { "send_to": {
                            "to": { "area": "forest.area", "x": 3.0, "y": 3.0 },
                            "who": told("visitor"),
                        } },
                    })),
                },
            ]),
        )
        .area("forest", &Map::open(8, 8), json!([]))
        .hero("harbour", 8.0, 6.0)
        .edit("class", "hero", |hero| {
            hero["xp"] = json!([0, 100, 200]);
            hero["skill_points"] = json!([0, 0, 0])
        })
        .item(
            "gold",
            json!({ "name": "Gold", "category": "material", "stack": 1000 }),
        )
        .resource("pass", 1000)
        .resource("fish", 1000)
        .npc("warden", 40.0, warden())
        .npc("ferryman", 40.0, ferryman())
        .memory("sided", "never")
        .sfx("hull")
        .sfx("ui_refuse")
        .sfx("ui_close")
        .load();
    let mut sim = Sim::new(content);
    sim.serve("harbour")
        .accept::<AreaDrawn>()
        .accept::<MoveRequest>()
        .accept::<InteractRequest>()
        .accept::<ConversationRequest>()
        .add((
            player::arrival_holds,
            movement::move_request,
            interact::interact_request,
            dialogue::requests,
        ))
        .plan((
            engine::systems::roster::ListRoster::default(),
            area::object::TrackUnderfoot::default(),
            npc::ApproachWatchers::default(),
            engine::core::script::run::FlowRunner::default(),
            npc::body::DriveBodies::default(),
            movement::AdvanceWalks::default(),
        ))
        .add((interact::interactions, dialogue::hold, dialogue::refresh))
        .plan(stat::SettleVitals::default());
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    sim
}

fn warden() -> Value {
    let seasoned = json!({ "type": ">=", "a": theirs(json!({ "type": "level" })), "b": 3 });
    let earn = json!({
        "label": "I'm ready for the road.",
        "requires": seasoned,
        "reveal": ["locked", "needs"],
        "to": "earn",
    });
    json!({ "script": script(json!({
        "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "hello" } },
        "hello": dialogue("The road is closed.", json!([
            earn,
            { "label": "Would a fish change your mind?", "reveal": ["costs"], "to": "take_fish" },
            {
                "label": "The clan walks with me.",
                "requires": theirs(json!({ "type": "remembers", "memory": "sided" })),
                "to": "clan",
            },
            { "label": "Goodbye." },
        ])),
        "take_fish": {
            "take": { "items": [{ "item": "fish.item.json" }], "who": told("player") },
            "to": { "next": "bribed" },
        },
        "bribed": {
            "give": { "item": "pass.item.json", "who": told("player") }, "to": { "next": "enjoy" },
        },
        "enjoy": dialogue("Fine. Take the pass.", json!([{ "label": "Enjoy it." }])),
        "clan": {
            "give": { "item": "pass.item.json", "who": told("player") }, "to": { "next": "uneasy" },
        },
        "uneasy": dialogue("Then go.", json!([{ "label": "Thank you." }])),
        "when_entered": { "when_entered": { "place": "road" }, "to": { "next": "stopped" } },
        "stopped": {
            "if": { "holds": { "type": "not", "of": carries_pass("visitor") } },
            "to": { "yes": "halt" },
        },
        "halt": dialogue("Halt! Nobody takes the road without a pass.", json!([
            {
                "label": "I have a pass.",
                "requires": carries_pass("visitor"),
                "reveal": ["needs"],
                "to": "keep",
            },
            {
                "label": "I'm ready for the road.",
                "requires": { "type": ">=", "a": {
                    "type": "about", "who": told("visitor"), "value": { "type": "level" },
                }, "b": 3 },
                "reveal": ["locked", "needs"],
                "to": "earn",
            },
            { "label": "I'll turn back." },
        ])),
        "earn": {
            "give": { "item": "pass.item.json", "who": told("whoever") },
            "reads": { "whoever": { "when_talked_to": "player", "when_entered": "visitor" } },
            "to": { "next": "keep" },
        },
        "keep": dialogue("Fine. Keep that pass on you.", json!([{ "label": "Thank you." }])),
    })) })
}

fn ferryman() -> Value {
    json!({ "script": script(json!({
        "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "ask" } },
        "ask": dialogue("Twenty gold, or show me a pass.", json!([
            { "label": "Sail to the forest.", "reveal": ["costs"], "to": "take" },
            {
                "label": "The warden gave me this pass.",
                "requires": carries_pass("player"),
                "reveal": ["needs"],
                "to": "sail",
            },
            { "label": "Goodbye." },
        ])),
        "take": {
            "take": { "items": [{ "item": "gold.item.json", "count": 20 }], "who": told("player") },
            "to": { "next": "sail" },
        },
        "sail": { "notify": { "notice": sails(), "who": told("player") }, "to": { "next": "send" } },
        "send": { "send_to": {
            "to": { "area": "forest.area", "x": 3.0, "y": 3.0 }, "who": told("player"),
        } },
    })) })
}

/// Whether the one wired to a node as `who` carries a pass.
fn carries_pass(who: &str) -> Value {
    let carries = json!({ "type": "carries", "item": "pass.item.json" });
    let carried = json!({ "type": "about", "who": told(who), "value": carries });
    json!({ "type": ">=", "a": carried, "b": 1 })
}

fn theirs(value: Value) -> Value {
    json!({ "type": "about", "who": told("player"), "value": value })
}

/// A client joined but has not yet drawn the area it arrived in.
fn arriving(sim: &mut Sim) -> Entity {
    let conn = sim.connect(1);
    sim.send(conn, JoinRequest);
    player::join(&mut sim.world);
    sim.player(1)
}

fn walk(sim: &mut Sim, to: Pos<Meters>) {
    let conn = sim.conn(1);
    sim.send(
        conn,
        MoveRequest {
            pos: to,
            storey: Storey::GROUND,
            seq: MoveSeq(1),
        },
    );
}

fn arrived(sim: &mut Sim, player: Entity, at: Pos<Meters>) -> bool {
    sim.run_until(15.0, |world| {
        position(world, player).is_some_and(|here| here.distance(at) < Meters(0.5))
    })
}

fn crossed(sim: &mut Sim, player: Entity, within: f32) -> bool {
    sim.run_until(within, |world| world.get::<Crossing>(player).is_some())
}

fn halted(sim: &mut Sim, player: Entity) -> bool {
    sim.run_until(15.0, |world| {
        world.get::<Conversation>(player).is_some_and(|now| {
            let content = world.resource::<Content>();
            let said: Vec<String> = now
                .lines
                .iter()
                .map(|line| line.text.plain_words(content))
                .collect();
            said == ["Halt! Nobody takes the road without a pass."]
        })
    })
}
