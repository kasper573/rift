use bevy_ecs::prelude::*;
use bevy_replication::ToClient;
use bevy_terminal::{TerminalInput, TerminalLine};
use engine::core::math::Pos;
use engine::core::units::MeterPos;
use engine::core::units::{Meters, Storey};
use engine::systems::chat::{self, ChatChannel};
use engine::systems::combat::{self, AttackRequest};
use engine::systems::command;
use engine::systems::dialogue::{self, ConversationRequest};
use engine::systems::held_ground;
use engine::systems::interact::{self, InteractRequest};
use engine::systems::item::DroppedItem;
use engine::systems::memory::{self, MemoryDef};
use engine::systems::movement::standing;
use engine::systems::npc::{self, NpcDef, summon};
use engine::systems::player::ClientId;
use engine::systems::spawner;
use engine::systems::stat::{self, StatKind};
use engine::systems::status::{self, StatusEffectDef};
use engine::systems::visibility;
use engine::systems::{actor, movement, reward, skill};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, chain, dialogue, hunting, path, script, told};

#[test]
fn a_gamblers_dice_take_ten_gold_a_roll_and_pay_twenty_on_a_win() {
    let mut sim = harbour();
    let player = sim.join(1);
    sim.equip(player, "sword");
    sim.give(player, "gold", 400);

    let mut roll = "Roll the dice.";
    sim.talk(1, "gambler");
    let (mut won, mut lost) = (false, false);
    for _ in 0..30 {
        let before = sim.count(player, "gold");
        let picked = sim.pick(1, roll).expect("at the table");
        let said = sim.lines(&picked);
        let after = sim.count(player, "gold");
        if said == ["Beginner's luck."] {
            assert_eq!(after, before + 10);
            won = true;
        } else if said == ["The house wins!"] {
            assert_eq!(after, before - 10);
            lost = true;
        } else {
            panic!("the dice landed on {said:?}");
        }
        roll = "Roll again.";
    }
    assert!(won && lost, "thirty rolls went only one way");
}

#[test]
fn calling_the_gambler_a_cheat_sends_guards_after_you_alone() {
    let mut sim = harbour();
    let player = sim.join(1);
    sim.equip(player, "sword");
    let bystander = sim.join(2);
    sim.equip(bystander, "sword");
    sim.give(player, "gold", 400);

    lose_at_dice(&mut sim, 1);
    assert!(sim.pick(1, "You're cheating.").is_none());

    let guards = sim.npcs("guard");
    assert_eq!(guards.len(), 2);
    for &guard in &guards {
        assert!(visibility::present(&sim.world, guard, player));
        assert!(!visibility::present(&sim.world, guard, bystander));
    }
    assert!(sim.remembers(player, "grudge"));

    let guard = guards[0];
    let unharmed = stat::effective(&sim.world, guard, StatKind::Health);
    let conn = sim.conn(2);
    sim.send(conn, AttackRequest { target: guard });
    let full = stat::effective(&sim.world, player, StatKind::Health);
    let calm = stat::effective(&sim.world, bystander, StatKind::Health);
    assert!(sim.run_until(15.0, |world| stat::effective(
        world,
        player,
        StatKind::Health
    ) < full));
    assert_eq!(
        stat::effective(&sim.world, bystander, StatKind::Health),
        calm
    );
    sim.run(4.0);
    assert_eq!(
        stat::effective(&sim.world, guard, StatKind::Health),
        unharmed
    );
    let conn = sim.conn(1);
    sim.send(conn, AttackRequest { target: guard });
    assert!(sim.run_until(10.0, |world| stat::effective(
        world,
        guard,
        StatKind::Health
    ) < unharmed));

    assert_eq!(
        {
            let talked = sim.talk(1, "gambler");
            sim.lines(&talked)
        },
        vec!["You've got some nerve.".to_owned()]
    );
}

