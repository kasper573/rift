use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

/// The value wired to a node as `name`, as its fields read it.
pub fn told(name: &str) -> Value {
    json!({ "type": "value", "value": name })
}

/// The script of `nodes`. What a node reads and doesn't wire itself is wired to it by the same
/// name, from the steps that keep it, or else from the triggers that lead to it.
pub fn script(nodes: Value) -> Value {
    let Value::Object(mut nodes) = nodes else {
        panic!("the nodes of a script go by their keys, not {nodes}");
    };
    let written = nodes.clone();
    for (key, node) in &mut nodes {
        let mut names = BTreeSet::new();
        names_read(&node[word_of(node)], &mut names);
        for name in &names {
            if !node["reads"][name].is_null() {
                continue;
            }
            let kept = written
                .iter()
                .filter(|(_, step)| step["keep"]["name"] == **name);
            let mut from: Vec<&String> = kept.map(|(key, _)| key).collect();
            if from.is_empty() {
                let triggers = written.iter().filter(|(_, node)| is_trigger(node));
                let leading = triggers.filter(|(trigger, _)| leads_to(&written, trigger, key));
                from = leading.map(|(key, _)| key).collect();
            }
            let wires = from.iter().map(|from| ((*from).clone(), json!(name)));
            node["reads"][name] = wires.collect::<Map<_, _>>().into();
        }
        if node["reads"].is_null() {
            node.as_object_mut().expect("a node").remove("reads");
        }
    }
    json!({ "nodes": nodes })
}

/// A script whose `steps` follow one another from `trigger`, each called by its word.
pub fn chain(trigger: Value, steps: Value) -> Value {
    let Value::Array(steps) = steps else {
        panic!("the steps of a chain are a list, not {steps}");
    };
    let mut laid: Vec<(String, Value)> = Vec::new();
    for node in std::iter::once(trigger).chain(steps) {
        let word = word_of(&node);
        let again = laid.iter().filter(|(_, node)| word_of(node) == word);
        let key = match again.count() {
            0 => word.to_owned(),
            again => format!("{word}_{}", again + 1),
        };
        if let Some((_, before)) = laid.last_mut() {
            before["to"] = json!({ "next": key });
        }
        laid.push((key, node));
    }
    script(laid.into_iter().collect::<Map<_, _>>().into())
}

/// `step`, whose dots lead to the nodes `to` names.
pub fn leads(mut step: Value, to: Value) -> Value {
    step["to"] = to;
    step
}

/// A step in which the narrator says `text` and the player picks one of `answers`.
pub fn dialogue(text: &str, answers: Value) -> Value {
    json!({ "dialogue": { "text": text, "by": "narrator", "answers": answers } })
}

/// A step in which the narrator says `text`.
pub fn said(text: &str) -> Value {
    json!({ "dialogue": { "text": text, "by": "narrator" } })
}

/// What a creature's file says it does to hunt: hostile from the start, it fights the nearest
/// character within `within` metres, and looks again at least once a second while there is none.
pub fn hunting(within: f32) -> Value {
    json!({ "script": script(json!({
        "when_started": { "when_started": {}, "to": { "next": "turn_hostile" } },
        "turn_hostile": {
            "set_attitude": { "attitude": "hostile" },
            "to": { "next": "hunt" },
        },
        "hunt": { "repeat": {}, "to": { "each_time": "look" } },
        "look": {
            "keep": {
                "name": "target",
                "value": { "type": "nearest", "among": "characters", "within": within },
            },
            "to": { "next": "found" },
        },
        "found": {
            "if": { "holds": { "type": "present", "value": told("target") } },
            "to": { "yes": "attack", "no": "wait" },
        },
        "attack": {
            "attack": { "target": told("target"), "within": within, "priority": 5 },
            "to": { "next": "hunt", "if_unable": "hunt" },
        },
        "wait": { "wait": { "seconds": 0 }, "to": { "next": "hunt" } },
    })) })
}

fn is_trigger(node: &Value) -> bool {
    let word = word_of(node);
    word == "every" || word.starts_with("when_")
}

/// Whether a way through `nodes` leads from `from` to `to`.
fn leads_to(nodes: &Map<String, Value>, from: &str, to: &str) -> bool {
    let mut came = BTreeSet::new();
    let mut ahead = vec![from.to_owned()];
    while let Some(at) = ahead.pop() {
        if let Some(node) = nodes.get(&at).filter(|_| came.insert(at)) {
            ways_on(node, &mut ahead);
        }
    }
    came.contains(to)
}

/// Gathers in `ways` every node a node leads to, by its dots or by its answers.
fn ways_on(held: &Value, ways: &mut Vec<String>) {
    match held {
        Value::Object(fields) => {
            for (field, held) in fields {
                match held {
                    Value::String(to) if field == "to" => ways.push(to.clone()),
                    Value::Object(to) if field == "to" => {
                        ways.extend(to.values().filter_map(Value::as_str).map(str::to_owned));
                    }
                    _ => ways_on(held, ways),
                }
            }
        }
        Value::Array(held) => held.iter().for_each(|held| ways_on(held, ways)),
        _ => {}
    }
}

fn word_of(node: &Value) -> &str {
    let fields = node.as_object().into_iter().flat_map(Map::keys);
    let mut words = fields.filter(|field| !["name", "reads", "to"].contains(&field.as_str()));
    words.next().expect("a trigger or a step under its word")
}

/// Gathers in `names` every value `held` reads: those its formulas read, and those its texts fill
/// in.
fn names_read(held: &Value, names: &mut BTreeSet<String>) {
    match held {
        Value::Object(fields) => {
            let formula =
                matches!(fields.get("type"), Some(word) if word == "value" || word == "is");
            if let Some(Value::String(name)) = fields.get("value").filter(|_| formula) {
                names.insert(name.clone());
            }
            fields.values().for_each(|held| names_read(held, names));
        }
        Value::Array(held) => held.iter().for_each(|held| names_read(held, names)),
        Value::String(text) => {
            let opened = text.split('{').skip(1);
            let filled = opened.filter_map(|rest| Some(rest.split_once('}')?.0));
            let named = |name: &&str| name.chars().all(|c| c.is_alphanumeric() || c == '_');
            names.extend(filled.filter(named).map(str::to_owned));
        }
        _ => {}
    }
}
