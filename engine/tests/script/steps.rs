use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use engine::core::content::{ContentScope, with_content};
use engine::core::script::{
    Behaviour, Expr, Facts, FallsOn, Node, RunnerKind, ScriptEffect, StepFault, Steps, Vocabulary,
    compile_lowered,
};
use engine::systems::item::steps::UsedUp;
use engine::systems::skill::steps::{PreferredSkill, PreferredSkills};
use engine::systems::spawner::{RoundSteps, SpawnerAt};
use serde_json::{Value, json};
use testkit::path;

use crate::behaving::{content, each, flow_order, lower, lower_read, owner, refused};
use crate::game::{gulls, parse_in};
use crate::nodes::read_nodes;

/// A step under a heading, and the nodes of a script that does the same.
struct Case {
    kind: &'static str,
    heading: &'static str,
    more: Value,
    steps: Value,
    means: Value,
}

impl Case {
    fn check(&self) {
        let what = format!("{} on a {}", self.steps, self.kind);
        let mut trigger = self.more.clone();
        trigger["do"] = self.steps.clone();
        let behaviour = json!({
            "does": [{ self.heading: trigger }],
            "topics": { "rest": [{ "wait": { "seconds": 3 } }] },
        });
        let lowered = lower(content(), self.kind, behaviour, facts(), BTreeMap::new())
            .unwrap_or_else(|faults| panic!("{what}: {faults:#?}"));
        let mut nodes = lowered[0].nodes.clone();
        // Which event a heading answers is told apart from what its steps are.
        for node in nodes.values_mut() {
            if let Node::On { event, .. } = node {
                *event = parse_in(content(), json!({ "event": "used" }));
            }
        }
        let mut means = self.means.clone();
        means["on"] = json!({ "type": "on", "event": "used", "next": "a" });
        let means: BTreeMap<String, Node> = read_nodes(content(), means);
        assert_eq!(
            flow_order(content(), &nodes),
            flow_order(content(), &means),
            "{what}"
        );
        if let Err(refused) = compile_lowered(
            content(),
            owner(content(), self.kind),
            "test",
            &lowered[0],
            &BTreeMap::new(),
        ) {
            panic!("{what} doesn't compile: {refused}");
        }
    }
}

fn facts() -> Facts {
    let skill = |name: &str, when: Value| PreferredSkill {
        skill: parse_in(content(), json!(path("skill", name))),
        when: parse_in(content(), when),
    };
    let near =
        json!({ "type": "<", "a": { "type": "distance", "to": { "type": "them" } }, "b": 3 });
    Facts::default().with(PreferredSkills(vec![
        skill("strike", near),
        skill("tough", Value::Null),
        skill("mend", Value::Null),
    ]))
}

/// The steps `steps` on a creature that is talked to, which do as the nodes `means`, from `a`.
fn case(steps: Value, means: Value) -> Case {
    Case {
        kind: "npc",
        heading: "when_talked_to",
        more: json!({ "reach": 2.0 }),
        steps,
        means,
    }
}

fn on(kind: &'static str, heading: &'static str, case: Case) -> Case {
    Case {
        kind,
        heading,
        more: json!({}),
        ..case
    }
}

/// A step that does the effect `means` and goes on, in the middle of a list.
fn does(step: Value, means: Value) -> Case {
    goes_on_by(step, "next", means)
}

fn goes_on_by(step: Value, output: &str, mut means: Value) -> Case {
    means[output] = json!("b");
    case(
        json!([step, { "wait": { "seconds": 1 } }]),
        json!({ "a": means, "b": wait(1) }),
    )
}

fn wait(seconds: u32) -> Value {
    json!({ "type": "wait", "seconds": seconds, "at_most": seconds as f32 })
}

