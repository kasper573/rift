use engine::systems::area::AREA_RUNNER;
use engine::systems::area::OBJECT_RUNNER;
use engine::systems::area::spawnable::SPAWNABLE_RUNNER;
use engine::systems::command::COMMAND_RUNNER;
use engine::systems::crafting::RECIPE_BOOK_RUNNER;
use engine::systems::item::ITEM_RUNNER;
use engine::systems::mount::MOUNT_RUNNER;
use engine::systems::npc::NPC_RUNNER;
use engine::systems::quest::QUEST_RUNNER;
use engine::systems::resource::RESOURCE_RUNNER;
use engine::systems::shop::SHOP_RUNNER;
use engine::systems::skill::SKILL_RUNNER;
use engine::systems::status::STATUS_EFFECT_RUNNER;
use std::sync::Arc;

use engine::core::content::serial::TypeTag;
use engine::core::content::{Content, ContentFile, ContentId};
use engine::core::content::{ContentScope, with_content};
use engine::core::math::Pos;
use engine::core::script::EventKind;
use engine::core::script::ListedScriptModule;
use engine::core::script::RunnerKind;
use engine::core::script::ScriptModule;
use engine::core::script::compile::compile_owner;
use engine::core::script::{Expr, ScriptError};
use engine::core::script::{Procedure, ReachDef, ScriptEffect};
use engine::systems::area::AreaDef;
use engine::systems::area::Place;
use engine::systems::area::Started;
use engine::systems::area::Warps;
use engine::systems::interact::Interacted;
use engine::systems::item::ItemDef;
use engine::systems::item::effects::{Gives, PaysItems, Takes};
use engine::systems::memory::MemoryDef;
use engine::systems::memory::Remembers;
use engine::systems::notification::NotificationDef;
use engine::systems::notification::Notifies;
use engine::systems::npc::NpcModule;
use engine::systems::quest::QuestDef;
use engine::systems::quest::{Completes, Decides};
use engine::systems::shop::OpensShop;
use engine::systems::shop::ShopDef;
use serde_json::{Value, json};

use crate::game::{content, game, module, parse, parse_in};
use testkit::{Declared, path};

const OWNERS: [RunnerKind; 8] = [
    OBJECT_RUNNER,
    NPC_RUNNER,
    ITEM_RUNNER,
    AREA_RUNNER,
    QUEST_RUNNER,
    SHOP_RUNNER,
    RESOURCE_RUNNER,
    RECIPE_BOOK_RUNNER,
];

#[test]
fn every_capability_compiles_for_exactly_the_owners_it_lists() {
    let capabilities = every_capability();
    for owner in OWNERS {
        let probes = capabilities
            .iter()
            .enumerate()
            .fold(game(), |game, (index, value)| {
                game.row(
                    "script",
                    &format!("probe_{index}"),
                    json!({
                        "runs_on": owner,
                        "nodes": { "on": entry(owner, "do"), "do": value },
                    }),
                )
            });
        let content = probes.load();
        for (index, value) in capabilities.iter().enumerate() {
            let parsed: ScriptEffect = parse_in(&content, value.clone());
            let kind = parsed.name();
            let allowed = parsed.owners().is_empty() || parsed.owners().contains(&owner);
            let script: ScriptModule = parse_in(
                &content,
                json!({ "script": path("script", &format!("probe_{index}")) }),
            );
            let compiled = compile_in(&content, owner, &[&script]);
            assert_eq!(
                compiled.is_ok(),
                allowed,
                "{kind} for {owner:?}: {:?}",
                compiled.err().map(|error| error.to_string())
            );
        }
    }
}

#[test]
fn a_script_module_reads_and_writes_as_a_row_lists_it() {
    let module = module("flow_pay_later");
    let (listed, _) = with_content(ContentScope::of(content()), || {
        serde_json::to_value(NpcModule::Script(module.clone()))
    });
    let listed = listed.expect("an npc's script module writes");
    assert_eq!(
        TypeTag::of_json(&listed).as_deref(),
        Some(ScriptModule::TAG)
    );
    let ListedScriptModule::Script(read) =
        parse_in::<ListedScriptModule>(content(), listed.clone());
    let (written, _) = with_content(ContentScope::of(content()), || {
        serde_json::to_value(ListedScriptModule::Script(read))
    });
    assert_eq!(written.expect("the listed module writes"), listed);
}