#[test]
fn fighting_the_gambler_leaves_him_dead_in_your_world_only() {
    let mut sim = harbour();
    let player = sim.join(1);
    sim.equip(player, "sword");
    let bystander = sim.join(2);
    let grudge = sim.id::<MemoryDef>("grudge");
    memory::set(
        &mut sim.world,
        player,
        grudge,
        engine::core::script::Value::Bool(true),
    );
    let gambler = sim.npc("gambler");

    sim.talk(1, "gambler");
    assert!(sim.pick(1, "Then let's settle this.").is_none());
    let copies = sim.npcs("gambler_hostile");
    assert_eq!(copies.len(), 1);
    let copy = copies[0];
    assert!(!visibility::present(&sim.world, gambler, player));
    assert!(visibility::present(&sim.world, gambler, bystander));
    assert!(!visibility::present(&sim.world, copy, bystander));

    sim.run(0.5);
    let conn = sim.conn(1);
    sim.send(conn, AttackRequest { target: copy });
    assert!(
        sim.run_until(60.0, |world| stat::is_dead(world, copy)),
        "the copy never fell"
    );
    sim.run(0.5);
    assert!(sim.remembers(player, "dead"));
    assert!(!sim.remembers(player, "fighting"));
    assert!(!visibility::present(&sim.world, gambler, player));
    assert!(visibility::present(&sim.world, gambler, bystander));

    sim.later(1800.0);
    assert!(visibility::present(&sim.world, gambler, player));
}

/// What is made for one player alone is never there for everyone, whoever it was meant for having
/// gone or being no player at all.
#[test]
fn what_is_for_one_player_alone_is_for_nobody_where_there_is_no_such_player() {
    for (meant, there) in [(None, 1), (Some("baker"), 0)] {
        let mut spawn = json!({ "npc": "guard.npc.json", "spread": 1.5 });
        let mut loot = json!({ "items": [{ "item": path("item", "gold") }] });
        if meant.is_some() {
            spawn["seen_by"] = json!({ "type": "creature" });
            loot["seen_by"] = json!({ "type": "creature" });
        }
        let mut sim = harbour_of(|baker| {
            *baker = json!({ "script": chain(
                json!({ "when_talked_to": { "reach": 2.0 } }),
                json!([{ "spawn": spawn }, { "drop_loot": loot }, { "remember": {
                    "memory": "grudge", "who": told("player"),
                } }]),
            ) });
        });
        let player = sim.join(1);
        let (conn, target) = (sim.conn(1), sim.npc("baker"));
        sim.send(conn, InteractRequest { target });
        for _ in 0..20 {
            if !sim.remembers(player, "grudge") {
                sim.run(1.0);
            }
        }
        assert!(sim.remembers(player, "grudge"), "the baker never answered");
        let loot = sim.world.query::<&DroppedItem>().iter(&sim.world).count();
        assert_eq!(
            (sim.npcs("guard").len(), loot),
            (there, there),
            "for {meant:?}"
        );
    }
}

#[test]
fn summons_leave_with_their_owner() {
    let mut sim = harbour();
    let player = sim.join(1);
    sim.equip(player, "sword");
    let guard = sim.id::<NpcDef>("guard");
    summon(
        &mut sim.world,
        guard,
        2,
        Meters(1.5),
        player,
        Some(ClientId(1)),
        Some(player),
    );
    assert_eq!(sim.npcs("guard").len(), 2);

    sim.world.despawn(player);
    sim.tick();
    assert!(sim.npcs("guard").is_empty());
}

#[test]
fn a_townsperson_turned_hostile_can_be_fought_until_they_return_friendly() {
    let mut sim = harbour();
    let player = sim.join(1);
    sim.equip(player, "sword");
    let baker = sim.npc("baker");
    let full = stat::effective(&sim.world, baker, StatKind::Health);
    let conn = sim.conn(1);
    sim.send(conn, AttackRequest { target: baker });
    sim.run(4.0);
    assert_eq!(stat::effective(&sim.world, baker, StatKind::Health), full);

    sim.talk(1, "baker");
    sim.pick(1, "Your bread is stale.");
    sim.run(0.5);
    assert!(combat::attackable(&sim.world, player, baker));

    stat::apply_damage(&mut sim.world, baker, 10_000.0);
    sim.tick();
    assert!(stat::is_dead(&sim.world, baker));
    sim.run(12.0);
    let returned = sim.npcs("baker");
    let [back] = returned.as_slice() else {
        panic!("{} bakers stand in the harbour", returned.len());
    };
    assert_ne!(*back, baker);
    assert!(!stat::is_dead(&sim.world, *back));
    assert!(!combat::attackable(&sim.world, player, *back));
}