fn cases() -> Vec<Case> {
    let owner = json!({ "type": "owner" });
    let me = json!({ "type": "me" });
    let gold = path("item", "gold");
    let pass = path("item", "pass");
    let guarded = path("status_effect", "guarded");
    let bribed = path("memories", "bribed");
    let x_marks = path("quest", "x_marks");
    let plea = path("quest", "plea");
    let strike = path("skill", "strike");
    let fire = path("damage_types", "fire");
    let healed = path("effect", "healed");
    let waves = path("sound", "waves");
    let smithing = path("recipe_book", "smithing");
    let spot = json!({ "area": path("area", "field"), "x": 3.0, "y": 4.0 });
    let vault = json!({ "area": path("area", "vault"), "x": 3.0, "y": 4.0 });
    let look = json!({ "body": path("body", "hero") });
    vec![
        // Talk.
        does(
            json!({ "call_out": { "text": "Halt!", "within": 8 } }),
            json!({ "type": "say", "text": "Halt!", "within": 8 }),
        ),
        does(
            json!({ "notify": { "notice": gulls() } }),
            json!({ "type": "notify", "notice": gulls() }),
        ),
        does(
            json!({ "show_item": { "item": gold } }),
            json!({ "type": "show_item", "item": gold }),
        ),
        // Body.
        does(
            json!({ "animate": { "move": "attack" } }),
            json!({ "type": "animate", "who": owner, "action": "attack", "wait": "apex" }),
        ),
        does(
            json!({ "pose": { "pose": "sit", "wait": true } }),
            json!({ "type": "set_pose", "pose": "sit", "wait": true }),
        ),
        does(
            json!({ "pose": { "pose": "sit", "ends": true } }),
            json!({ "type": "animate", "who": owner, "end": "sit" }),
        ),
        on(
            "status_effect",
            "when_started",
            does(
                json!({ "pose": { "pose": "sleep" } }),
                json!({ "type": "animate", "begin": "sleep" }),
            ),
        ),
        does(
            json!({ "move": {
                "to": { "type": "offset", "from": me, "toward": { "type": "each" }, "by": 1 },
                "by": { "ground": { "speed": 8.0 } },
                "face": { "type": "them" },
                "wait": false,
            } }),
            json!({
                "type": "displace", "who": owner,
                "to": { "type": "offset", "from": owner, "toward": { "type": "event", "event": "moved" }, "by": 1 },
                "by": { "travel": { "type": "ground", "speed": 8.0 } },
                "face": { "type": "subject" }, "wait": false,
            }),
        ),
        does(
            json!({ "hold_prop": { "prop": path("prop", "logs") } }),
            json!({ "type": "wield", "who": owner, "prop": path("prop", "logs") }),
        ),
        on(
            "item",
            "when_used",
            does(
                json!({ "mount": { "mount": path("body", "mare") } }),
                json!({ "type": "mount", "mount": path("body", "mare") }),
            ),
        ),
        does(
            json!({ "dismount": { "who": { "type": "them" } } }),
            json!({ "type": "dismount" }),
        ),
        does(
            json!({ "stance": { "stance": "shield" } }),
            json!({ "type": "set_stance", "who": owner, "stance": "shield" }),
        ),
        does(
            json!({ "face": { "toward": { "type": "them" } } }),
            json!({ "type": "face", "toward": { "type": "subject" } }),
        ),
        case(
            json!([{ "change_look": { "look": look, "holds": [pass] } }]),
            json!({
                "a": { "type": "set_appearance", "look": look, "next": "b" },
                "b": { "type": "set_held", "items": [pass] },
            }),
        ),
        // Fight.
        does(
            json!({ "damage": { "type": fire, "amount": 3, "penetration": 2 } }),
            json!({ "type": "damage", "of": fire, "by": 3, "penetration": 2 }),
        ),
        does(
            json!({ "damage": { "type": "none", "by_weapon": true, "amount": 3 } }),
            json!({ "type": "damage", "of": { "type": "held_weapon" }, "by": 3 }),
        ),
        does(
            json!({ "damage": { "takes": "mana", "amount": 3 } }),
            json!({ "type": "damage", "takes": "mana", "by": 3 }),
        ),
        does(
            json!({ "heal": { "amount": "full" } }),
            json!({ "type": "heal", "by": "full" }),
        ),
        does(
            json!({ "apply": { "status": guarded, "for": "until_removed", "power": 2, "who": me } }),
            json!({ "type": "apply_status", "who": owner, "effect": guarded, "power": 2 }),
        ),
        does(
            json!({ "remove": { "statuses": { "kinds": [path("status_types", "venom")] }, "count": 1 } }),
            json!({ "type": "remove_status", "types": [path("status_types", "venom")], "count": 1 }),
        ),
        does(
            json!({ "strip_shield": { "share": 0.5 } }),
            json!({ "type": "strip_shield", "by": 0.5, "share": true }),
        ),
        does(
            json!({ "strip_shield": { "points": 5 } }),
            json!({ "type": "strip_shield", "by": 5, "share": false }),
        ),
        does(
            json!({ "use_skill": { "skill": strike } }),
            json!({ "type": "use_skill", "who": owner, "skill": strike, "at": { "type": "subject" } }),
        ),
        does(
            json!({ "use_skill": { "skill": path("skill", "mend"), "lent": true } }),
            json!({ "type": "use_skill", "who": owner, "skill": path("skill", "mend"), "lent": true }),
        ),
        case(
            json!([{ "use_skills": {} }, { "wait": { "seconds": 1 } }]),
            json!({
                "a": {
                    "type": "if",
                    "test": { "type": "less", "a": { "type": "distance", "actor": { "type": "subject" } }, "b": 3 },
                    "yes": "strike", "no": "mend",
                },
                "strike": {
                    "type": "use_skill", "who": owner, "skill": strike, "at": { "type": "subject" },
                    "next": "z", "refused": "mend",
                },
                "mend": {
                    "type": "use_skill", "who": owner, "skill": path("skill", "mend"),
                    "next": "z", "refused": "z",
                },
                "z": wait(1),
            }),
        ),
        case(
            json!([
                { "attack": {
                    "target": { "type": "them" }, "within": 9, "priority": 5,
                    "then": [{ "wait": { "seconds": 1 } }],
                    "else": [{ "if": {
                        "holds": { "type": "why", "is": "lost" },
                        "then": [{ "wait": { "seconds": 2 } }],
                    } }],
                } },
                { "wait": { "seconds": 5 } },
            ]),
            json!({
                "a": {
                    "type": "attack", "target": { "type": "subject" }, "within": 9, "priority": 5,
                    "defeated": "fell", "lost": "lost", "interrupted": "z",
                },
                "fell": { "type": "wait", "seconds": 1, "at_most": 1.0, "next": "z" },
                "lost": { "type": "wait", "seconds": 2, "at_most": 2.0, "next": "z" },
                "z": wait(5),
            }),
        ),
        does(
            json!({ "set_attitude": { "attitude": "hostile" } }),
            json!({ "type": "set_attitude", "attitude": "hostile" }),
        ),
        // Show.
        does(
            json!({ "show": { "play": { "effect": healed }, "from": me, "wait": true } }),
            json!({ "type": "vfx", "effect": healed, "site": { "type": "path", "from": owner }, "wait": true }),
        ),
        does(
            json!({ "show": { "play": { "effect": healed, "params": {
                "core": [231, 255, 243], "body": [124, 231, 188, 90], "size": 2,
            } } } }),
            json!({ "type": "vfx", "effect": healed, "params": {
                "core": [231, 255, 243], "body": [124, 231, 188, 90], "size": 2,
            } }),
        ),
        does(
            json!({ "sound": { "sound": waves, "heard_by": "them" } }),
            json!({ "type": "play_sound", "sfx": waves, "for": "subject" }),
        ),
        // Goods.
        goes_on_by(
            json!({ "take": { "items": [{ "item": gold, "count": 5 }, { "item": pass }] } }),
            "done",
            json!({ "type": "items", "take": [{ "item": gold, "count": 5 }, { "item": pass }] }),
        ),
        on(
            "item",
            "when_used",
            goes_on_by(
                json!({ "take": { "items": [{ "item": "this" }] } }),
                "done",
                json!({ "type": "items", "take": [{ "item": path("item", "map") }] }),
            ),
        ),
        goes_on_by(
            json!({ "give": { "item": gold, "count": 5 } }),
            "done",
            json!({ "type": "items", "give": [{ "item": gold, "count": 5 }] }),
        ),
        goes_on_by(
            json!({ "give": { "item": gold, "count": { "type": "+", "a": 2, "b": 3 } } }),
            "done",
            json!({ "type": "items", "give": [
                { "item": gold, "count": { "type": "add", "a": 2, "b": 3 } },
            ] }),
        ),
        goes_on_by(
            json!({ "put_on": { "item": pass } }),
            "done",
            json!({ "type": "equip", "item": pass }),
        ),
        goes_on_by(
            json!({ "take_off": { "item": pass } }),
            "done",
            json!({ "type": "unequip", "item": pass }),
        ),
        does(
            json!({ "drop_loot": { "items": [{ "item": gold, "count": 2 }], "seen_by": "them", "lasts": 30 } }),
            json!({
                "type": "spawn_ground_items", "items": [{ "item": gold, "count": 2 }],
                "at": owner, "for": "subject", "seconds": 30,
            }),
        ),
        does(
            json!({ "drop_loot": { "items": [{ "item": gold, "count": 2 }], "at": { "place": "yard" } } }),
            json!({
                "type": "spawn_ground_items", "items": [{ "item": gold, "count": 2 }],
                "at": { "place": "yard" }, "for": "anyone",
            }),
        ),
        case(
            json!([
                { "drop_loot": {
                    "items": [{ "item": gold, "count": 2 }, { "item": pass }],
                    "from_bag": true, "else": "go_on",
                } },
                { "wait": { "seconds": 1 } },
            ]),
            json!({
                "a": { "type": "drop_items", "item": gold, "count": 2, "done": "b", "refused": "z" },
                "b": { "type": "drop_items", "item": pass, "count": 1, "done": "z", "refused": "z" },
                "z": wait(1),
            }),
        ),
        does(
            json!({ "clear_loot": { "within": 4, "at": spot } }),
            json!({ "type": "clear_ground_items", "at": spot, "within": 4 }),
        ),
        does(
            json!({ "give_experience": { "amount": 40 } }),
            json!({ "type": "grant_xp", "xp": 40 }),
        ),
        goes_on_by(
            json!({ "ask_for_items": { "title": "Alms", "slots": 2 } }),
            "submitted",
            json!({ "type": "item_prompt", "title": "Alms", "slots": 2 }),
        ),
        case(
            json!([{ "ask_for_items": { "title": "Alms", "slots": 2 } }, { "take_offered": {} }]),
            json!({
                "a": { "type": "item_prompt", "title": "Alms", "slots": 2, "submitted": "b" },
                "b": { "type": "take_offer" },
            }),
        ),
        does(
            json!({ "teach_recipe": { "book": smithing, "recipe": "pass" } }),
            json!({ "type": "master_recipe", "recipe": { "book": smithing, "recipe": "pass" } }),
        ),
        // Quests and memory.
        goes_on_by(
            json!({ "offer_quest": { "quest": x_marks } }),
            "accepted",
            json!({ "type": "offer_quest", "quest": x_marks }),
        ),
        goes_on_by(
            json!({ "offer_quest": { "quest": x_marks, "asks": false } }),
            "done",
            json!({ "type": "accept_quest", "quest": x_marks }),
        ),
        case(
            json!([
                { "hand_in": { "quest": x_marks, "else": [
                    { "if": {
                        "holds": { "type": "why", "is": "refused" },
                        "then": [{ "wait": { "seconds": 1 } }],
                    } },
                ] } },
                { "wait": { "seconds": 5 } },
            ]),
            json!({
                "a": { "type": "turn_in", "quest": x_marks, "done": "z", "refused": "short" },
                "short": wait(1),
                "z": wait(5),
            }),
        ),
        does(
            json!({ "finish_task": { "quest": x_marks, "task": "find_stone" } }),
            json!({ "type": "complete_task", "quest": x_marks, "task": "find_stone" }),
        ),
        does(
            json!({ "decide": { "quest": plea, "path": "Keep them" } }),
            json!({ "type": "decide", "quest": plea, "path": "Keep them" }),
        ),
        does(
            json!({ "fail_quest": { "quest": plea } }),
            json!({ "type": "fail_quest", "quest": plea }),
        ),
        does(
            json!({ "remember": { "memory": bribed } }),
            json!({ "type": "remember", "memory": bribed }),
        ),
        does(
            json!({ "remember": { "memory": bribed, "value": false } }),
            json!({ "type": "forget", "memories": [bribed] }),
        ),
        // Open.
        goes_on_by(
            json!({ "open_shop": { "shop": path("shop", "box") } }),
            "closed",
            json!({ "type": "open_shop", "shop": path("shop", "box") }),
        ),
        goes_on_by(
            json!({ "open_crafting": { "title": "Forge", "books": [
                { "book": smithing },
                { "book": smithing, "items": [pass] },
            ] } }),
            "closed",
            json!({ "type": "open_crafting", "title": "Forge", "from": [
                { "type": "book", "book": smithing },
                { "type": "subset", "book": smithing, "items": [pass] },
            ] }),
        ),
        does(
            json!({ "open_market": {} }),
            json!({ "type": "open_market" }),
        ),
        goes_on_by(
            json!({ "open_look_change": {} }),
            "changed",
            json!({ "type": "open_look_change" }),
        ),
        goes_on_by(
            json!({ "ask_skill_reset": {} }),
            "accepted",
            json!({ "type": "ask_skill_reset" }),
        ),
        goes_on_by(
            json!({ "reset_skills": {} }),
            "done",
            json!({ "type": "reset_skills" }),
        ),
        does(
            json!({ "list_commands": {} }),
            json!({ "type": "list_commands" }),
        ),
        // World.
        does(
            json!({ "send_to": { "to": spot } }),
            json!({ "type": "warp", "to": spot }),
        ),
        does(
            json!({ "send_to": { "to": me } }),
            json!({ "type": "warp_to_actor", "to": owner }),
        ),
        does(
            json!({ "send_to": { "to": "arrival" } }),
            json!({ "type": "return_to_spawn" }),
        ),
        does(
            json!({ "send_to": { "to": "way_out" } }),
            json!({ "type": "leave_instance" }),
        ),
        does(
            json!({ "enter_instance": { "to": vault, "return_to": spot, "reward": { "xp": 5 } } }),
            json!({ "type": "enter_instance", "to": vault, "return_to": spot, "rewards": { "xp": 5 } }),
        ),
        does(
            json!({ "spawn": { "npc": path("npc", "bat"), "count": 2, "spread": 1.5, "at": { "type": "them" } } }),
            json!({
                "type": "spawn_npcs", "npc": path("npc", "bat"), "count": 2, "spread": 1.5,
                "near": "subject", "shown": "everyone",
            }),
        ),
        does(
            json!({ "spawn": {
                "npc": path("npc", "bat"),
                "count": { "type": "+", "a": 1, "b": 1 },
                "spread": 1.5,
                "at": { "place": "yard" },
            } }),
            json!({
                "type": "spawn_npcs", "npc": path("npc", "bat"),
                "count": { "type": "add", "a": 1, "b": 1 }, "spread": 1.5,
                "near": { "named": "yard" }, "shown": "everyone",
            }),
        ),
        does(
            json!({ "place": { "prop": path("prop", "fire"), "at": me } }),
            json!({ "type": "spawn_object", "prop": path("prop", "fire"), "at": owner }),
        ),
        goes_on_by(
            json!({ "despawn": { "who": me } }),
            "done",
            json!({ "type": "despawn", "who": owner }),
        ),
        does(
            json!({ "set_left": { "left": 0, "who": { "type": "resources", "within": 3 } } }),
            json!({ "type": "set_left", "who": { "type": "resources", "within": 3 }, "left": 0 }),
        ),
        goes_on_by(
            json!({ "walk_to": { "to": spot, "within": 1, "priority": 3 } }),
            "arrived",
            json!({ "type": "walk_to", "to": spot, "within": 1, "priority": 3 }),
        ),
        does(
            json!({ "wander": { "priority": 1 } }),
            json!({ "type": "wander", "priority": 1 }),
        ),
        // Order.
        case(
            json!([
                { "if": { "holds": true, "then": [{ "wait": { "seconds": 1 } }], "else": [{ "wait": { "seconds": 2 } }] } },
                { "wait": { "seconds": 5 } },
            ]),
            json!({
                "a": { "type": "if", "test": true, "yes": "b", "no": "c" },
                "b": { "type": "wait", "seconds": 1, "at_most": 1.0, "next": "z" },
                "c": { "type": "wait", "seconds": 2, "at_most": 2.0, "next": "z" },
                "z": wait(5),
            }),
        ),
        case(
            json!([
                { "random": [{ "share": 1, "do": [{ "wait": { "seconds": 1 } }] }, { "share": 3 }] },
                { "wait": { "seconds": 5 } },
            ]),
            json!({
                "a": { "type": "random", "weights": [1, 3], "outputs": ["b", "z"] },
                "b": { "type": "wait", "seconds": 1, "at_most": 1.0, "next": "z" },
                "z": wait(5),
            }),
        ),
        case(
            json!([
                { "repeat": { "times": 3, "do": [{ "wait": { "seconds": 0 } }] } },
                { "wait": { "seconds": 5 } },
            ]),
            json!({
                "a": { "type": "repeat", "times": 3, "at_most": 3, "each": "b", "then": "z" },
                "b": { "type": "wait", "seconds": 0, "at_most": 1.0 },
                "z": wait(5),
            }),
        ),
        case(
            json!([
                { "repeat": { "do": [{ "wait": { "seconds": 1 } }], "while": { "type": "in_combat" } } },
                { "wait": { "seconds": 5 } },
            ]),
            json!({
                "a": { "type": "wait", "seconds": 1, "at_most": 1.0, "next": "b" },
                "b": { "type": "if", "test": { "type": "in_combat", "of": owner }, "yes": "a", "no": "z" },
                "z": wait(5),
            }),
        ),
        case(
            json!([{ "repeat": { "do": [{ "wait": { "seconds": 1 } }, { "wait": { "seconds": 2 } }] } }]),
            json!({
                "a": { "type": "wait", "seconds": 1, "at_most": 1.0, "next": "b" },
                "b": { "type": "wait", "seconds": 2, "at_most": 2.0, "next": "a" },
            }),
        ),
        case(
            json!([
                { "keep": { "name": "wait", "value": 2 } },
                { "keep": { "name": "visits", "value": { "type": "+", "a": { "type": "kept", "kept": "visits" }, "b": 1 }, "for_good": true } },
                { "wait": { "seconds": { "type": "kept", "kept": "wait" } } },
            ]),
            json!({
                "a": {
                    "type": "set",
                    "values": [
                        { "local": "wait", "to": 2 },
                        { "state": "visits", "to": { "type": "add", "a": { "type": "state", "state": "visits" }, "b": 1 } },
                    ],
                    "next": "b",
                },
                "b": { "type": "wait", "seconds": { "type": "local", "local": "wait" }, "at_most": 3600.0 },
            }),
        ),
        case(
            json!([
                { "if": { "holds": true, "then": [{ "go_to": { "topic": "rest" } }] } },
                { "wait": { "seconds": 5 } },
            ]),
            json!({
                "a": { "type": "if", "test": true, "yes": "b", "no": "z" },
                "b": wait(3),
                "z": wait(5),
            }),
        ),
        // A talk.
        case(
            json!([
                { "say": { "text": "Hello.", "gesture": "nod", "else": [{ "wait": { "seconds": 1 } }] } },
                { "say": { "text": "You again.", "by": "them", "camera": "participants" } },
                { "choose": [
                    { "label": "Bye.", "requires": true, "do": [{ "wait": { "seconds": 2 } }] },
                    { "label": "Well?" },
                ] },
                { "wait": { "seconds": 5 } },
            ]),
            json!({
                "a": {
                    "type": "dialogue",
                    "lines": [
                        {
                            "by": { "type": "npc", "npc": path("npc", "fighter"), "gesture": "nod" },
                            "text": "Hello.",
                        },
                        { "by": { "type": "character" }, "camera": "participants", "text": "You again." },
                    ],
                    "choices": [
                        { "label": "Bye.", "requires": true, "to": "b" },
                        { "label": "Well?", "to": "z" },
                    ],
                    "left": "c",
                },
                "b": { "type": "wait", "seconds": 2, "at_most": 2.0, "next": "z" },
                "c": wait(1),
                "z": wait(5),
            }),
        ),
        // What comes of a step.
        case(
            json!([
                { "move": {
                    "to": { "type": "them" }, "by": { "vanish": { "seconds": 0.2 } },
                    "then": [{ "wait": { "seconds": 1 } }], "else": "go_on",
                } },
                { "wait": { "seconds": 5 } },
            ]),
            json!({
                "a": {
                    "type": "displace", "who": owner, "to": { "type": "position" },
                    "by": { "travel": { "type": "vanish", "seconds": 0.2 } }, "next": "b", "blocked": "z",
                },
                "b": { "type": "wait", "seconds": 1, "at_most": 1.0, "next": "z" },
                "z": wait(5),
            }),
        ),
        case(
            json!([
                { "apply": {
                    "status": guarded, "for": 5,
                    "then": [{ "wait": { "seconds": 1 } }], "else": [{ "wait": { "seconds": 2 } }],
                } },
                { "wait": { "seconds": 5 } },
            ]),
            json!({
                "a": { "type": "apply_status", "effect": guarded, "seconds": 5, "next": "b", "warded": "c" },
                "b": { "type": "wait", "seconds": 1, "at_most": 1.0, "next": "z" },
                "c": { "type": "wait", "seconds": 2, "at_most": 2.0, "next": "z" },
                "z": wait(5),
            }),
        ),
    ]
}

