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
use testkit::{Game, Map, Sim, dialogue, hunting, path};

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
    assert!(!combat::attackable(&sim.world, player, baker));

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
    let content = Game::new()
        .area(
            "harbour",
            &Map::open(15, 9),
            json!([
                {
                    "type": "resident",
                    "npc": "gambler.npc.json",
                    "at": { "x": 7.0, "y": 4.0 },
                    "shown": {
                        "type": "all",
                        "of": [
                            { "type": "not", "of": { "type": "memory", "memory": "fighting.memory.json" } },
                            {
                                "type": "not",
                                "of": { "type": "set_within", "memory": "dead.memory.json", "seconds": 1800 },
                            },
                        ],
                    },
                },
                { "type": "resident", "npc": "baker.npc.json", "at": { "x": 10.0, "y": 6.0 }, "respawn": 5.0 },
            ]),
        )
        .hero("harbour", 5.0, 4.0)
        .sword()
        .item(
            "gold",
            json!({ "kind": { "type": "resource" }, "modules": [{ "type": "stack", "max": 100_000 }] }),
        )
        .npc("gambler", 40.0, json!([{ "type": "script", "script": "gambler_roll.script.json" }]))
        .script("gambler_roll", "npc", gambling())
        .npc(
            "gambler_hostile",
            40.0,
            json!([
                { "type": "script", "script": "gambler_hostile_hunt.script.json" },
                { "type": "script", "script": "gambler_hostile_defeat.script.json" },
            ]),
        )
        .row("script", "gambler_hostile_hunt", hunting(10.0))
        .script(
            "gambler_hostile_defeat",
            "npc",
            json!({
                "defeated": { "type": "on", "event": "defeated", "next": "over" },
                "over": { "type": "forget", "memories": ["fighting.memory.json"], "next": "dead" },
                "dead": { "type": "remember", "memory": "dead.memory.json" },
            }),
        )
        .edit("npc", "gambler_hostile", |copy| copy["basic_attack"] = json!(path("skill", "strike")))
        .npc("guard", 30.0, json!([{ "type": "script", "script": "guard_hunt.script.json" }]))
        .row("script", "guard_hunt", hunting(10.0))
        .edit("npc", "guard", |guard| guard["basic_attack"] = json!(path("skill", "strike")))
        .npc(
            "baker",
            20.0,
            json!([{ "type": "script", "script": "baker_talk.script.json" }]),
        )
        .script(
            "baker_talk",
            "npc",
            json!({
                "interacted": {
                    "type": "on",
                    "event": "interacted",
                    "verb": "talk",
                    "reach": 2.0,
                    "next": "hello",
                },
                "hello": {
                    "type": "dialogue",
                    "lines": [{ "by": { "type": "narrator" }, "text": ["Fresh bread!"] }],
                    "choices": [{ "label": ["Your bread is stale."], "to": "angry" }],
                },
                "angry": { "type": "set_attitude", "attitude": "hostile" },
            }),
        )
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
        .plan(skill::casting::StepCasts::default())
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
    json!({
            "interacted": {
                "type": "on",
                "event": "interacted",
                "verb": "talk",
                "reach": 2.0,
                "next": "holds_grudge",
            },
            "holds_grudge": {
                "type": "if",
                "test": { "type": "set_within", "memory": "grudge.memory.json", "seconds": 1800 },
                "yes": "grudging",
                "no": "hello",
            },
            "hello": dialogue("Ten gold a roll.", json!([
                { "label": ["Roll the dice."], "to": "stake" },
                { "label": ["Not today."] },
            ])),
            "stake": { "type": "items", "take": [{ "item": "gold.item.json", "count": 10 }], "done": "roll" },
            "roll": { "type": "random", "weights": [45, 55], "outputs": ["payout", "wins"] },
            "payout": { "type": "items", "give": [{ "item": "gold.item.json", "count": 20 }], "done": "loses" },
            "loses": dialogue("Beginner's luck.", json!([
                { "label": ["Roll again."], "to": "stake" },
                { "label": ["Quit."] },
            ])),
            "wins": dialogue("The house wins!", json!([
                { "label": ["Roll again."], "to": "stake" },
                { "label": ["You're cheating."], "to": "remember_grudge" },
                { "label": ["Leave."] },
            ])),
            "remember_grudge": { "type": "remember", "memory": "grudge.memory.json", "next": "guards" },
            "guards": {
                "type": "spawn_npcs",
                "npc": "guard.npc.json",
                "count": 2,
                "spread": 1.5,
                "near": "owner",
                "shown": "subject",
            },
            "grudging": dialogue("You've got some nerve.", json!([
                { "label": ["Then let's settle this."], "to": "remember_fight" },
                { "label": ["I'm leaving."] },
            ])),
            "remember_fight": { "type": "remember", "memory": "fighting.memory.json", "next": "copy" },
            "copy": {
                "type": "spawn_npcs",
                "npc": "gambler_hostile.npc.json",
                "count": 1,
                "spread": 1.5,
                "near": "owner",
                "shown": "subject",
            },
    })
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
}

