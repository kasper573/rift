use std::sync::LazyLock;

use bevy_ecs::prelude::*;
use engine::core::content::id::Leaf;
use engine::core::content::{Content, ContentScope, with_content};
use engine::core::math::{Offset, Pos};
use engine::core::units::Meters;
use engine::systems::area::AreaDef;
use engine::systems::combat::{self, AttackRequest};
use engine::systems::dialogue::{self, ConversationRequest};
use engine::systems::held_ground;
use engine::systems::interact::{self, InteractRequest};
use engine::systems::movement::{self, position};
use engine::systems::npc::{self, NpcDef};
use engine::systems::stat::{self, StatKind};
use engine::systems::{actor, skill};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, chain, path, told};

/// The rows every script under test names, loaded once a process.
pub fn content() -> &'static Content {
    static CONTENT: LazyLock<Content> = LazyLock::new(|| game().load());
    &CONTENT
}

/// Reads a value as the loader would, with every row key resolved against the test game.
pub fn parse<T: DeserializeOwned>(value: Value) -> T {
    parse_in(content(), value)
}

pub fn parse_in<T: DeserializeOwned>(content: &Content, value: Value) -> T {
    let (result, scope) = with_content(ContentScope::of(content), || {
        serde_json::from_value::<T>(value.clone())
    });
    let problems: Vec<_> = scope.leaves().iter().filter_map(Leaf::reported).collect();
    assert!(problems.is_empty(), "{problems:?} in {value}");
    result.unwrap_or_else(|error| panic!("{error} in {value}"))
}

/// A fighter alone in the middle of a field, where the test game's characters can be set loose.
pub fn field() -> (Sim, Entity) {
    let mut sim = Sim::new(content().clone());
    sim.serve("field")
        .accept::<InteractRequest>()
        .accept::<ConversationRequest>()
        .accept::<AttackRequest>()
        .add((
            interact::interact_request,
            combat::request,
            dialogue::requests,
            actor::playing::progress,
        ))
        .plan(skill::using::StepSkillUses::default())
        .plan((
            engine::systems::roster::ListRoster::default(),
            engine::core::script::run::FlowRunner::default(),
            npc::body::DriveBodies::default(),
            movement::AdvanceWalks::default(),
        ))
        .add((interact::interactions, dialogue::hold, dialogue::refresh))
        .plan(stat::SettleVitals::default())
        .add((combat::defeats, skill::hotbar::settle_basic_attack))
        .plan(actor::SettleActions::default());
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    let player = sim.join(1);
    sim.equip(player, "sword");
    sim.run(0.5);
    (sim, player)
}

/// The character of the npc row under `key`, spawned `offset` away from `near`, in `pack`.
pub fn spawn(sim: &mut Sim, key: &str, near: Entity, offset: Offset<Meters>, pack: u32) -> Entity {
    let at: Pos<Meters> = position(&sim.world, near).expect("a position") + offset;
    let area = sim.id::<AreaDef>("field");
    let def = sim.id::<NpcDef>(key);
    let pack = sim.pack(pack);
    npc::spawn(&mut sim.world, def, at, area, Some(pack))
}

pub fn health(sim: &Sim, who: Entity) -> f32 {
    stat::effective(&sim.world, who, StatKind::Health)
}