/// The steps the tests of what is run, and of what an area holds, go through.
const ELSEWHERE: [&str; 2] = ["run", "wake"];

#[test]
fn every_step_does_what_the_nodes_it_stands_for_do() {
    let mut tried: BTreeSet<String> = ELSEWHERE.iter().map(|step| (*step).to_owned()).collect();
    for case in cases() {
        step_names(&case.steps, &mut tried);
    }
    let known: BTreeSet<String> = Vocabulary::get().step_names().map(str::to_owned).collect();
    assert_eq!(
        known.difference(&tried).collect::<Vec<_>>(),
        Vec::<&String>::new()
    );
    each(cases(), |case| case.check());
}

/// Every key of what is written that could name a step.
fn step_names(value: &Value, names: &mut BTreeSet<String>) {
    match value {
        Value::Array(parts) => parts.iter().for_each(|part| step_names(part, names)),
        Value::Object(fields) => {
            names.extend(fields.keys().cloned());
            fields.values().for_each(|part| step_names(part, names));
        }
        _ => {}
    }
}

/// A heading each kind of thing has, for a step to stand under.
fn a_heading_of_each_kind() -> Vec<(&'static str, Value)> {
    let gold = path("item", "gold");
    vec![
        ("npc", json!({ "when_talked_to": { "reach": 2.0 } })),
        ("item", json!({ "when_used": {} })),
        ("skill", json!({ "when_used": {} })),
        ("status_effect", json!({ "when_started": {} })),
        ("mount", json!({ "when_ended": {} })),
        ("object", json!({ "when_used": {} })),
        ("resource", json!({ "when_harvested": { "item": gold } })),
        ("area", json!({ "when_entered": {} })),
        ("shop", json!({ "when_traded": { "deal": "sells" } })),
        ("quest", json!({ "when_quest": { "turns": "accepted" } })),
        ("recipe_book", json!({ "when_crafted": { "item": gold } })),
        ("command", json!({ "when_sent": {} })),
    ]
}