fn harbour() -> Sim {
    harbour_of(|_| {})
}

fn harbour_of(change: impl FnOnce(&mut Value)) -> Sim {
    let content = Game::new()
        .area(
            "harbour",
            &Map::open(15, 9),
            json!([
                {
                    "type": "life",
                    "who": [{ "what": "gambler.npc.json" }],
                    "at": { "x": 7.0, "y": 4.0 },
                    "when": {
                        "type": "and",
                        "of": [
                            { "type": "not", "of": { "type": "remembers", "memory": "fighting" } },
                            {
                                "type": "not",
                                "of": { "type": "remembered_within", "memory": "dead", "seconds": 1800 },
                            },
                        ],
                    },
                },
                { "type": "life", "who": [{ "what": "baker.npc.json" }], "at": { "x": 10.0, "y": 6.0 }, "respawn": 5.0 },
            ]),
        )
        .hero("harbour", 5.0, 4.0)
        .sword()
        .item(
            "gold",
            json!({ "category": "material", "stack": 100_000 }),
        )
        .npc("gambler", 40.0, gambling())
        .npc("gambler_hostile", 40.0, hostile_gambler())
        .npc("guard", 30.0, hunting(10.0))
        .edit("npc", "guard", |guard| {
            guard["skills"] = json!([{ "skill": path("skill", "strike") }]);
        })
        .npc(
            "baker",
            20.0,
            json!({ "script": script(json!({
                "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "bread" } },
                "bread": dialogue(
                    "Fresh bread!",
                    json!([{ "label": "Your bread is stale.", "to": "turn_hostile" }]),
                ),
                "turn_hostile": { "set_attitude": { "attitude": "hostile" } },
            })) }),
        )
        .edit("npc", "baker", |baker| {
            let mut does = json!({ "script": baker["script"] });
            change(&mut does);
            baker["script"] = does["script"].clone();
        })
        .memory("grudge", "never")
        .memory("fighting", "leaving_area")
        .memory("dead", "never")
        .shader("damage_pop")
        .vfx("defeated")
        .load();
    let mut sim = Sim::new(content);
    sim.serve("harbour")
        .accept::<InteractRequest>()
        .accept::<ConversationRequest>()
        .accept::<AttackRequest>()
        .add((
            interact::interact_request,
            dialogue::requests,
            combat::request,
            actor::playing::progress,
        ))
        .add((reward::kills, npc::defeated))
        .add(skill::hotbar::settle_basic_attack)
        .plan(skill::using::StepSkillUses::default())
        .plan((
            engine::systems::roster::ListRoster::default(),
            engine::core::script::run::FlowRunner::default(),
            npc::body::DriveBodies::default(),
            movement::AdvanceWalks::default(),
        ))
        .add((
            interact::interactions,
            (dialogue::hold, dialogue::refresh).chain(),
            (npc::clear_fallen, spawner::tend, npc::dismiss).chain(),
        ))
        .plan(stat::SettleVitals::default())
        .add(combat::defeats)
        .plan(actor::SettleActions::default());
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    sim
}

fn gambling() -> Value {
    json!({ "script": script(json!({
        "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "if" } },
        "if": {
            "if": { "holds": {
                "type": "about",
                "who": told("player"),
                "value": { "type": "remembered_within", "memory": "grudge", "seconds": 1800 },
            } },
            "to": { "yes": "grudging", "no": "hello" },
        },
        "grudging": dialogue("You've got some nerve.", json!([
            { "label": "Then let's settle this.", "to": "fighting" },
            { "label": "I'm leaving." },
        ])),
        "fighting": {
            "remember": { "memory": "fighting", "who": told("player") }, "to": { "next": "copy" },
        },
        "copy": { "spawn": {
            "npc": "gambler_hostile.npc.json", "spread": 1.5, "seen_by": told("player"),
        } },
        "hello": dialogue("Ten gold a roll.", json!([
            { "label": "Roll the dice.", "to": "stake" },
            { "label": "Not today." },
        ])),
        "stake": {
            "take": { "items": [{ "item": "gold.item.json", "count": 10 }], "who": told("player") },
            "to": { "next": "roll" },
        },
        "roll": { "one_of": [{ "share": 45, "to": "pay" }, { "share": 55, "to": "house" }] },
        "pay": {
            "give": { "item": "gold.item.json", "count": 20, "who": told("player") },
            "to": { "next": "luck" },
        },
        "luck": dialogue("Beginner's luck.", json!([
            { "label": "Roll again.", "to": "stake" },
            { "label": "Quit." },
        ])),
        "house": dialogue("The house wins!", json!([
            { "label": "Roll again.", "to": "stake" },
            { "label": "You're cheating.", "to": "grudge" },
            { "label": "Leave." },
        ])),
        "grudge": {
            "remember": { "memory": "grudge", "who": told("player") }, "to": { "next": "guards" },
        },
        "guards": { "spawn": {
            "npc": "guard.npc.json", "count": 2, "spread": 1.5, "seen_by": told("player"),
        } },
    })) })
}