pub fn game() -> Game {
    let fighter = |routine: &str| json!({ "routines": [{ "routine": path("routine", routine), "with": { "aggro": 4.0 } }] });
    Game::new()
        .area("field", &Map::open(32, 32), json!([]))
        .area("forest", &Map::open(8, 20), json!([]))
        .area("vault", &Map::open(8, 8), json!([]))
        .edit("area", "vault", |vault| {
            vault["private"] = json!({
                "players": [1, 2],
                "price": [{ "item": "gold.item.json" }],
                "says": {
                    "empty": "Nothing is inserted.",
                    "wrong": "{items} is not what it takes.",
                    "right": "That is what it takes.",
                },
                "cooldown": 60.0,
                "goals": [{ "task": { "task": "open_the_gate", "label": "Open the gate" } }],
                "empties_after": 300.0,
                "closes_after": 30.0,
            })
        })
        .hero("field", 8.0, 8.0)
        .sword()
        .npc("fighter", 30.0, json!({}))
        .npc("hunter", 30.0, fighter("hunts"))
        .npc("guard", 30.0, fighter("defends"))
        .npc("chief", 30.0, fighter("protects"))
        .npc(
            "bat",
            30.0,
            json!({ "script": { "nodes": {
                "when_started": { "when_started": {}, "to": { "next": "turn_hostile" } },
                "turn_hostile": {
                    "set_attitude": { "attitude": "hostile" }, "to": { "next": "wander" },
                },
                "wander": { "wander": { "priority": 1 }, "to": { "next": "wait" } },
                "wait": { "wait": { "seconds": 1 }, "to": { "next": "wander" } },
            } } }),
        )
        .npc("brawler", 30.0, fighter("brawls"))
        .edit("npc", "fighter", striking)
        .edit("npc", "hunter", striking)
        .edit("npc", "guard", striking)
        .edit("npc", "chief", striking)
        .edit("npc", "bat", striking)
        .edit("npc", "brawler", striking)
        .routine("hunts", fights_nearest("characters"))
        .routine("defends", fights_nearest("attackers"))
        .routine("protects", fights_nearest("pack_attackers"))
        .routine("brawls", fights_nearest("npcs"))
        .item(
            "gold",
            json!({ "name": "Gold", "category": "material", "stack": 1000 }),
        )
        .stance("shield", "off_hand")
        .equipment("pass", json!({ "stance": "shield" }))
        .item(
            "map",
            json!({
                "category": "material",
                "script": chain(json!({ "when_used": {} }), json!([
                    { "notify": { "notice": gulls(), "who": { "type": "user" } } },
                ])),
            }),
        )
        .memory("bribed", "never")
        .memory("sided", "never")
        .memory("looted", "never")
        .status(
            "guarded",
            json!({
                "name": "Guarded",
                "icon": "icons/status.png",
                "description": "Guarded.",
                "kind": "buff",
            }),
        )
        .status(
            "blessed",
            json!({
                "name": "Blessed",
                "icon": "icons/status.png",
                "description": "Blessed.",
                "kind": "buff",
            }),
        )
        .asset("icons/status.png", testkit::png(1, 1))
        .quest(
            "x_marks",
            json!({
                "name": "X Marks the Spot",
                "category": "Mysteries",
                "blurb": "Dig.",
                "goals": [{ "task": { "task": "find_stone", "label": "Find the stone" } }],
                "hand_over": "Here.",
            }),
        )
        .quest(
            "plea",
            json!({
                "name": "The Plea",
                "category": "Errands",
                "blurb": "Answer.",
                "goals": [{ "decide": {
                    "label": "Answer",
                    "paths": [
                        { "path": "Give them", "means": "Given" },
                        { "path": "Keep them", "means": "Kept" },
                    ],
                } }],
            }),
        )
        .row(
            "shop",
            "box",
            json!({
                "mark": testkit::mark("merchant"),
                "buys_back": 12,
                "name": "Honesty box",
                "sells": [
                    {
                        "item": "pass.item.json",
                        "price": [{ "item": "gold.item.json", "count": 3 }],
                    },
                ],
            }),
        )
        .mark("merchant")
        .sfx("waves")
        .sfx("ui_pick")
        .sfx("ui_refuse")
        .sfx("ui_close")
        .shader("damage_pop")
        .vfx("healed")
        .edit("effect", "healed", |healed| {
            healed["params"] =
                json!({ "core": [255, 255, 255], "body": [255, 255, 255], "size": 1.0 });
        })
        .shader("heal_pop")
        .vfx("defeated")
}

/// A temperament that fights the nearest of `among` within its aggro, and roams while none is.
fn fights_nearest(among: &str) -> Value {
    json!({
        "asks": { "aggro": {} },
        "script": { "nodes": {
            "when_started": { "when_started": {}, "to": { "next": "turn_hostile" } },
            "turn_hostile": { "set_attitude": { "attitude": "hostile" }, "to": { "next": "look" } },
            "look": {
                "keep": {
                    "name": "target",
                    "value": { "type": "nearest", "among": among, "within": told("aggro") },
                },
                "reads": { "aggro": { "when_started": "aggro" } },
                "to": { "next": "found" },
            },
            "found": {
                "if": { "holds": { "type": "present", "value": told("target") } },
                "reads": { "target": { "look": "target" } },
                "to": { "yes": "attack", "no": "wander" },
            },
            "attack": {
                "attack": { "target": told("target"), "within": told("aggro"), "priority": 5 },
                "reads": {
                    "aggro": { "when_started": "aggro" },
                    "target": { "look": "target" },
                },
                "to": { "next": "look", "if_unable": "look" },
            },
            "wander": { "wander": { "priority": 1 }, "to": { "next": "wait" } },
            "wait": { "wait": { "seconds": 0 }, "to": { "next": "look" } },
        } },
    })
}

fn striking(npc: &mut Value) {
    npc["skills"] = json!([{ "skill": "strike.skill.json" }]);
}

pub fn gulls() -> Value {
    narration("Gulls squabble.")
}

pub fn sails() -> Value {
    narration("A sail on the horizon.")
}

fn narration(text: &str) -> Value {
    json!({ "text": text, "as": { "narration": { "heading": "Shore", "sound": "waves.sound" } } })
}