#[test]
fn may_do_lists_exactly_what_a_script_reaches_deciding_a_path_and_both_arrows_of_an_if() {
    let gold = id::<ItemDef>("gold");
    let pass = id::<ItemDef>("pass");
    let bribed = id::<MemoryDef>("bribed");
    let honesty_box = id::<ShopDef>("box");
    let place = Place {
        area: id::<AreaDef>("forest"),
        at: Pos::new(3.0, 18.0),
    };

    let procedures = compile(NPC_RUNNER, &[&module("compile_may_do")]).expect("compiles");
    let may_do = &procedures[0].may_do;

    assert_eq!(may_do.answers, vec![EventKind::of::<Interacted>()]);
    assert_eq!(may_do.dialogue, vec!["hello"]);
    assert!(may_do.calls.is_empty());
    assert!(may_do.waits);
    assert_eq!(may_do.reaches.len(), 6, "{:?}", may_do.reaches);
    assert!(reaches(may_do, Takes(gold)));
    assert!(reaches(may_do, Gives(pass)));
    assert!(reaches(may_do, Warps(place)));
    assert!(reaches(may_do, Remembers(bribed)));
    assert!(reaches(may_do, OpensShop(honesty_box)));
    assert!(reaches(may_do, PaysItems));

    let procedures = compile(NPC_RUNNER, &[&module("calls_helper")]).expect("compiles");
    let may_do = &procedures[0].may_do;
    assert_eq!(may_do.calls, vec![path("script", "helper")]);
    assert_eq!(may_do.answers, vec![EventKind::of::<Started>()]);
    assert!(may_do.reaches.is_empty());
    assert!(!may_do.waits);
    {
        let procedures = compile(NPC_RUNNER, &[&module("compile_decision")]).expect("compiles");
        let reaches = &procedures[0].may_do.reaches;

        assert!(
            reaches_in(reaches, Decides(id::<QuestDef>("plea"))),
            "{reaches:?}"
        );
        assert!(
            !reaches_in(reaches, Completes(id::<QuestDef>("plea"))),
            "{reaches:?}"
        );
    }
    {
        let procedures = compile(AREA_RUNNER, &[&module("compile_if_taken")]).expect("compiles");

        let reaches = &procedures[0].may_do.reaches;
        for notification in ["gulls", "intro"] {
            let notifies = Notifies(id::<NotificationDef>(notification));
            assert!(reaches_in(reaches, notifies), "{reaches:?}");
        }
    }
}

#[test]
fn every_expression_shape_serializes_back_to_the_json_it_was_read_from() {
    let shapes = json!([
        true,
        3,
        2.5,
        "text",
        { "var": "aggro" },
        { "type": "local", "local": "target" },
        { "type": "state", "state": "count" },
        { "type": "event", "event": "started" },
        { "type": "all", "of": [true, { "type": "not", "of": false }] },
        { "type": "any", "of": [false] },
        { "type": "join", "of": ["a", "b"] },
        { "type": "round", "of": 2.5 },
        { "type": "not_equal", "a": { "var": "aggro" }, "b": 4 },
        { "type": "at_least", "a": { "var": "aggro" }, "b": 4 },
        { "type": "divide", "a": 9, "b": 3 }
    ]);
    for shape in shapes.as_array().expect("a list") {
        let expr: Expr = parse(shape.clone());
        assert_eq!(serde_json::to_value(&expr).expect("json"), *shape);
    }
}