/// An open yard, a wood, and a command to spawn npcs at a place carrying a status: the status put
/// on every npc around the place once they stand there.
fn yard() -> Sim {
    let stone = path("prop_material", "stone");
    let platform = [(12.0, 1.0), (19.0, 1.0), (19.0, 8.0), (12.0, 8.0)]
        .map(|(x, y)| json!({ "x": x, "y": y }));
    let scene = json!([{
        "type": "floor", "floor": path("floor", "slab"), "outline": platform,
        "height": 3.0, "storey": 1,
    }]);
    let content = Game::new()
        .area("yard", &Map::open(20, 9), scene)
        .sfx("creak")
        .row("surface", "boards", json!({ "name": "Boards", "footstep": path("sfx", "creak") }))
        .shader_on("stone", engine::systems::area::stages::PROP)
        .row("prop_material", "stone", json!({ "shader": path("vfx_shader", "stone") }))
        .row(
            "floor",
            "slab",
            json!({
                "name": "Slab",
                "look": {
                    "type": "slab", "material": stone, "tile": 2.0, "thick": 0.2,
                    "surface": path("surface", "boards"),
                },
            }),
        )
        .area("wood", &Map::open(6, 6), json!([]))
        .hero("yard", 10.0, 4.0)
        .npc("hunter", 100.0, json!([]))
        .asset("icons/status.png", testkit::png(1, 1))
        .row(
            "status_effect",
            "snared",
            json!({ "name": "Snared", "icon": "icons/status.png", "category": "debuff" }),
        )
        .row(
            "script",
            "spawn",
            json!({
                "runs_on": "command",
                "variables": {
                    "npc": { "type": "row", "table": "npc" },
                    "count": { "type": "integer", "default": 1 },
                    "at": { "type": "place" },
                    "status": { "type": "row", "table": "status_effect" },
                },
                "nodes": {
                    "sent": { "type": "on", "event": "invoked", "next": "spawn" },
                    "spawn": {
                        "type": "spawn_npcs",
                        "npc": { "var": "npc" },
                        "count": { "var": "count" },
                        "spread": 1.5,
                        "near": { "place": { "var": "at" } },
                        "shown": "everyone",
                        "next": "stays",
                    },
                    "stays": { "type": "if", "test": { "type": "given", "var": "status" }, "yes": "settle" },
                    "settle": { "type": "wait", "seconds": 0.0, "at_most": 1.0, "next": "hold" },
                    "hold": {
                        "type": "apply_status",
                        "who": {
                            "type": "around",
                            "among": "npcs",
                            "within": 3.0,
                            "from": { "var": "at" },
                        },
                        "effect": { "var": "status" },
                        "seconds": 60.0,
                    },
                },
            }),
        )
        .row(
            "command",
            "spawn",
            json!({ "script": path("script", "spawn"), "inputs": [
                    { "name": "npc" },
                    { "name": "count", "optional": true },
                    { "name": "at" },
                    { "name": "status", "optional": true },
                ] }),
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
