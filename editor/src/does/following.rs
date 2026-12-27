//! What the nodes of a script read, kept to what is handed on as the script is changed.

use std::collections::HashSet;

use engine::core::content::locate::escape;
use engine::core::content::serial::TypeTag;
use engine::core::script::{RunnerKind, Vocabulary, WordForm, written_nodes};
use engine::systems::dialogue::text::ScriptText;
use engine::systems::messages::tags::TextRun;
use serde_json::Value;

use super::script::{PageNode, PageScript, node_at};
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

    /// Has the node at `key` of `thing` read what it says now, where it said `before` and what stands
    /// at `edited` was typed or picked, and whoever reads what it hands on read that by what it is
    /// called now, where `was` is the script before.
    pub fn follow_words(
        &self,
        thing: &mut Value,
        (key, edited): (&str, &str),
        (was, before): (&PageScript, &Value),
    ) {
        let script = self.read(thing);
        let (Some(node), Some(old)) = (script.node(key), was.node(key)) else {
            return;
        };
        let now = names_said(thing, key);
        let named = names_in(before);
        let picked = thing.pointer(edited).filter(|edited| !edited.is_array());
        let picked = picked.map_or_else(Vec::new, names_in);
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
            let is_new = !node.read_names.contains(name);
            // Told once more, a name whose wire was taken off has one again.
            let waits = picked.contains(name) && node.reads_by(name).is_empty();
            if now.contains(name) && (is_new || waits) {
                wiring.read(key, name, &reaching.from);
            }
        }
        let renames = old.hands.len() == node.hands.len();
        let renamed = old.hands.iter().zip(&node.hands).filter(|_| renames);
        for (old, now) in renamed {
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
        // What it says may lead on itself, as an answer does, and be gone with its wire.
        let leads =
            |node: &PageNode| -> HashSet<String> { node.leads_to().map(str::to_owned).collect() };
        if leads(old) != leads(node) {
            self.follow_wires(thing);
        }
    }
}

/// Has the node at `key` of `thing` read by `new` what it read by `old`, in all it says.
pub(super) fn rename_read(thing: &mut Value, key: &str, (old, new): (&str, &str)) {
    let word = super::script_in(thing).and_then(|script| {
        let mut nodes = written_nodes(script);
        nodes
            .find(|(at, _)| *at == key)
            .map(|(_, node)| node.word.to_owned())
    });
    let body = word.map(|word| format!("{}/{}", node_at("", key), escape(&word)));
    if let Some(body) = body.and_then(|body| thing.pointer_mut(&body)) {
        rename_in(body, (old, new));
    }
    if let Some(mut wiring) = Wiring::of(thing) {
        wiring.rename_read(key, (old, new));
    }
}

/// The names the node at `key` of `thing` reads values by in what it says.
pub(super) fn names_said(thing: &Value, key: &str) -> Vec<String> {
    written_body(thing, key).map_or_else(Vec::new, names_in)
}

fn written_body<'v>(thing: &'v Value, key: &str) -> Option<&'v Value> {
    let script = super::script_in(thing)?;
    let mut nodes = written_nodes(script);
    nodes.find(|(at, _)| *at == key).map(|(_, node)| node.body)
}

/// The names `held` reads values by, in its formulas and in the words it says.
pub(super) fn names_in(held: &Value) -> Vec<String> {
    let mut names = Vec::new();
    gather(held, &mut names);
    names
}

/// The field of the formula `held` that names a value, where it reads one.
fn names_by(held: &Value) -> Option<&'static str> {
    let known = Vocabulary::get();
    let tag = TypeTag::of_json(held)?;
    let word = known.word_names().find(|word| tag == *word)?;
    match known.word_says(word).form {
        WordForm::ValueName { value } | WordForm::ValueIs { value, .. } => Some(value),
        _ => None,
    }
}

/// The values the words `text` are filled in with, each by its name.
fn filled_in(text: &str) -> Vec<String> {
    let runs = ScriptText::try_from(text).map_or_else(|_| Vec::new(), |text| text.runs());
    let filled = runs.into_iter().filter_map(|run| match run {
        TextRun::Filled { source, .. } => Some(source.trim_matches(['{', '}']).to_owned()),
        _ => None,
    });
    filled.collect()
}

/// Has what `held` says read by `new` what it read by `old`.
pub(super) fn rename_in(held: &mut Value, (old, new): (&str, &str)) {
    let named = names_by(held);
    match held {
        Value::Object(fields) => {
            if let Some(name) = named.and_then(|field| fields.get_mut(field))
                && name.as_str() == Some(old)
            {
                *name = new.into();
            }
            fields
                .values_mut()
                .for_each(|held| rename_in(held, (old, new)));
        }
        Value::Array(held) => held.iter_mut().for_each(|held| rename_in(held, (old, new))),
        Value::String(text) => *text = refilled(text, (old, new)),
        _ => {}
    }
}

/// `text` filled in with `new` wherever it is with `old`.
fn refilled(text: &str, (old, new): (&str, &str)) -> String {
    let says = format!("{{{old}}}");
    let filled = |text: &str| filled_in(text).iter().filter(|name| *name == old).count();
    let mut text = text.to_owned();
    let mut from = 0;
    while let Some(at) = text[from..].find(&says).map(|at| from + at) {
        let mut renamed = text.clone();
        renamed.replace_range(at..at + says.len(), &format!("{{{new}}}"));
        // One that is said as it is written fills nothing in.
        if filled(&renamed) < filled(&text) {
            text = renamed;
        }
        from = at + 1;
    }
    text
}

fn gather(held: &Value, names: &mut Vec<String>) {
    match held {
        Value::Object(fields) => {
            let name = names_by(held).and_then(|field| fields.get(field)?.as_str());
            names.extend(name.map(str::to_owned));
            fields.values().for_each(|held| gather(held, names));
        }
        Value::Array(held) => held.iter().for_each(|held| gather(held, names)),
        Value::String(text) if text.contains('{') => names.extend(filled_in(text)),
        _ => {}
    }
}