/// The game refuses a step under a kind of thing it isn't for, and the vocabulary tells which
/// kinds each step is for, so whoever offers steps need not try them.
#[test]
fn a_step_is_done_only_by_the_kinds_of_thing_the_vocabulary_says_it_is_for() {
    each(cases(), |case| {
        let first = json!([case.steps[0]]);
        let read: Steps = parse_in(content(), first.clone());
        let mut words = Vec::new();
        read.visit(&mut |step| words.push(step.name()));
        for (kind, heading) in a_heading_of_each_kind() {
            let runner = RunnerKind::named(kind).expect("a kind of owner");
            let meant = words.iter().all(|word| {
                let owners = Vocabulary::get().step_owners(word);
                owners.is_empty() || owners.contains(&runner)
            });
            let mut heading = heading;
            for (_, held) in heading.as_object_mut().expect("a heading") {
                held["do"] = first.clone();
            }
            let refused = refused(content(), kind, json!({ "does": [heading] }));
            let not_for = format!("not for {kind} owners");
            assert_eq!(
                refused.iter().any(|why| why.contains(&not_for)),
                !meant,
                "{first} on a {kind}: {refused:?}"
            );
        }
    });
    let free = Vocabulary::get().step_owners("wait");
    assert!(free.is_empty(), "a step for every kind names none");
}

