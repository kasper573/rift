use std::collections::{BTreeMap, BTreeSet};

use engine::core::content::{ContentScope, with_content};
use engine::core::script::{
    Behaviour, Expr, Facts, Node, RunnerKind, ScriptEffect, ScriptOwner, Vocabulary,
    compile_lowered,
};
use engine::systems::item::steps::UsedUp;
use engine::systems::skill::steps::{PreferredSkill, PreferredSkills};
use engine::systems::skill::{Affects, Targeting};
use engine::systems::spawner::SpawnerAt;
use serde_json::{Value, json};
use testkit::{chain, path, told};

use crate::behaving::{content, each, flow_order, lower, lower_read, owner, refused};
use crate::game::{gulls, parse_in};
use crate::nodes::read_nodes;

/// A script, and the nodes of a flow that does the same.
struct Case {
    kind: &'static str,
    script: Value,
    means: Value,
}

impl Case {
    fn check(&self) {
        let what = format!("{} on a {}", self.script, self.kind);
        let behaviour = json!({ "script": self.script });
        let lowered = lower(content(), self.kind, behaviour, facts(), BTreeMap::new())
            .unwrap_or_else(|faults| panic!("{what}: {faults:#?}"));
        let mut nodes = lowered[0].nodes.clone();
        // Which event a trigger answers is told apart from what its steps are.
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

    /// Each of its steps, by itself.
    fn steps(&self) -> impl Iterator<Item = (&str, Value)> {
        let nodes = self.script["nodes"].as_object().expect("nodes").values();
        let words = nodes.flat_map(|node| node.as_object().expect("a node"));
        words.filter_map(|(word, held)| {
            let known = Vocabulary::get().step_names().any(|step| step == word);
            known.then(|| (word.as_str(), json!({ word: held })))
        })
    }
}

fn facts() -> Facts {
    let skill = |name: &str, when: Value| PreferredSkill {
        skill: parse_in(content(), json!(path("skill", name))),
        when: parse_in(content(), when),
    };
    let near = json!({ "type": "<", "a": { "type": "distance", "to": told("target") }, "b": 3 });
    Facts::default().with(PreferredSkills(vec![
        skill("strike", near),
        skill("tough", Value::Null),
        skill("mend", Value::Null),
    ]))
}

fn talked_to() -> Value {
    json!({ "when_talked_to": { "reach": 2.0 } })
}

/// The nodes `nodes` of a creature, which talking to it begins at `a`, and which do as the nodes
/// `means`, from `a`.
fn case(nodes: Value, means: Value) -> Case {
    let mut script = json!({ "nodes": nodes });
    let mut trigger = talked_to();
    trigger["to"] = json!({ "next": "a" });
    script["nodes"]["when_talked_to"] = trigger;
    Case {
        kind: "npc",
        script,
        means,
    }
}

/// A single step of a creature that is talked to, which does as the nodes `means`, from `a`.
fn alone(step: Value, means: Value) -> Case {
    Case {
        kind: "npc",
        script: chain(talked_to(), json!([step])),
        means,
    }
}

/// A step that does the effect `means` and goes on to the one after it.
fn does(step: Value, means: Value) -> Case {
    goes_on_by(step, ("next", "next"), means)
}

/// A step that does the effect `means`, whose way out `dot` is taken as the effect takes `output`.
fn goes_on_by(step: Value, (dot, output): (&str, &str), mut means: Value) -> Case {
    let word = step.as_object().and_then(|step| step.keys().next());
    let word = word.expect("a step under its word").clone();
    means[output] = json!("b");
    let steps = json!([step, { "wait": { "seconds": 1 } }]);
    let mut script = chain(talked_to(), steps);
    script["nodes"][word]["to"] = json!({ dot: "wait" });
    Case {
        kind: "npc",
        script,
        means: json!({ "a": means, "b": wait(1) }),
    }
}

/// The same for a thing of the kind `kind`, as its trigger `trigger` begins it.
fn on(kind: &'static str, trigger: &str, mut case: Case) -> Case {
    let nodes = case.script["nodes"].as_object_mut().expect("nodes");
    let talked_to = nodes.remove("when_talked_to").expect("a trigger");
    nodes.insert(
        trigger.to_owned(),
        json!({ trigger: {}, "to": talked_to["to"] }),
    );
    Case { kind, ..case }
}

fn wait(seconds: u32) -> Value {
    json!({ "type": "wait", "seconds": seconds, "at_most": seconds as f32 })
}

fn cases() -> Vec<Case> {
    let owner = json!({ "type": "owner" });
    let me = json!({ "type": "creature" });
    let player = told("player");
    let the_player = json!({ "player": { "when_talked_to": "player" } });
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
            json!({ "notify": { "notice": gulls(), "who": player } }),
            json!({ "type": "notify", "notice": gulls() }),
        ),
        does(
            json!({ "show_item": { "item": gold, "who": player } }),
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
                "face": player,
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
            json!({ "dismount": { "who": player } }),
            json!({ "type": "dismount" }),
        ),
        does(
            json!({ "stance": { "stance": "shield" } }),
            json!({ "type": "set_stance", "who": owner, "stance": "shield" }),
        ),
        does(
            json!({ "face": { "toward": player } }),
            json!({ "type": "face", "toward": { "type": "subject" } }),
        ),
        alone(
            json!({ "change_look": { "look": look, "holds": [pass] } }),
            json!({
                "a": { "type": "set_appearance", "look": look, "next": "b" },
                "b": { "type": "set_held", "items": [pass] },
            }),
        ),
        // Fight.
        does(
            json!({ "damage": { "type": fire, "amount": 3, "penetration": 2, "who": player } }),
            json!({ "type": "damage", "of": fire, "by": 3, "penetration": 2 }),
        ),
        does(
            json!({ "damage": { "type": "none", "by_weapon": true, "amount": 3, "who": player } }),
            json!({ "type": "damage", "of": { "type": "held_weapon" }, "by": 3 }),
        ),
        does(
            json!({ "damage": { "takes": "mana", "amount": 3, "who": player } }),
            json!({ "type": "damage", "takes": "mana", "by": 3 }),
        ),
        does(
            json!({ "heal": { "amount": "full", "who": player } }),
            json!({ "type": "heal", "by": "full" }),
        ),
        does(
            json!({ "apply": { "status": guarded, "for": "until_removed", "power": 2, "who": me } }),
            json!({ "type": "apply_status", "who": owner, "effect": guarded, "power": 2 }),
        ),
        does(
            json!({ "remove": {
                "statuses": { "kinds": [path("status_types", "venom")] },
                "count": 1,
                "who": player,
            } }),
            json!({ "type": "remove_status", "types": [path("status_types", "venom")], "count": 1 }),
        ),
        does(
            json!({ "strip_shield": { "share": 0.5, "who": player } }),
            json!({ "type": "strip_shield", "by": 0.5, "share": true }),
        ),
        does(
            json!({ "strip_shield": { "points": 5, "who": player } }),
            json!({ "type": "strip_shield", "by": 5, "share": false }),
        ),
        does(
            json!({ "use_skill": { "skill": strike, "at": player } }),
            json!({ "type": "use_skill", "who": owner, "skill": strike, "at": { "type": "subject" } }),
        ),
        does(
            json!({ "use_skill": { "skill": path("skill", "mend"), "lent": true } }),
            json!({ "type": "use_skill", "who": owner, "skill": path("skill", "mend"), "lent": true }),
        ),
        case(
            json!({
                "a": {
                    "use_skills": { "on": player }, "reads": the_player,
                    "to": { "next": "b", "if_unable": "c" },
                },
                "b": { "wait": { "seconds": 1 } },
                "c": { "wait": { "seconds": 2 } },
            }),
            json!({
                "a": {
                    "type": "if",
                    "test": { "type": "less", "a": { "type": "distance", "actor": { "type": "subject" } }, "b": 3 },
                    "yes": "strike", "no": "mend",
                },
                "strike": {
                    "type": "use_skill", "who": owner, "skill": strike, "at": { "type": "subject" },
                    "next": "b", "refused": "mend",
                },
                "mend": {
                    "type": "use_skill", "who": owner, "skill": path("skill", "mend"),
                    "next": "b", "refused": "c",
                },
                "b": wait(1),
                "c": wait(2),
            }),
        ),
        case(
            json!({
                "a": {
                    "attack": { "target": player, "within": 9, "priority": 5 }, "reads": the_player,
                    "to": { "next": "b", "if_unable": "reason" },
                },
                "b": { "wait": { "seconds": 1 } },
                "reason": {
                    "if": { "holds": { "type": "is", "value": "reason", "is": "lost_target" } },
                    "reads": { "reason": { "a": "reason" } },
                    "to": { "yes": "c" },
                },
                "c": { "wait": { "seconds": 2 } },
            }),
            json!({
                "a": {
                    "type": "attack", "target": { "type": "subject" }, "within": 9, "priority": 5,
                    "defeated": "b", "lost": "lost_target", "interrupted": "interruption",
                },
                "b": wait(1),
                "lost_target": {
                    "type": "set", "values": [{ "local": "reason", "to": "lost_target" }], "next": "reason",
                },
                "interruption": {
                    "type": "set", "values": [{ "local": "reason", "to": "interruption" }], "next": "reason",
                },
                "reason": {
                    "type": "if",
                    "test": { "type": "equal", "a": { "type": "local", "local": "reason" }, "b": "lost_target" },
                    "yes": "c",
                },
                "c": wait(2),
            }),
        ),
        does(
            json!({ "set_attitude": { "attitude": "hostile" } }),
            json!({ "type": "set_attitude", "attitude": "hostile" }),
        ),
        // Show.
        does(
            json!({ "show": {
                "play": { "effect": healed }, "at": player, "from": me, "wait": true,
            } }),
            json!({ "type": "vfx", "effect": healed, "site": { "type": "path", "from": owner }, "wait": true }),
        ),
        does(
            json!({ "show": {
                "play": {
                    "effect": healed,
                    "params": { "core": [231, 255, 243], "body": [124, 231, 188, 90], "size": 2 },
                },
                "at": player,
            } }),
            json!({ "type": "vfx", "effect": healed, "params": {
                "core": [231, 255, 243], "body": [124, 231, 188, 90], "size": 2,
            } }),
        ),
        does(
            json!({ "sound": { "sound": waves, "heard_by": player } }),
            json!({ "type": "play_sound", "sfx": waves, "heard_by": { "type": "subject" } }),
        ),
        // Goods.
        goes_on_by(
            json!({ "take": {
                "items": [{ "item": gold, "count": 5 }, { "item": pass }],
                "who": player,
            } }),
            ("next", "done"),
            json!({ "type": "items", "take": [{ "item": gold, "count": 5 }, { "item": pass }] }),
        ),
        on(
            "item",
            "when_used",
            goes_on_by(
                json!({ "take": { "items": [{ "item": "this" }], "who": { "type": "user" } } }),
                ("next", "done"),
                json!({ "type": "items", "take": [{ "item": path("item", "map") }] }),
            ),
        ),
        goes_on_by(
            json!({ "give": { "item": gold, "count": 5, "who": player } }),
            ("next", "done"),
            json!({ "type": "items", "give": [{ "item": gold, "count": 5 }] }),
        ),
        goes_on_by(
            json!({ "give": {
                "item": gold,
                "count": { "type": "+", "a": 2, "b": 3 },
                "who": player,
            } }),
            ("next", "done"),
            json!({ "type": "items", "give": [
                { "item": gold, "count": { "type": "add", "a": 2, "b": 3 } },
            ] }),
        ),
        goes_on_by(
            json!({ "put_on": { "item": pass, "who": player } }),
            ("next", "done"),
            json!({ "type": "equip", "item": pass }),
        ),
        goes_on_by(
            json!({ "take_off": { "item": pass, "who": player } }),
            ("next", "done"),
            json!({ "type": "unequip", "item": pass }),
        ),
        does(
            json!({ "drop_loot": {
                "items": [{ "item": gold, "count": 2 }],
                "seen_by": player,
                "lasts": 30,
                "at": me,
            } }),
            json!({
                "type": "spawn_ground_items", "items": [{ "item": gold, "count": 2 }],
                "at": owner, "seen_by": { "type": "subject" }, "seconds": 30,
            }),
        ),
        does(
            json!({ "drop_loot": {
                "items": [{ "item": gold, "count": 2 }],
                "at": { "place": "yard" },
            } }),
            json!({
                "type": "spawn_ground_items", "items": [{ "item": gold, "count": 2 }],
                "at": { "place": "yard" },
            }),
        ),
        case(
            json!({
                "a": {
                    "drop_loot": {
                        "items": [{ "item": gold, "count": 2 }, { "item": pass }],
                        "from_bag": true, "who": player,
                    },
                    "reads": the_player,
                    "to": { "next": "b", "if_unable": "c" },
                },
                "b": { "wait": { "seconds": 1 } },
                "c": { "wait": { "seconds": 2 } },
            }),
            json!({
                "a": { "type": "drop_items", "item": gold, "count": 2, "done": "pass", "refused": "c" },
                "pass": { "type": "drop_items", "item": pass, "count": 1, "done": "b", "refused": "c" },
                "b": wait(1),
                "c": wait(2),
            }),
        ),
        does(
            json!({ "clear_loot": { "within": 4, "at": spot } }),
            json!({ "type": "clear_ground_items", "at": spot, "within": 4 }),
        ),
        does(
            json!({ "give_experience": { "amount": 40, "who": player } }),
            json!({ "type": "grant_xp", "xp": 40 }),
        ),
        goes_on_by(
            json!({ "ask_for_items": { "title": "Alms", "slots": 2, "who": player } }),
            ("handed_over", "submitted"),
            json!({ "type": "item_prompt", "title": "Alms", "slots": 2 }),
        ),
        case(
            json!({
                "a": {
                    "ask_for_items": { "title": "Alms", "slots": 2, "who": player }, "reads": the_player,
                    "to": { "handed_over": "b", "closed": "c" },
                },
                "b": {
                    "take_offered": { "offered": { "type": "value", "value": "alms" } },
                    "reads": { "alms": { "a": "offered" } },
                },
                "c": { "wait": { "seconds": 1 } },
            }),
            json!({
                "a": { "type": "item_prompt", "title": "Alms", "slots": 2, "submitted": "noted", "closed": "c" },
                "noted": {
                    "type": "set", "values": [{ "local": "offered", "to": { "type": "just_offered" } }], "next": "b",
                },
                "b": { "type": "take_offer", "offered": { "type": "local", "local": "offered" } },
                "c": wait(1),
            }),
        ),
        does(
            json!({ "teach_recipe": { "book": smithing, "recipe": "pass", "who": player } }),
            json!({ "type": "master_recipe", "recipe": { "book": smithing, "recipe": "pass" } }),
        ),
        // Quests and memory.
        goes_on_by(
            json!({ "offer_quest": { "quest": x_marks, "who": player } }),
            ("accepted", "accepted"),
            json!({ "type": "offer_quest", "quest": x_marks }),
        ),
        goes_on_by(
            json!({ "offer_quest": { "quest": x_marks, "asks": false, "who": player } }),
            ("accepted", "done"),
            json!({ "type": "accept_quest", "quest": x_marks }),
        ),
        case(
            json!({
                "a": {
                    "hand_in": { "quest": x_marks, "who": player }, "reads": the_player,
                    "to": { "handed_in": "b", "not_yet": "c", "if_unable": "d" },
                },
                "b": { "wait": { "seconds": 1 } },
                "c": { "wait": { "seconds": 2 } },
                "d": { "wait": { "seconds": 3 } },
            }),
            json!({
                "a": { "type": "turn_in", "quest": x_marks, "done": "b", "cancelled": "c", "refused": "d" },
                "b": wait(1),
                "c": wait(2),
                "d": wait(3),
            }),
        ),
        does(
            json!({ "finish_task": { "quest": x_marks, "task": "find_stone", "who": player } }),
            json!({ "type": "complete_task", "quest": x_marks, "task": "find_stone" }),
        ),
        does(
            json!({ "decide": { "quest": plea, "path": "Keep them", "who": player } }),
            json!({ "type": "decide", "quest": plea, "path": "Keep them" }),
        ),
        does(
            json!({ "fail_quest": { "quest": plea, "who": player } }),
            json!({ "type": "fail_quest", "quest": plea }),
        ),
        does(
            json!({ "remember": { "memory": bribed, "who": player } }),
            json!({ "type": "remember", "memory": bribed }),
        ),
        does(
            json!({ "remember": { "memory": bribed, "value": false, "who": player } }),
            json!({ "type": "forget", "memories": [bribed] }),
        ),
        // Open.
        goes_on_by(
            json!({ "open_shop": { "shop": path("shop", "box"), "who": player } }),
            ("next", "closed"),
            json!({ "type": "open_shop", "shop": path("shop", "box") }),
        ),
        goes_on_by(
            json!({ "open_crafting": {
                "title": "Forge",
                "books": [{ "book": smithing }, { "book": smithing, "items": [pass] }],
                "who": player,
            } }),
            ("next", "closed"),
            json!({ "type": "open_crafting", "title": "Forge", "from": [
                { "type": "book", "book": smithing },
                { "type": "subset", "book": smithing, "items": [pass] },
            ] }),
        ),
        does(
            json!({ "open_market": { "who": player } }),
            json!({ "type": "open_market" }),
        ),
        goes_on_by(
            json!({ "open_look_change": { "who": player } }),
            ("changed", "changed"),
            json!({ "type": "open_look_change" }),
        ),
        goes_on_by(
            json!({ "ask_skill_reset": { "who": player } }),
            ("accepted", "accepted"),
            json!({ "type": "ask_skill_reset" }),
        ),
        goes_on_by(
            json!({ "reset_skills": { "who": player } }),
            ("next", "done"),
            json!({ "type": "reset_skills" }),
        ),
        does(
            json!({ "list_commands": { "who": player } }),
            json!({ "type": "list_commands" }),
        ),
        // World.
        does(
            json!({ "send_to": { "to": spot, "who": player } }),
            json!({ "type": "warp", "to": spot }),
        ),
        does(
            json!({ "send_to": { "to": me, "who": player } }),
            json!({ "type": "warp_to_actor", "to": owner }),
        ),
        does(
            json!({ "send_to": { "to": "arrival", "who": player } }),
            json!({ "type": "return_to_spawn" }),
        ),
        does(
            json!({ "send_to": { "to": "way_out", "who": player } }),
            json!({ "type": "leave_instance" }),
        ),
        does(
            json!({ "enter_instance": {
                "to": vault,
                "return_to": spot,
                "reward": { "xp": 5 },
                "who": player,
            } }),
            json!({ "type": "enter_instance", "to": vault, "return_to": spot, "rewards": { "xp": 5 } }),
        ),
        does(
            json!({ "spawn": {
                "npc": path("npc", "bat"),
                "count": 2,
                "spread": 1.5,
                "at": player,
            } }),
            json!({
                "type": "spawn_npcs", "npc": path("npc", "bat"), "count": 2, "spread": 1.5,
                "near": "subject",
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
                "near": { "named": "yard" },
            }),
        ),
        does(
            json!({ "place": { "prop": path("prop", "fire"), "at": me } }),
            json!({ "type": "spawn_object", "prop": path("prop", "fire"), "at": owner }),
        ),
        goes_on_by(
            json!({ "despawn": { "who": me } }),
            ("next", "done"),
            json!({ "type": "despawn", "who": owner }),
        ),
        does(
            json!({ "set_left": { "left": 0, "who": { "type": "resources", "within": 3 } } }),
            json!({ "type": "set_left", "who": { "type": "resources", "within": 3 }, "left": 0 }),
        ),
        goes_on_by(
            json!({ "walk_to": { "to": spot, "within": 1, "priority": 3 } }),
            ("next", "arrived"),
            json!({ "type": "walk_to", "to": spot, "within": 1, "priority": 3 }),
        ),
        does(
            json!({ "wander": { "priority": 1 } }),
            json!({ "type": "wander", "priority": 1 }),
        ),
        // Order.
        case(
            json!({
                "a": { "if": { "holds": true }, "to": { "yes": "b", "no": "c" } },
                "b": { "wait": { "seconds": 1 }, "to": { "next": "c" } },
                "c": { "wait": { "seconds": 2 } },
            }),
            json!({
                "a": { "type": "if", "test": true, "yes": "b", "no": "c" },
                "b": { "type": "wait", "seconds": 1, "at_most": 1.0, "next": "c" },
                "c": wait(2),
            }),
        ),
        case(
            json!({
                "a": { "one_of": [{ "share": 1, "to": "b" }, { "share": 3, "to": "c" }, { "share": 2 }] },
                "b": { "wait": { "seconds": 1 }, "to": { "next": "c" } },
                "c": { "wait": { "seconds": 2 } },
            }),
            json!({
                "a": { "type": "random", "weights": [1, 3, 2], "outputs": ["b", "c", null] },
                "b": { "type": "wait", "seconds": 1, "at_most": 1.0, "next": "c" },
                "c": wait(2),
            }),
        ),
        case(
            json!({
                "a": { "repeat": { "times": 3 }, "to": { "each_time": "b", "after": "c" } },
                "b": { "wait": { "seconds": 0 }, "to": { "next": "a" } },
                "c": { "wait": { "seconds": 1 } },
            }),
            json!({
                "a": { "type": "repeat", "times": 3, "at_most": 3, "each": "b", "then": "c" },
                "b": { "type": "wait", "seconds": 0, "at_most": 1.0, "next": "a" },
                "c": wait(1),
            }),
        ),
        case(
            json!({
                "a": { "wait": { "seconds": 1 }, "to": { "next": "b" } },
                "b": {
                    "repeat": { "while": { "type": "in_combat" } },
                    "to": { "each_time": "a", "after": "c" },
                },
                "c": { "wait": { "seconds": 2 } },
            }),
            json!({
                "a": { "type": "wait", "seconds": 1, "at_most": 1.0, "next": "b" },
                "b": { "type": "if", "test": { "type": "in_combat", "of": owner }, "yes": "a", "no": "c" },
                "c": wait(2),
            }),
        ),
        case(
            json!({
                "a": { "repeat": {}, "to": { "each_time": "b" } },
                "b": { "wait": { "seconds": 1 }, "to": { "next": "c" } },
                "c": { "wait": { "seconds": 2 }, "to": { "next": "a" } },
            }),
            json!({
                "a": { "type": "wait", "seconds": 1, "at_most": 1.0, "next": "b" },
                "b": { "type": "wait", "seconds": 2, "at_most": 2.0, "next": "a" },
            }),
        ),
        case(
            json!({
                "a": { "keep": { "name": "pause", "value": 2 }, "to": { "next": "visits" } },
                "visits": {
                    "keep": {
                        "name": "visits",
                        "value": { "type": "+", "a": { "type": "value", "value": "before" }, "b": 1 },
                        "for_good": true,
                    },
                    "reads": { "before": { "visits": "visits" } },
                    "to": { "next": "b" },
                },
                "b": {
                    "wait": { "seconds": { "type": "value", "value": "long" } },
                    "reads": { "long": { "a": "pause" } },
                },
            }),
            json!({
                "a": {
                    "type": "set", "values": [{ "local": "pause", "to": 2 }], "next": "visits",
                },
                "visits": {
                    "type": "set",
                    "values": [{ "state": "visits", "to": {
                        "type": "add", "a": { "type": "state", "state": "visits" }, "b": 1,
                    } }],
                    "next": "b",
                },
                "b": { "type": "wait", "seconds": { "type": "local", "local": "pause" }, "at_most": 3600.0 },
            }),
        ),
        // A talk.
        case(
            json!({
                "a": { "dialogue": { "text": "Hello.", "gesture": "nod" }, "to": { "next": "again" } },
                "again": {
                    "dialogue": { "text": "You again.", "by": "player", "camera": "participants" },
                    "to": { "next": "answers" },
                },
                "answers": { "dialogue": { "answers": [
                    { "label": "Bye.", "requires": true, "to": "b" },
                    { "label": "Well?" },
                ] } },
                "b": { "wait": { "seconds": 1 } },
            }),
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
                        { "label": "Well?" },
                    ],
                },
                "b": wait(1),
            }),
        ),
        // What comes of a step.
        case(
            json!({
                "a": {
                    "move": { "to": player, "by": { "vanish": { "seconds": 0.2 } } }, "reads": the_player,
                    "to": { "next": "b", "if_unable": "c" },
                },
                "b": { "wait": { "seconds": 1 } },
                "c": { "wait": { "seconds": 2 } },
            }),
            json!({
                "a": {
                    "type": "displace", "who": owner, "to": { "type": "position" },
                    "by": { "travel": { "type": "vanish", "seconds": 0.2 } }, "next": "b", "blocked": "c",
                },
                "b": wait(1),
                "c": wait(2),
            }),
        ),
        case(
            json!({
                "a": {
                    "apply": { "status": guarded, "for": 5, "who": player }, "reads": the_player,
                    "to": { "next": "b", "if_unable": "c" },
                },
                "b": { "wait": { "seconds": 1 } },
                "c": { "wait": { "seconds": 2 } },
            }),
            json!({
                "a": { "type": "apply_status", "effect": guarded, "seconds": 5, "next": "b", "warded": "c" },
                "b": wait(1),
                "c": wait(2),
            }),
        ),
    ]
}

