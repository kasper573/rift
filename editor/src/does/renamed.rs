//! An input called something else, followed by whatever reads it and whatever fills it in.

use engine::core::content::{ContentFile, fields_file};
use engine::core::script::{Behaviour, RoutineDef, RoutineUse};
use engine::field;
use engine::systems::command::{CommandInputDef, TerminalCommandDef};
use serde_json::Value;

use super::following::{ScriptOf, rename_in};
use super::wiring::{Wiring, rename_key};
use crate::project::{ContentEdit, Project};

/// Where `thing`, one of `table` that stands at `key` and is written by `edit`, calls an input
/// otherwise than its file does, has what it does read that by its new name, and whatever fills it
/// in do so by that name too.
pub(crate) fn follow_input(
    project: &Project,
    edit: &mut ContentEdit,
    (table, key): (&str, &str),
    thing: &mut Value,
) {
    let was = project.laid_json(key);
    let Some((old, new)) = was.and_then(|was| renamed(&inputs(table, &was), &inputs(table, thing)))
    else {
        return;
    };
    read_as(project, table, thing, (&old, &new));
    if table != RoutineDef::TABLE {
        return;
    }
    let own = fields_file(key);
    for usage in project.usages.of_content(&project.loaded_as(key)) {
        // A step that runs a part of a routine says what fills it in as a thing that shares it does.
        let Some(at) = usage.pointer.strip_suffix(field!(RoutineUse, routine)) else {
            continue;
        };
        let with = format!("{at}{}", field!(RoutineUse, with));
        if usage.file == own {
            rename_key(thing.pointer_mut(&with), (&old, &new));
            continue;
        }
        let file = project.stands_at(&usage.file);
        edit.update_json(&project.files, &file, |json| {
            let filled = json.pointer_mut(&with)?;
            filled.get(&old)?;
            rename_key(Some(filled), (&old, &new));
            Some(())
        });
    }
}

/// What `thing` asks for, each by its name.
fn inputs(table: &str, thing: &Value) -> Vec<String> {
    match table {
        TerminalCommandDef::TABLE => {
            let inputs = thing.pointer(field!(TerminalCommandDef, inputs));
            let inputs = inputs.and_then(Value::as_array).into_iter().flatten();
            let names = inputs.map(|input| input.pointer(field!(CommandInputDef, name))?.as_str());
            names
                .map(|name| name.unwrap_or_default().to_owned())
                .collect()
        }
        RoutineDef::TABLE => {
            let asks = thing.pointer(field!(RoutineDef, asks));
            let asks = asks.and_then(Value::as_object).into_iter().flatten();
            asks.map(|(name, _)| name.clone()).collect()
        }
        _ => Vec::new(),
    }
}

/// The one of `was` that is called otherwise in `now`, with what it is called there.
fn renamed(was: &[String], now: &[String]) -> Option<(String, String)> {
    if was.len() != now.len() {
        return None;
    }
    let gone: Vec<&String> = was.iter().filter(|name| !now.contains(name)).collect();
    let come: Vec<&String> = now.iter().filter(|name| !was.contains(name)).collect();
    match (&gone[..], &come[..]) {
        ([old], [new]) => Some(((*old).clone(), (*new).clone())),
        _ => None,
    }
}

/// Has the nodes and the rows of `thing` read by `new` the input that was `old`. A node goes on
/// calling it what it did, as it does whatever else is handed to it.
fn read_as(project: &Project, table: &str, thing: &mut Value, (old, new): (&str, &str)) {
    if let Some(rows) = thing.pointer_mut(field!(Behaviour, while_active)) {
        rename_in(rows, (old, new));
    }
    let of = ScriptOf {
        project,
        table,
        owner: None,
    };
    let script = of.read(thing);
    // What a trigger tells itself by that name was never the input.
    let is_input = |from: &str| {
        let from = script.node(from).filter(|from| from.is_trigger);
        from.is_some_and(|from| from.handed(old).is_none())
    };
    if script.nodes.is_empty() {
        return;
    }
    let Some(mut wiring) = Wiring::of(thing) else {
        return;
    };
    for node in &script.nodes {
        for name in &node.read_names {
            let reads = node.reads.iter().filter(|read| read.name == *name);
            if !(reads.clone()).any(|read| read.value == old && is_input(&read.from)) {
                continue;
            }
            let from = reads.map(|read| {
                let is_input = read.value == old && is_input(&read.from);
                let value = if is_input { new } else { &read.value };
                (read.from.clone(), value.to_owned())
            });
            wiring.read(&node.key, name, &from.collect::<Vec<_>>());
        }
    }
}