fn hostile_gambler() -> Value {
    let mut copy = hunting(10.0);
    let falls = chain(
        json!({ "when_defeated": {} }),
        json!([
            { "remember": { "memory": "fighting", "value": false, "who": told("victor") } },
            { "remember": { "memory": "dead", "who": told("victor") } },
        ]),
    );
    let nodes = copy["script"]["nodes"].as_object_mut();
    nodes
        .expect("the nodes of a hunter")
        .extend(falls["nodes"].as_object().expect("nodes").clone());
    copy["skills"] = json!([{ "skill": path("skill", "strike") }]);
    copy
}

fn lose_at_dice(sim: &mut Sim, client: u32) {
    sim.talk(client, "gambler");
    let mut roll = "Roll the dice.";
    for _ in 0..40 {
        let at_the_table = sim.pick(client, roll).expect("still at the table");
        if sim.lines(&at_the_table) == ["The house wins!"] {
            return;
        }
        roll = "Roll again.";
    }
    panic!("never lost a roll");
}

#[test]
fn a_command_spawns_npcs_where_it_names_carrying_the_status_it_names_if_any_and_none_in_another_area()
 {
    let mut sim = yard();
    sim.join(1);
    let snared = sim.id::<StatusEffectDef>("snared");

    command(&mut sim, "/spawn hunter, 2, yard, 4, 4, , snared");
    sim.tick();
    let spawned = sim.npcs("hunter");
    assert_eq!(spawned.len(), 2, "as many as the command names");
    for hunter in spawned {
        let at = movement::position(&sim.world, hunter).expect("a spawned hunter's spot");
        assert!(
            at.distance(Pos::new(4.0, 4.0)) < Meters(2.0),
            "spawned around the place named: {at:?}"
        );
        assert!(
            status::has(&sim.world, hunter, snared),
            "spawned carrying the status named"
        );
    }

    command(&mut sim, "/spawn hunter, 1, yard, 13.5, 6.5, 1, snared");
    sim.tick();
    let raised = sim
        .npcs("hunter")
        .into_iter()
        .find(|hunter| standing(&sim.world, *hunter).is_some_and(|at| at.storey == Storey(1)))
        .expect("a hunter spawned on the platform");
    assert!(
        status::has(&sim.world, raised, snared),
        "one spawned on a floor over the ground carries the status named as well"
    );

    command(&mut sim, "/spawn hunter, 1, yard, 16, 4");
    sim.tick();
    let plain = sim
        .npcs("hunter")
        .into_iter()
        .find(|hunter| {
            movement::position(&sim.world, *hunter)
                .is_some_and(|at| at.distance(Pos::new(16.0, 4.0)) < Meters(2.0))
        })
        .expect("a hunter spawned with the status left out");
    assert!(
        !status::has(&sim.world, plain, snared),
        "the status left out, none is put on it"
    );

    command(&mut sim, "/spawn hunter, 1, wood, 4, 4, , snared");
    assert_eq!(
        sim.npcs("hunter").len(),
        4,
        "a place in another area spawns nobody here"
    );

    command(&mut sim, "/muster 3");
    sim.tick();
    let hunters = sim.npcs("hunter");
    let at_the_gate = |hunter: &&Entity| {
        movement::position(&sim.world, **hunter)
            .is_some_and(|at| at.distance(Pos::new(7.0, 7.5)) < Meters(2.5))
    };
    assert_eq!(
        hunters.iter().filter(at_the_gate).count(),
        6,
        "as many as the count works out, around the place called by its name"
    );
}