/// A step that names nobody falls on whom the vocabulary says, and on the one whose steps these
/// are where it says *them* and nobody else is known: naming that one changes nothing.
#[test]
fn a_step_that_names_nobody_falls_on_whom_the_vocabulary_says() {
    let named = Cell::new(0);
    each(cases(), |case| {
        let step = &case.steps[0];
        let (word, held) = (step.as_object().expect("a step").iter().next()).expect("a word");
        let Some(falls_on) = Vocabulary::get().falls_on(word) else {
            return;
        };
        let naming = |whom: &str| {
            let mut naming = step.clone();
            naming[word]["who"] = json!({ "type": whom });
            naming
        };
        let reads = |step: Value| {
            let steps = json!({ "topics": { "steps": [step] } });
            let (read, _) = with_content(ContentScope::of(content()), || {
                serde_json::from_value::<Behaviour>(steps)
            });
            read.is_ok()
        };
        // A step with no `who` falls on that one whatever is written.
        if held.get("who").is_some() || !reads(naming("me")) {
            return;
        }
        let lowered = |step: &Value| {
            let mut trigger = case.more.clone();
            trigger["do"] = json!([step]);
            let behaviour = json!({ "does": [{ case.heading: trigger }] });
            lower(content(), case.kind, behaviour, facts(), BTreeMap::new())
                .map(|lowered| whom_each_falls_on(flow_order(content(), &lowered[0].nodes)))
        };
        let nobody_else =
            |faults: &Vec<StepFault>| faults.iter().all(|fault| fault.rule == "nobody here");
        let fallen = match falls_on {
            FallsOn::Me => lowered(&naming("me")),
            FallsOn::Them => lowered(&naming("them")).or_else(|faults| {
                if nobody_else(&faults) {
                    lowered(&naming("me"))
                } else {
                    Err(faults)
                }
            }),
        };
        let fallen = fallen.unwrap_or_else(|faults| panic!("{step}: {faults:#?}"));
        let left = lowered(step).unwrap_or_else(|faults| panic!("{step}: {faults:#?}"));
        assert_eq!(left, fallen, "{step}");
        named.set(named.get() + 1);
    });
    let named = named.get();
    assert!(named > 20, "steps that name whom they fall on: {named}");
    assert_eq!(
        Vocabulary::get().falls_on("wait"),
        None,
        "a step about no one"
    );
}