#[test]
fn a_script_the_compiler_cannot_run_safely_is_refused_naming_why() {
    {
        for (name, kept) in [
            ("Hello_2", true),
            ("has space", false),
            ("dash-ed", false),
            ("ünï", false),
            ("", false),
        ] {
            let content = game()
                .row(
                    "script",
                    "named",
                    json!({
                        "runs_on": NPC_RUNNER,
                        "nodes": {
                            "on": entry(NPC_RUNNER, name),
                            name: { "type": "wait", "seconds": 1, "at_most": 1.0 },
                        },
                    }),
                )
                .load();
            let script: ScriptModule =
                parse_in(&content, json!({ "script": path("script", "named") }));
            let compiled = compile_in(&content, NPC_RUNNER, &[&script]);
            assert_eq!(
                compiled.as_ref().map(|_| ()).map_err(|error| error.rule),
                if kept { Ok(()) } else { Err("invalid name") },
                "a node named {name:?}"
            );
        }
    }
    {
        let error = compile(NPC_RUNNER, &[&module("compile_loop")])
            .err()
            .expect("refused");

        assert_eq!(error.rule, "loop without a wait");
        assert_eq!(error.expected, "a → b → a");
    }
    {
        let error = compile(NPC_RUNNER, &[&module("compile_too_many")])
            .err()
            .expect("refused");

        assert_eq!(error.rule, "too many steps");
    }
    {
        for key in ["compile_effect", "compile_query"] {
            let error = compile(NPC_RUNNER, &[&module(key)]).err().expect("refused");

            assert_eq!(error.rule, "unknown task");
            assert_eq!(error.node.as_deref(), Some("a"));
        }
    }
    {
        let error = compile(NPC_RUNNER, &[&module("calls_loops")])
            .err()
            .expect("refused");

        assert_eq!(error.rule, "runs itself");
        assert!(error.expected.contains("loops"), "{}", error.expected);
    }
    {
        compile(SHOP_RUNNER, &[&module("compile_trade_field")]).expect("compiles");

        let error = compile(OBJECT_RUNNER, &[&module("compile_event_field")])
            .err()
            .expect("refused");

        assert_eq!(error.rule, "unknown field");
    }
}

fn id<Row: ContentFile>(key: &str) -> ContentId<Row> {
    content()
        .declared::<Row>(key)
        .expect("a row of the test game")
}

fn compile(
    owner: RunnerKind,
    modules: &[&ScriptModule],
) -> Result<Vec<Arc<Procedure>>, ScriptError> {
    compile_in(content(), owner, modules)
}

fn compile_in(
    content: &Content,
    owner: RunnerKind,
    modules: &[&ScriptModule],
) -> Result<Vec<Arc<Procedure>>, ScriptError> {
    compile_owner(content, owner, "test", modules).map_err(|mut errors| errors.remove(0).error)
}

fn entry(owner: RunnerKind, next: &str) -> Value {
    match owner {
        OBJECT_RUNNER | SPAWNABLE_RUNNER | NPC_RUNNER => json!({
            "type": "on", "event": "interacted", "verb": "talk", "reach": 2.0, "next": next
        }),
        ITEM_RUNNER | SKILL_RUNNER => {
            json!({ "type": "on", "event": "used", "next": next })
        }
        AREA_RUNNER => json!({ "type": "on", "event": "discovered", "next": next }),
        QUEST_RUNNER => json!({ "type": "on", "event": "accepted", "next": next }),
        SHOP_RUNNER => json!({ "type": "on", "event": "bought", "next": next }),
        RESOURCE_RUNNER => json!({ "type": "on", "event": "extracted", "next": next }),
        RECIPE_BOOK_RUNNER => json!({ "type": "on", "event": "crafted", "next": next }),
        STATUS_EFFECT_RUNNER | MOUNT_RUNNER => {
            json!({ "type": "on", "event": "activated", "next": next })
        }
        COMMAND_RUNNER => json!({ "type": "on", "event": "invoked", "next": next }),
        _ => unreachable!("no entry for {owner:?}"),
    }
}