/// An open yard, a wood, and a command to spawn npcs at a place carrying a status: the status put
/// on every npc around the place once they stand there.
fn yard() -> Sim {
    let stone = path("material", "stone");
    let platform = [(12.0, 1.0), (19.0, 1.0), (19.0, 8.0), (12.0, 8.0)]
        .map(|(x, y)| json!({ "x": x, "y": y }));
    let gate =
        [(6.0, 6.5), (8.0, 6.5), (8.0, 8.5), (6.0, 8.5)].map(|(x, y)| json!({ "x": x, "y": y }));
    let scene = json!([
        {
            "type": "floor", "floor": path("floor", "slab"), "outline": platform,
            "height": 3.0, "storey": 1,
        },
        {
            "type": "place", "name": "gate", "outlines": [gate],
            "script": chain(json!({ "when_entered": {} }), json!([
                { "wait": { "seconds": 1.0 } },
            ])),
        },
    ]);
    let content = Game::new()
        .area("yard", &Map::open(20, 9), scene)
        .sfx("creak")
        .shader_on("stone", engine::systems::area::stages::PROP)
        .row("material", "stone", json!({ "drawn_by": { "shader": path("shader", "stone") }, "footstep": path("sound", "creak") }))
        .row(
            "floor",
            "slab",
            json!({
                "made_of": stone,
}),
        )
        .area("wood", &Map::open(6, 6), json!([]))
        .hero("yard", 10.0, 4.0)
        .npc("hunter", 100.0, json!({}))
        .asset("icons/status.png", testkit::png(1, 1))
        .status("snared",
            json!({ "name": "Snared", "icon": "icons/status.png", "kind": "debuff" }),
        )
        .row(
            "command",
            "spawn",
            json!({
                "inputs": [
                    { "name": "npc", "takes": "npc" },
                    { "name": "count", "takes": "integer", "optional": true, "default": 1 },
                    { "name": "at", "takes": "place" },
                    { "name": "status", "takes": "status_effect", "optional": true },
                ],
                "script": script(json!({
                    "when_sent": { "when_sent": {}, "to": { "next": "spawn" } },
                    "spawn": {
                        "spawn": {
                            "npc": told("npc"), "count": told("count"), "spread": 1.5, "at": told("at"),
                        },
                        "to": { "next": "if" },
                    },
                    "if": {
                        "if": { "holds": { "type": "present", "value": told("status") } },
                        "to": { "yes": "wait" },
                    },
                    "wait": { "wait": { "seconds": 0.0 }, "to": { "next": "apply" } },
                    "apply": { "apply": {
                        "status": told("status"),
                        "for": 60.0,
                        "who": { "type": "everyone", "among": "npcs", "within": 3.0, "from": told("at") },
                    } },
                })),
            }),
        )
        .row(
            "command",
            "muster",
            json!({
                "inputs": [{ "name": "pairs", "takes": "integer" }],
                "script": chain(json!({ "when_sent": {} }), json!([
                    { "spawn": {
                        "npc": path("npc", "hunter"),
                        "count": { "type": "*", "a": told("pairs"), "b": 2 },
                        "spread": 1.0,
                        "at": { "place": "gate" },
                    } },
                ])),
            }),
        )
        .load();
    let mut sim = Sim::new(content);
    sim.serve("yard")
        .accept::<TerminalInput>()
        .message::<bevy_terminal::TerminalCommanded>()
        .message::<ToClient<TerminalLine>>()
        .add((chat::hear, command::run, command::retire))
        .plan((
            engine::systems::roster::ListRoster::default(),
            engine::core::script::run::FlowRunner::default(),
        ));
    chat::route_lines(&mut sim.world);
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    sim
}

/// The player sends `line` through their terminal, and the server takes it.
fn command(sim: &mut Sim, line: &str) {
    let conn = sim.conn(1);
    sim.send(
        conn,
        TerminalInput {
            text: line.to_owned(),
            channel: ChatChannel::Area.terminal(),
            embeds: Vec::new(),
        },
    );
    sim.tick();
}