/// The nodes of a flow with whom each falls on written out: one that names nobody falls on the
/// thing whose flow it is.
fn whom_each_falls_on(flow: Vec<(Value, Vec<Option<usize>>)>) -> Vec<(Value, Vec<Option<usize>>)> {
    let named = |(mut node, leads): (Value, Vec<Option<usize>>)| {
        if let Some(fields) = node.as_object_mut() {
            let me = json!({ "type": "owner" });
            fields.entry("who").or_insert(me);
        }
        (node, leads)
    };
    flow.into_iter().map(named).collect()
}

#[test]
fn every_step_is_written_back_as_it_was_read() {
    each(cases(), |case| {
        let behaviour = json!({ "topics": { "steps": case.steps } });
        let read: Behaviour = parse_in(content(), behaviour.clone());
        let (written, _) =
            with_content(ContentScope::of(content()), || serde_json::to_value(&read));
        assert_eq!(written.expect("steps are written"), behaviour);
    });
}

#[test]
fn every_heading_answers_the_event_it_stands_for() {
    let gold = path("item", "gold");
    let fire = path("damage_types", "fire");
    let spell = path("skill_types", "spell");
    let cases = [
        (
            "item",
            json!({ "when_used": {} }),
            json!({ "event": "used" }),
        ),
        (
            "skill",
            json!({ "when_used": {} }),
            json!({ "event": "used" }),
        ),
        (
            "object",
            json!({ "when_used": { "news": true } }),
            json!({ "event": "interacted", "news": true }),
        ),
        (
            "npc",
            json!({ "when_talked_to": { "verb": "read", "reach": 3.0, "marks": ["merchant"] } }),
            json!({ "event": "interacted", "verb": "read", "reach": 3.0, "marks": ["merchant"] }),
        ),
        (
            "npc",
            json!({ "when_started": {} }),
            json!({ "event": "started" }),
        ),
        (
            "status_effect",
            json!({ "when_started": {} }),
            json!({ "event": "activated" }),
        ),
        (
            "mount",
            json!({ "when_ended": {} }),
            json!({ "event": "deactivated" }),
        ),
        (
            "item",
            json!({ "every": { "seconds": 2.0 } }),
            json!({ "event": "interval", "seconds": 2.0 }),
        ),
        (
            "item",
            json!({ "when_hit": { "by": fire } }),
            json!({ "event": "struck", "damage": fire }),
        ),
        (
            "item",
            json!({ "when_hitting": {} }),
            json!({ "event": "dealt" }),
        ),
        (
            "item",
            json!({ "when_casting": { "skills": [spell] } }),
            json!({ "event": "cast", "skills": { "of": [spell] } }),
        ),
        (
            "npc",
            json!({ "when_near": { "within": 5.0, "who": "npcs", "fliers": false } }),
            json!({ "event": "came_near", "within": 5.0, "by": "npcs", "fliers": false }),
        ),
        (
            "npc",
            json!({ "when_attacked": {} }),
            json!({ "event": "attacked" }),
        ),
        (
            "npc",
            json!({ "when_defeated": {} }),
            json!({ "event": "defeated" }),
        ),
        (
            "npc",
            json!({ "when_told": { "words": ["friend"], "within": 4.0 } }),
            json!({ "event": "heard", "words": ["friend"], "within": 4.0 }),
        ),
        (
            "object",
            json!({ "when_entered": { "who": "anyone" } }),
            json!({ "event": "entered", "by": "anyone" }),
        ),
        (
            "area",
            json!({ "when_entered": { "first": true } }),
            json!({ "event": "discovered" }),
        ),
        (
            "npc",
            json!({ "when_entered": { "place": "yard" } }),
            json!({ "event": "stood_on", "by": "characters", "object": "yard" }),
        ),
        (
            "object",
            json!({ "when_left": {} }),
            json!({ "event": "left", "by": "characters" }),
        ),
        (
            "area",
            json!({ "when_entered": {} }),
            json!({ "event": "entered", "by": "characters" }),
        ),
        (
            "area",
            json!({ "when_left": { "who": "anyone" } }),
            json!({ "event": "left", "by": "anyone" }),
        ),
        (
            "npc",
            json!({ "when_left": { "place": "yard" } }),
            json!({ "event": "stepped_off", "by": "characters", "object": "yard" }),
        ),
        (
            "area",
            json!({ "when_time": { "time": "Night" } }),
            json!({ "event": "time_began", "time": "Night" }),
        ),
        (
            "shop",
            json!({ "when_traded": { "item": gold } }),
            json!({ "event": "bought", "item": gold }),
        ),
        (
            "shop",
            json!({ "when_traded": { "deal": "sells" } }),
            json!({ "event": "sold" }),
        ),
        (
            "command",
            json!({ "when_sent": {} }),
            json!({ "event": "invoked" }),
        ),
        (
            "quest",
            json!({ "when_quest": { "turns": "accepted" } }),
            json!({ "event": "accepted" }),
        ),
        (
            "quest",
            json!({ "when_quest": { "turns": "completed" } }),
            json!({ "event": "completed" }),
        ),
        (
            "quest",
            json!({ "when_quest": { "turns": "failed" } }),
            json!({ "event": "failed" }),
        ),
        (
            "area",
            json!({ "when_levelled": {} }),
            json!({ "event": "leveled_up" }),
        ),
        (
            "area",
            json!({ "when_died": { "who": "npcs" } }),
            json!({ "event": "died", "by": "npcs" }),
        ),
        (
            "recipe_book",
            json!({ "when_crafted": { "item": gold } }),
            json!({ "event": "crafted", "item": gold }),
        ),
        (
            "resource",
            json!({ "when_harvested": { "item": gold } }),
            json!({ "event": "extracted", "item": gold }),
        ),
        (
            "resource",
            json!({ "when_harvested": { "emptied": true } }),
            json!({ "event": "ran_out" }),
        ),
        (
            "item",
            json!({ "when_picked_up": {} }),
            json!({ "event": "picked_up" }),
        ),
    ];
    let tried: BTreeSet<String> = cases
        .iter()
        .flat_map(|(_, trigger, _)| trigger.as_object().expect("a heading").keys().cloned())
        .collect();
    let known: BTreeSet<String> = Vocabulary::get()
        .trigger_names()
        .map(str::to_owned)
        .collect();
    assert_eq!(tried, known);
    each(cases, |(kind, mut trigger, event)| {
        let what = format!("{trigger} on a {kind}");
        for (_, held) in trigger.as_object_mut().expect("a heading") {
            held["do"] = json!([{ "wait": { "seconds": 1 } }]);
        }
        let lowered = lower(
            content(),
            kind,
            json!({ "does": [trigger] }),
            facts(),
            BTreeMap::new(),
        )
        .unwrap_or_else(|faults| panic!("{what}: {faults:#?}"));
        let mut means = event;
        means["type"] = json!("on");
        means["next"] = json!("a");
        let means: BTreeMap<String, Node> =
            read_nodes(content(), json!({ "on": means, "a": wait(1) }));
        assert_eq!(
            flow_order(content(), &lowered[0].nodes),
            flow_order(content(), &means),
            "{what}"
        );
        if let Err(refused) = compile_lowered(
            content(),
            owner(content(), kind),
            "test",
            &lowered[0],
            &BTreeMap::new(),
        ) {
            panic!("{what} doesn't compile: {refused}");
        }
    });
}