fn every_capability() -> Vec<Value> {
    vec![
        json!({ "type": "warp", "to": { "area": "forest.area", "x": 3.0, "y": 18.0 } }),
        json!({ "type": "heal", "by": "full" }),
        json!({ "type": "damage", "by": 10.0 }),
        json!({ "type": "apply_status", "effect": "guarded.status_effect.json", "power": 10.0, "seconds": 10.0 }),
        json!({ "type": "remove_status", "category": "debuff" }),
        json!({ "type": "items", "take": [{ "item": "gold.item.json" }] }),
        json!({ "type": "use_item", "item": "map.item.json" }),
        json!({ "type": "equip", "item": "pass.item.json" }),
        json!({ "type": "unequip", "item": "pass.item.json" }),
        json!({ "type": "drop_items", "item": "gold.item.json", "count": 1 }),
        json!({ "type": "spawn_ground_items", "items": [{ "item": "gold.item.json" }], "for": "subject" }),
        json!({ "type": "clear_ground_items", "within": 10.0 }),
        json!({
            "type": "move_items", "from": { "type": "subject" }, "to": { "type": "subject" },
            "items": [{ "item": "gold.item.json" }]
        }),
        json!({ "type": "grant_xp", "xp": 1 }),
        json!({ "type": "remember", "memory": "bribed.memory.json" }),
        json!({ "type": "forget", "memories": ["bribed.memory.json"] }),
        json!({ "type": "offer_quest", "quest": "x_marks.quest.json" }),
        json!({ "type": "accept_quest", "quest": "x_marks.quest.json" }),
        json!({ "type": "turn_in", "quest": "x_marks.quest.json" }),
        json!({ "type": "fail_quest", "quest": "x_marks.quest.json" }),
        json!({ "type": "complete_task", "quest": "x_marks.quest.json", "task": "find_stone" }),
        json!({ "type": "decide", "quest": "plea.quest.json", "path": "Keep them" }),
        json!({ "type": "open_shop", "shop": "box.shop.json" }),
        json!({ "type": "notify", "notification": "gulls.notification.json" }),
        json!({ "type": "say", "text": ["Hm."] }),
        json!({ "type": "wander", "priority": 1 }),
        json!({ "type": "walk_to", "to": { "type": "subject" }, "within": 1, "priority": 3 }),
        json!({ "type": "attack", "target": { "type": "subject" }, "within": 10.0, "priority": 5 }),
        json!({ "type": "stop", "priority": 9 }),
        json!({ "type": "face", "toward": { "type": "subject" } }),
        json!({ "type": "animate", "action": "attack", "wait": "apex" }),
        json!({ "type": "use_skill", "skill": "strike.skill.json", "at": { "type": "subject" } }),
        json!({ "type": "ask_skill_reset" }),
        json!({ "type": "reset_skills" }),
        json!({ "type": "vfx", "vfx": "fixtures/vfx/healed.vfx.json" }),
        json!({ "type": "set_attitude", "attitude": "hostile" }),
        json!({ "type": "spawn_npcs", "npc": "fighter.npc.json", "count": 1, "spread": 1.5, "near": "subject", "shown": "everyone" }),
        json!({ "type": "despawn" }),
        json!({ "type": "leave_instance" }),
        json!({ "type": "complete_goal", "task": "open_the_gate" }),
        json!({ "type": "play_sound", "sfx": "fixtures/interface/ui_pick.sfx", "for": "subject" }),
    ]
}

