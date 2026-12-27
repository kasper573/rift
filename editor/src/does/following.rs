//! What the nodes of a script read, kept to what is handed on as the script is changed.

use engine::core::content::serial::TypeTag;
use engine::core::script::{RunnerKind, Vocabulary, WordForm, written_nodes};
use engine::systems::dialogue::text::ScriptText;
use engine::systems::messages::tags::TextRun;
use serde_json::Value;

use super::script::PageScript;
use super::wiring::Wiring;
use crate::project::Project;

/// Whose script is changed.
#[derive(Clone, Copy)]
pub(super) struct ScriptOf<'a> {
    pub project: &'a Project,
    pub table: &'a str,
    pub owner: Option<RunnerKind>,
}

impl ScriptOf<'_> {
    pub fn read(&self, thing: &Value) -> PageScript {
        PageScript::read(self.project, self.table, thing, self.owner)
    }

    /// Has every node of the script of `thing` read what it did from the nodes that hand it on now
    /// that its wires lead elsewhere.
    pub fn follow_wires(&self, thing: &mut Value) {
        let script = self.read(thing);
        let Some(mut wiring) = Wiring::of(thing) else {
            return;
        };
        for node in &script.nodes {
            for name in &node.read_names {
                wiring.read(&node.key, name, &script.followed(node, name));
            }
        }
    }

    /// Has the node at `key` of `thing` read what it says now, where it said `before`, and whoever
    /// reads what it hands on read that by what it is called now, where `was` is the script before.
    pub fn follow_words(&self, thing: &mut Value, key: &str, (was, before): (&PageScript, &Value)) {
        let script = self.read(thing);
        let (Some(node), Some(old)) = (script.node(key), was.node(key)) else {
            return;
        };
        let now = written_body(thing, key).map_or_else(Vec::new, names_in);
        let named = names_in(before);
        let Some(mut wiring) = Wiring::of(thing) else {
            return;
        };
        for name in &node.read_names {
            if named.contains(name) && !now.contains(name) {
                wiring.read_no_more(key, name);
            }
        }
        for reaching in script.reaching(node) {
            let name = &reaching.here.name;
            if now.contains(name) && !node.read_names.contains(name) {
                wiring.read(key, name, &reaching.from);
            }
        }
        if old.hands.len() != node.hands.len() {
            return;
        }
        for (old, now) in old.hands.iter().zip(&node.hands) {
            let (old, now) = (&old.here.name, &now.here.name);
            if old == now {
                continue;
            }
            for reader in &script.nodes {
                let reads = reader.reads.iter();
                for read in reads.filter(|read| read.from == key && read.value == *old) {
                    let from = reader.reads.iter().filter(|one| one.name == read.name);
                    let from = from.map(|one| {
                        let renamed = one.from == key && one.value == *old;
                        let value = if renamed { now } else { &one.value };
                        (one.from.clone(), value.clone())
                    });
                    wiring.read(&reader.key, &read.name, &from.collect::<Vec<_>>());
                }
            }
        }
    }
}

fn written_body<'v>(thing: &'v Value, key: &str) -> Option<&'v Value> {
    let script = super::script_in(thing)?;
    let mut nodes = written_nodes(script);
    nodes.find(|(at, _)| *at == key).map(|(_, node)| node.body)
}

/// The names `held` reads values by, in its formulas and in the words it says.
fn names_in(held: &Value) -> Vec<String> {
    let mut names = Vec::new();
    gather(held, &mut names);
    names
}

fn gather(held: &Value, names: &mut Vec<String>) {
    match held {
        Value::Object(fields) => {
            let known = Vocabulary::get();
            let word = TypeTag::of_json(held);
            let word = word.and_then(|tag| known.word_names().find(|word| tag == *word));
            if let Some(WordForm::ValueName { value } | WordForm::ValueIs { value, .. }) =
                word.map(|word| known.word_says(word).form)
            {
                names.extend(fields.get(value).and_then(Value::as_str).map(str::to_owned));
            }
            fields.values().for_each(|held| gather(held, names));
        }
        Value::Array(held) => held.iter().for_each(|held| gather(held, names)),
        Value::String(text) if text.contains('{') => {
            let runs =
                ScriptText::try_from(text.as_str()).map_or_else(|_| Vec::new(), |text| text.runs());
            let filled = runs.into_iter().filter_map(|run| match run {
                TextRun::Filled { source, .. } => Some(source.trim_matches(['{', '}']).to_owned()),
                _ => None,
            });
            names.extend(filled);
        }
        _ => {}
    }
}