#[test]
fn every_row_holds_what_it_stands_for() {
    let fire = path("damage_types", "fire");
    let attacker = json!({ "type": "event", "event": "attacker" });
    let guarded = path("status_effect", "guarded");
    let cases = [
        (
            json!({ "boost": { "stat": "armor", "by": { "type": "own", "own": "power" } } }),
            json!({ "type": "boost", "stat": "armor", "by": { "type": "status_power" } }),
        ),
        (
            json!({ "boost": { "stat": "damage", "by": 0.5, "share": true, "when": { "type": "in_combat" } } }),
            json!({ "type": "boost", "stat": "damage", "by": 0.5, "share": true, "when": { "type": "in_combat" } }),
        ),
        (
            json!({ "boost": { "stat": "shields_gained", "by": -0.5 } }),
            json!({ "type": "shield_gain", "by": -0.5 }),
        ),
        (
            json!({ "resist": { "by": "immune" } }),
            json!({ "type": "resist", "by": "immune" }),
        ),
        (
            json!({ "resist": {
                "damage": fire, "by": 0.5,
                "when": { "type": "==", "a": { "type": "them" }, "b": { "type": "giver" } },
                "id": "old.script.json#hold",
            } }),
            json!({
                "type": "resist", "damage": fire, "by": 0.5,
                "when": { "type": "equal", "a": attacker, "b": { "type": "status_source" } },
            }),
        ),
        (
            json!({ "empower": { "by": 0.5, "against": "shields", "skills": path("skill_types", "spell") } }),
            json!({ "type": "empower", "by": 0.5, "to": "shields", "skill_type": path("skill_types", "spell") }),
        ),
        (
            json!({ "ward": { "statuses": { "harmful": true } } }),
            json!({ "type": "ward", "category": "debuff" }),
        ),
        (
            json!({ "ward": { "statuses": { "status": guarded }, "when": { "type": "riding" } } }),
            json!({ "type": "ward", "effect": guarded, "when": { "type": "riding" } }),
        ),
        (
            json!({ "ban": { "acts": ["move", { "skills": { "but": [path("skill_types", "spell")] } }] } }),
            json!({ "type": "ban", "acts": ["move", { "skills": { "but": [path("skill_types", "spell")] } }] }),
        ),
        (
            json!({ "exempt": { "from": ["targeting"] } }),
            json!({ "type": "exempt", "from": ["targeting"] }),
        ),
        (
            json!({ "perceive": { "within": 6.0 } }),
            json!({ "type": "perceive", "within": 6.0 }),
        ),
        (json!({ "conceal": {} }), json!({ "type": "conceal" })),
        (
            json!({ "shield": { "points": 30, "stays": true } }),
            json!({ "type": "shield", "by": 30, "stays": true }),
        ),
    ];
    let rows: Vec<Value> = cases.iter().map(|(row, _)| row.clone()).collect();
    let tried: BTreeSet<&str> = rows
        .iter()
        .flat_map(|row| row.as_object().expect("a row").keys().map(String::as_str))
        .collect();
    assert_eq!(tried, Vocabulary::get().row_names().collect());

    let lowered = lower(
        content(),
        "status_effect",
        json!({ "while_active": rows }),
        facts(),
        BTreeMap::new(),
    )
    .unwrap_or_else(|faults| panic!("{faults:#?}"));
    let written = |effect: &dyn erased_serde::Serialize| {
        with_content(ContentScope::of(content()), || serde_json::to_value(effect))
            .0
            .expect("written")
    };
    each(
        cases.iter().zip(&lowered[0].rows),
        |((row, means), held)| {
            // Files can't put a boost or a ward under a test, so what the row holds is read without
            // its test, which is compared as it is written.
            let mut means = means.clone();
            let when = means.as_object_mut().and_then(|means| means.remove("when"));
            let effect: ScriptEffect = parse_in(content(), means);
            let mut means = written(&effect);
            if let Some(when) = when {
                let when: Expr = parse_in(content(), when);
                means["when"] = written(&when);
            }
            assert_eq!(written(&held.effect), means, "{row}");
        },
    );
    let judged = &lowered[0].rows[4];
    assert_eq!(
        (judged.identity.as_str(), judged.name.as_str()),
        ("old.script.json", "hold")
    );
    if let Err(refused) = compile_lowered(
        content(),
        owner(content(), "status_effect"),
        "test",
        &lowered[0],
        &BTreeMap::new(),
    ) {
        panic!("the rows don't compile: {refused}");
    }
}