pub fn scripts() -> Vec<(&'static str, Value)> {
    vec![
        (
            "compile_may_do",
            json!({
                "runs_on": "npc",
                "nodes": {
                    "on": entry(NPC_RUNNER, "hello"),
                    "hello": {
                        "type": "dialogue",
                        "lines": [{ "by": { "type": "narrator" }, "text": ["Pay or go."] }],
                        "choices": [
                            { "label": ["Pay."], "to": "pay" },
                            { "label": ["Go."], "to": "go" }
                        ]
                    },
                    "pay": {
                        "type": "items",
                        "take": [{ "item": "gold.item.json", "count": 5 }],
                        "give": [{ "item": "pass.item.json" }],
                        "done": "warp"
                    },
                    "warp": { "type": "warp", "to": { "area": "forest.area", "x": 3.0, "y": 18.0 } },
                    "go": { "type": "wait", "seconds": 1, "at_most": 5.0, "next": "mark" },
                    "mark": { "type": "remember", "memory": "bribed.memory.json", "next": "shop" },
                    "shop": { "type": "open_shop", "shop": "box.shop.json" },
                },
            }),
        ),
        (
            "compile_loop",
            json!({
                "runs_on": "npc",
                "nodes": {
                    "on": entry(NPC_RUNNER, "a"),
                    "a": { "type": "if", "test": true, "yes": "b" },
                    "b": { "type": "if", "test": true, "yes": "a" },
                },
            }),
        ),
        (
            "compile_too_many",
            json!({
                "runs_on": "npc",
                "nodes": {
                    "on": entry(NPC_RUNNER, "outer"),
                    "outer": { "type": "repeat", "times": 1000, "at_most": 1000, "each": "inner" },
                    "inner": { "type": "repeat", "times": 1000, "at_most": 1000, "each": "check" },
                    "check": { "type": "if", "test": true },
                },
            }),
        ),
        (
            "compile_decision",
            json!({
                "runs_on": "npc",
                "nodes": {
                    "on": entry(NPC_RUNNER, "decide"),
                    "decide": {
                        "type": "decide",
                        "quest": "plea.quest.json",
                        "path": "Keep them",
                    },
                },
            }),
        ),
        (
            "compile_effect",
            json!({
                "runs_on": "npc",
                "nodes": {
                    "on": entry(NPC_RUNNER, "a"),
                    "a": { "type": "complete_task", "quest": "x_marks.quest.json", "task": "no_such_task" },
                },
            }),
        ),
        (
            "compile_query",
            json!({
                "runs_on": "npc",
                "nodes": {
                    "on": entry(NPC_RUNNER, "a"),
                    "a": {
                        "type": "if",
                        "test": { "type": "task_done", "quest": "x_marks.quest.json", "task": "no_such_task" },
                    },
                },
            }),
        ),
        (
            "compile_if_taken",
            json!({
                "runs_on": "area",
                "nodes": {
                    "on": entry(AREA_RUNNER, "check"),
                    "check": { "type": "if", "test": { "type": "not", "of": true }, "yes": "yes", "no": "no" },
                    "yes": { "type": "notify", "notification": "gulls.notification.json" },
                    "no": { "type": "notify", "notification": "intro.notification.json" },
                },
            }),
        ),
        (
            "compile_trade_field",
            json!({
                "runs_on": "shop",
                "locals": { "price": "integer" },
                "nodes": {
                    "on": { "type": "on", "event": "bought", "next": "read" },
                    "read": { "type": "set", "values": [{ "local": "price", "to": { "type": "event", "event": "count" } }], "next": "check" },
                    "check": { "type": "if", "test": { "type": "more", "a": { "type": "local", "local": "price" }, "b": 0 } },
                },
            }),
        ),
        (
            "compile_event_field",
            json!({
                "runs_on": "object",
                "locals": { "price": "integer" },
                "nodes": {
                    "on": { "type": "on", "event": "started", "next": "read" },
                    "read": { "type": "set", "values": [{ "local": "price", "to": { "type": "event", "event": "count" } }], "next": "check" },
                    "check": { "type": "if", "test": { "type": "more", "a": { "type": "local", "local": "price" }, "b": 0 } },
                },
            }),
        ),
        (
            "helper",
            json!({
                "runs_on": "any",
                "nodes": {
                    "run": { "type": "on", "event": "run", "next": "done" },
                    "done": { "type": "return" }
                }
            }),
        ),
        (
            "loops",
            json!({
                "runs_on": "any",
                "nodes": {
                    "run": { "type": "on", "event": "run", "next": "again" },
                    "again": { "type": "run", "script": "loops.script.json" }
                }
            }),
        ),
        ("calls_helper", calling("helper")),
        ("calls_loops", calling("loops")),
    ]
}

fn calling(script: &str) -> Value {
    json!({
        "runs_on": "npc",
        "nodes": {
            "on": { "type": "on", "event": "started", "next": "call" },
            "call": { "type": "run", "script": path("script", script) }
        }
    })
}

fn reaches<R: ReachDef + PartialEq>(may_do: &engine::core::script::MayDo, reach: R) -> bool {
    reaches_in(&may_do.reaches, reach)
}

fn reaches_in<R: ReachDef + PartialEq>(held: &[engine::core::script::Reach], reach: R) -> bool {
    held.iter()
        .filter_map(engine::core::script::Reach::downcast_ref::<R>)
        .any(|held| *held == reach)
}