/// The steps the tests of what is run, and of what an area holds, go through.
const ELSEWHERE: [&str; 2] = ["run", "wake"];

#[test]
fn every_step_does_what_the_nodes_it_stands_for_do() {
    let cases = cases();
    let tried: BTreeSet<&str> = cases
        .iter()
        .flat_map(Case::steps)
        .map(|(word, _)| word)
        .chain(ELSEWHERE)
        .collect();
    let known: BTreeSet<&str> = Vocabulary::get().step_names().collect();
    assert_eq!(tried, known);
    each(&cases, |case| case.check());
}

/// A trigger each kind of thing has, for a step to come after.
fn a_trigger_of_each_kind() -> Vec<(&'static str, Value)> {
    let gold = path("item", "gold");
    vec![
        ("npc", talked_to()),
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

/// The game refuses a step of a kind of thing it isn't for, and the vocabulary tells which kinds
/// each step is for, so whoever offers steps need not try them.
#[test]
fn a_step_is_done_only_by_the_kinds_of_thing_the_vocabulary_says_it_is_for() {
    each(cases().iter().flat_map(Case::steps), |(word, step)| {
        let owners = Vocabulary::get().step_owners(word);
        for (kind, trigger) in a_trigger_of_each_kind() {
            let runner = RunnerKind::named(kind).expect("a kind of owner");
            let meant = owners.is_empty() || owners.contains(&runner);
            let script = chain(trigger, json!([step]));
            let refused = refused(content(), kind, json!({ "script": script }));
            let not_for = format!("not for {kind} owners");
            assert_eq!(
                refused.iter().any(|why| why.contains(&not_for)),
                !meant,
                "{step} on a {kind}: {refused:?}"
            );
        }
    });
    let free = Vocabulary::get().step_owners("wait");
    assert!(free.is_empty(), "a step for every kind names none");
}

#[test]
fn every_script_is_written_back_as_it_was_read() {
    each(cases(), |case| {
        let mut behaviour = json!({ "script": case.script });
        behaviour["script"]["nodes"]["a_name"] =
            json!({ "wait": { "seconds": 1 }, "name": "Hold on" });
        behaviour["script"]["layout"] = json!({ "a_name": {
            "at": [40, -12],
            "bends": { "next": [[60, 0], [60, 30]] },
            "reads": { "long": { "a": [[10, 10]] } },
        } });
        let read: Behaviour = parse_in(content(), behaviour.clone());
        let (written, _) =
            with_content(ContentScope::of(content()), || serde_json::to_value(&read));
        assert_eq!(written.expect("a script is written"), behaviour);
    });
}

/// The triggers the tests of what is run, and of a life's rounds, begin at.
const BEGUN_ELSEWHERE: [&str; 3] = ["when_run", "when_round_started", "when_round_cleared"];

/// A trigger, the event it answers for a thing of its kind, and the names of what it hands on.
struct Begins {
    kind: &'static str,
    trigger: Value,
    event: Value,
    hands_on: &'static [&'static str],
}

fn triggers() -> Vec<Begins> {
    let gold = path("item", "gold");
    let fire = path("damage_types", "fire");
    let spell = path("skill_types", "spell");
    let begins = |kind, trigger, event, hands_on| Begins {
        kind,
        trigger,
        event,
        hands_on,
    };
    let traded: &[&str] = &["customer", "goods", "how_many"];
    let harvested: &[&str] = &["harvester", "goods", "how_many"];
    vec![
        begins(
            "item",
            json!({ "when_used": {} }),
            json!({ "event": "used" }),
            &[],
        ),
        begins(
            "skill",
            json!({ "when_used": {} }),
            json!({ "event": "used" }),
            &["targets", "unseen"],
        ),
        begins(
            "object",
            json!({ "when_used": { "news": true } }),
            json!({ "event": "interacted", "news": true }),
            &["user"],
        ),
        begins(
            "npc",
            json!({ "when_talked_to": { "verb": "read", "reach": 3.0, "marks": ["merchant"] } }),
            json!({ "event": "interacted", "verb": "read", "reach": 3.0, "marks": ["merchant"] }),
            &["player"],
        ),
        begins(
            "npc",
            json!({ "when_started": {} }),
            json!({ "event": "started" }),
            &[],
        ),
        begins(
            "status_effect",
            json!({ "when_started": {} }),
            json!({ "event": "activated" }),
            &[],
        ),
        begins(
            "mount",
            json!({ "when_ended": {} }),
            json!({ "event": "deactivated" }),
            &[],
        ),
        begins(
            "item",
            json!({ "every": { "seconds": 2.0 } }),
            json!({ "event": "interval", "seconds": 2.0 }),
            &[],
        ),
        begins(
            "item",
            json!({ "when_hit": { "by": fire } }),
            json!({ "event": "struck", "damage": fire }),
            &["attacker", "harm", "absorbed", "blow"],
        ),
        begins(
            "item",
            json!({ "when_hitting": {} }),
            json!({ "event": "dealt" }),
            &["target", "harm", "absorbed", "blow"],
        ),
        begins(
            "item",
            json!({ "when_using_skill": { "skills": [spell] } }),
            json!({ "event": "skill_used", "skills": { "of": [spell] } }),
            &[],
        ),
        begins(
            "npc",
            json!({ "when_near": { "within": 5.0, "who": "npcs", "fliers": false } }),
            json!({ "event": "came_near", "within": 5.0, "by": "npcs", "fliers": false }),
            &["approacher"],
        ),
        begins(
            "npc",
            json!({ "when_attacked": {} }),
            json!({ "event": "attacked" }),
            &["attacker"],
        ),
        begins(
            "npc",
            json!({ "when_defeated": {} }),
            json!({ "event": "defeated" }),
            &["victor"],
        ),
        begins(
            "npc",
            json!({ "when_told": { "words": ["friend"], "within": 4.0 } }),
            json!({ "event": "heard", "words": ["friend"], "within": 4.0 }),
            &["speaker"],
        ),
        begins(
            "object",
            json!({ "when_entered": { "who": "anyone" } }),
            json!({ "event": "entered", "by": "anyone" }),
            &["visitor"],
        ),
        begins(
            "area",
            json!({ "when_entered": { "first": true } }),
            json!({ "event": "discovered" }),
            &["visitor"],
        ),
        begins(
            "npc",
            json!({ "when_entered": { "place": "yard" } }),
            json!({ "event": "stood_on", "by": "characters", "object": "yard" }),
            &["visitor"],
        ),
        begins(
            "object",
            json!({ "when_left": {} }),
            json!({ "event": "left", "by": "characters" }),
            &["visitor"],
        ),
        begins(
            "area",
            json!({ "when_entered": {} }),
            json!({ "event": "entered", "by": "characters" }),
            &["visitor"],
        ),
        begins(
            "area",
            json!({ "when_left": { "who": "anyone" } }),
            json!({ "event": "left", "by": "anyone" }),
            &["visitor"],
        ),
        begins(
            "npc",
            json!({ "when_left": { "place": "yard" } }),
            json!({ "event": "stepped_off", "by": "characters", "object": "yard" }),
            &["visitor"],
        ),
        begins(
            "area",
            json!({ "when_time": { "time": "Night" } }),
            json!({ "event": "time_began", "time": "Night" }),
            &[],
        ),
        begins(
            "shop",
            json!({ "when_traded": { "item": gold } }),
            json!({ "event": "bought", "item": gold }),
            traded,
        ),
        begins(
            "shop",
            json!({ "when_traded": { "deal": "sells" } }),
            json!({ "event": "sold" }),
            traded,
        ),
        begins(
            "command",
            json!({ "when_sent": {} }),
            json!({ "event": "invoked" }),
            &[],
        ),
        begins(
            "quest",
            json!({ "when_quest": { "turns": "accepted" } }),
            json!({ "event": "accepted" }),
            &["player"],
        ),
        begins(
            "quest",
            json!({ "when_quest": { "turns": "completed" } }),
            json!({ "event": "completed" }),
            &["player"],
        ),
        begins(
            "quest",
            json!({ "when_quest": { "turns": "failed" } }),
            json!({ "event": "failed" }),
            &["player"],
        ),
        begins(
            "area",
            json!({ "when_levelled": {} }),
            json!({ "event": "leveled_up" }),
            &["player"],
        ),
        begins(
            "area",
            json!({ "when_died": { "who": "npcs" } }),
            json!({ "event": "died", "by": "npcs" }),
            &["fallen"],
        ),
        begins(
            "recipe_book",
            json!({ "when_crafted": { "item": gold } }),
            json!({ "event": "crafted", "item": gold }),
            &["crafter", "goods", "how_many"],
        ),
        begins(
            "resource",
            json!({ "when_harvested": { "item": gold } }),
            json!({ "event": "extracted", "item": gold }),
            harvested,
        ),
        begins(
            "resource",
            json!({ "when_harvested": { "emptied": true } }),
            json!({ "event": "ran_out" }),
            &["harvester"],
        ),
        begins(
            "item",
            json!({ "when_picked_up": {} }),
            json!({ "event": "picked_up" }),
            &[],
        ),
    ]
}

#[test]
fn every_trigger_answers_the_event_it_stands_for_and_hands_on_what_it_tells() {
    let tried: BTreeSet<String> = triggers()
        .iter()
        .flat_map(|begins| {
            begins
                .trigger
                .as_object()
                .expect("a trigger")
                .keys()
                .cloned()
        })
        .chain(BEGUN_ELSEWHERE.map(str::to_owned))
        .collect();
    let known: BTreeSet<String> = Vocabulary::get()
        .trigger_names()
        .map(str::to_owned)
        .collect();
    assert_eq!(tried, known);
    each(triggers(), |begins| {
        let Begins { kind, trigger, .. } = begins;
        let what = format!("{trigger} on a {kind}");
        let script = chain(trigger, json!([{ "wait": { "seconds": 1 } }]));
        let read: Behaviour = parse_in(content(), json!({ "script": script }));
        let lowered = lower_read(content(), kind, &read, facts(), BTreeMap::new())
            .unwrap_or_else(|faults| panic!("{what}: {faults:#?}"));
        let mut means = begins.event;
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
        let script = read.script.expect("a script");
        let (_, trigger) = script.triggers().next().expect("a trigger");
        let handed = trigger.hands_on(&ScriptOwner {
            content: content(),
            kind: owner(content(), kind).kind,
            facts: &facts(),
            inputs: &BTreeMap::new(),
        });
        let names: Vec<&str> = handed.iter().map(|handed| &*handed.name).collect();
        assert_eq!(names, begins.hands_on, "{what}");
    });
}

/// What a skill hands on as it is used is one or several, as it aims: whoever it lands on.
#[test]
fn a_skill_hands_on_whom_it_is_used_on_as_it_aims() {
    let one = Affects::Enemy;
    for (targeting, name) in [
        (Targeting::User, "target"),
        (Targeting::Single { affects: one }, "target"),
        (Targeting::MeleeArea { affects: one }, "targets"),
        (Targeting::RangedArea { affects: one }, "targets"),
    ] {
        let struck = chain(
            json!({ "when_used": {} }),
            json!([{ "damage": { "type": "none", "amount": 1, "who": told(name) } }]),
        );
        let lowered = lower(
            content(),
            "skill",
            json!({ "script": struck }),
            Facts::default().with(targeting),
            BTreeMap::new(),
        );
        lowered.unwrap_or_else(|faults| panic!("{name}: {faults:#?}"));
    }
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
                "when": { "type": "==", "a": told("attacker"), "b": { "type": "giver" } },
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
    let heals = chain(
        json!({ "when_used": {} }),
        json!([{ "heal": { "amount": 5, "who": { "type": "user" } } }]),
    );
    let lowered = lower(
        content(),
        "item",
        json!({ "script": heals }),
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

/// The script of a life begins as one of its rounds does, the one a trigger names or each of them,
/// and is handed where the round stood and which it was.
#[test]
fn a_life_begins_its_script_as_its_rounds_come_and_are_cleared() {
    let place = json!({ "place": { "prop": path("prop", "fire"), "at": told("place") } });
    let cleared = chain(
        json!({ "when_round_cleared": { "round": 2 } }),
        json!([place]),
    );
    let mut nodes = chain(
        json!({ "when_round_started": {} }),
        json!([{ "wake": { "life": "raid" } }]),
    );
    let both = nodes["nodes"].as_object_mut().expect("nodes");
    both.extend(cleared["nodes"].as_object().expect("nodes").clone());
    let lowered = lower(
        content(),
        "area",
        json!({ "script": nodes }),
        Facts::default().with(SpawnerAt(0)),
        BTreeMap::new(),
    )
    .unwrap_or_else(|faults| panic!("{faults:#?}"));
    let expected = [
        json!({
            "on": { "type": "on", "event": "round_started", "life": 0, "next": "a" },
            "a": { "type": "wake_life", "life": "raid" },
        }),
        json!({
            "on": { "type": "on", "event": "round_cleared", "life": 0, "round": 2, "next": "a" },
            "a": {
                "type": "spawn_object", "prop": path("prop", "fire"),
                "at": { "type": "event", "event": "at" },
            },
        }),
    ];
    assert_eq!(lowered.len(), expected.len());
    each(lowered.iter().zip(expected), |(lowered, means)| {
        let means: BTreeMap<String, Node> = read_nodes(content(), means);
        assert_eq!(
            flow_order(content(), &lowered.nodes),
            flow_order(content(), &means)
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

/// A step that doesn't say whom or where it is for, where that isn't the thing itself, is
/// unfinished: it lacks somebody, which no mistake does.
#[test]
fn a_step_lacks_whom_it_is_for_until_it_says() {
    let coin = json!([{ "item": path("item", "map") }]);
    let place = || told("place");
    let cases = [
        (
            json!({ "drop_loot": { "items": coin } }),
            "a spot",
            json!({ "drop_loot": { "items": coin, "at": place() } }),
        ),
        (
            json!({ "clear_loot": { "within": 5 } }),
            "a spot",
            json!({ "clear_loot": { "within": 5, "at": place() } }),
        ),
        (
            json!({ "dialogue": { "text": "The tide turns.", "gesture": "wave" } }),
            "somebody to say the line",
            json!({ "dialogue": { "text": "The tide turns.", "by": "narrator" } }),
        ),
    ];
    let faults = |step: Value| {
        let cleared = chain(json!({ "when_round_cleared": {} }), json!([step]));
        let facts = Facts::default().with(SpawnerAt(0));
        let script = json!({ "script": cleared });
        let lowered = lower(content(), "area", script, facts, BTreeMap::new());
        let faults = lowered.err().unwrap_or_default().into_iter();
        let told = faults.map(|fault| (fault.lacking, fault.expected));
        told.collect::<Vec<_>>()
    };
    each(cases, |(lacking, needed, whole)| {
        assert_eq!(
            faults(lacking.clone()),
            [(true, needed.to_owned())],
            "{lacking}"
        );
        assert_eq!(faults(whole.clone()), [], "{whole}");
    });
}