#[test]
fn an_item_that_is_used_up_goes_before_anything_it_does() {
    let does = json!({ "does": [{ "when_used": { "do": [{ "heal": { "amount": 5 } }] } }] });
    let lowered = lower(
        content(),
        "item",
        does,
        Facts::default().with(UsedUp),
        BTreeMap::new(),
    )
    .unwrap_or_else(|faults| panic!("{faults:#?}"));
    let means: BTreeMap<String, Node> = read_nodes(
        content(),
        json!({
            "on": { "type": "on", "event": "used", "next": "a" },
            "a": { "type": "items", "take": [{ "item": path("item", "map") }], "done": "b" },
            "b": { "type": "heal", "by": 5 },
        }),
    );
    assert_eq!(
        flow_order(content(), &lowered[0].nodes),
        flow_order(content(), &means)
    );
}

#[test]
fn the_rounds_of_a_life_are_headings_of_its_area_that_each_answer_their_own() {
    let there = json!({ "type": "there" });
    let round: RoundSteps = parse_in(
        content(),
        json!({
            "when_started": [{ "wake": { "life": "raid" } }],
            "when_cleared": [{ "place": { "prop": path("prop", "fire"), "at": there } }],
        }),
    );
    let mut behaviour = Behaviour::default();
    for number in [1, 2] {
        behaviour.does.extend(round.headings(SpawnerAt(0), number));
    }
    let lowered = lower_read(
        content(),
        "area",
        &behaviour,
        Facts::default(),
        BTreeMap::new(),
    )
    .unwrap_or_else(|faults| panic!("{faults:#?}"));
    let means = |event: &str, number: u32, does: &Value| -> BTreeMap<String, Node> {
        let this =
            json!({ "type": "equal", "a": { "type": "event", "event": "round" }, "b": number });
        read_nodes(
            content(),
            json!({
                "on": { "type": "on", "event": event, "life": 0, "next": "round" },
                "round": { "type": "if", "test": this, "yes": "a" },
                "a": does,
            }),
        )
    };
    let wakes = json!({ "type": "wake_life", "life": "raid" });
    let places = json!({
        "type": "spawn_object", "prop": path("prop", "fire"),
        "at": { "type": "event", "event": "at" },
    });
    let expected = [
        means("round_started", 1, &wakes),
        means("round_cleared", 1, &places),
        means("round_started", 2, &wakes),
        means("round_cleared", 2, &places),
    ];
    assert_eq!(lowered.len(), expected.len());
    each(lowered.iter().zip(&expected), |(lowered, means)| {
        assert_eq!(
            flow_order(content(), &lowered.nodes),
            flow_order(content(), means)
        );
        if let Err(refused) = compile_lowered(
            content(),
            owner(content(), "area"),
            "test",
            lowered,
            &BTreeMap::new(),
        ) {
            panic!("a round doesn't compile: {refused}");
        }
    });
}

/// A step where nobody is known lacks whom or where it is for while it doesn't say, which is
/// unfinished; naming somebody who isn't there is a mistake.
#[test]
fn a_step_of_a_round_lacks_whom_it_is_for_until_it_says() {
    let coin = json!([{ "item": path("item", "map") }]);
    let fire = path("prop", "fire");
    let cases = [
        (json!({ "place": { "prop": fire } }), "a spot"),
        (json!({ "drop_loot": { "items": coin } }), "a spot"),
        (json!({ "clear_loot": { "within": 5 } }), "a spot"),
        (json!({ "open_market": {} }), "someone it is for"),
    ];
    each(cases, |(step, needed)| {
        let faults = |step: Value| {
            let round = json!({ "when_cleared": [step] });
            let round: RoundSteps = parse_in(content(), round);
            let mut behaviour = Behaviour::default();
            behaviour.does.extend(round.headings(SpawnerAt(0), 1));
            let lowered = lower_read(
                content(),
                "area",
                &behaviour,
                Facts::default(),
                BTreeMap::new(),
            );
            let faults = lowered.err().unwrap_or_default().into_iter();
            let told = faults.map(|fault| (fault.lacking, fault.expected));
            told.collect::<Vec<_>>()
        };
        assert_eq!(faults(step.clone()), [(true, needed.to_owned())], "{step}");
        let (word, _) = step
            .as_object()
            .and_then(|step| step.iter().next())
            .expect("a word");
        let field = if needed == "a spot" { "at" } else { "who" };
        let naming = |whom: &str| {
            let mut said = step.clone();
            said[word][field] = json!({ "type": whom });
            faults(said)
        };
        let theirs = naming("them");
        assert!(
            theirs.iter().any(|(lacking, _)| !lacking),
            "{step}: {theirs:?}"
        );
        if field == "at" {
            assert_eq!(naming("there"), [], "{step} where the last one fell");
        }
    });
}
