//! What a step of the history did, in words: what became of the things it touched, worked out from
//! their files before it and after it.

use engine::core::content::files::{may_be_left_out, without_extension};
use engine::core::content::{
    FolderReader, RULES_FILE, SETTINGS_FILE, fields_file, parent_of, table_of,
};
use engine::systems;
use serde_json::Value;
use ui::words;

use super::files::{content_holding, fields_in};
use super::history::EditStep;
use super::{Project, laid_path};
use crate::lists::{self, LISTS, ListedThings};
use crate::moves::{PathMove, file_name};
use crate::names::{in_words, title_of_file};
use crate::schema;

/// What `step`, the last that stands in `project`, did: what the edit was called where nothing
/// plainer can be told from its files.
pub(super) fn of(project: &Project, step: &EditStep) -> String {
    told(project, step).unwrap_or_else(|| step.label.clone())
}

fn told(project: &Project, step: &EditStep) -> Option<String> {
    if !step.scenes.is_empty() {
        return None;
    }
    if let [PathMove { from, to }] = &step.moves[..]
        && table_of(from).is_none()
    {
        let group = |path: &str| in_words(file_name(path));
        return Some(if parent_of(from) == parent_of(to) {
            format!("{} renamed to {}", group(from), group(to))
        } else {
            format!("{} moved to {}", group(from), group(parent_of(to)))
        });
    }
    let mut made = Vec::new();
    let mut gone = Vec::new();
    let mut changed = Vec::new();
    for change in &step.before {
        // A clip is the thing it is a sound of, whether or not a file beside it states anything.
        if let Some(path) = without_extension(&change.file)
            && fields_file(path) != change.file
        {
            match (&change.bytes, project.files.contains(&change.file)) {
                (None, true) => made.push(path),
                (Some(_), false) => gone.push((path, title_of_file(path))),
                _ => return None,
            }
            continue;
        }
        if may_be_left_out(&change.file) {
            let thing = content_holding(&change.file)?;
            let with_its_clip = step.before.iter().any(|other| {
                other.file != change.file && without_extension(&other.file) == Some(thing)
            });
            if !with_its_clip {
                changed.push(thing);
            }
            continue;
        }
        let Some(path) = laid_path(&change.file) else {
            // A part of a thing that comes or goes with it is no news beside the thing.
            let beside = content_holding(&change.file).is_some_and(|thing| {
                step.before
                    .iter()
                    .any(|other| laid_path(&other.file) == Some(thing))
            });
            if beside || change.file.ends_with('/') {
                continue;
            }
            return None;
        };
        match (&change.bytes, project.files.contains(&change.file)) {
            (None, true) => made.push(path),
            (Some(bytes), false) => {
                let fields = fields_in(&change.file, bytes).unwrap_or_default();
                gone.push((path, name_of(path, &fields)));
            }
            _ => changed.push(path),
        }
    }
    let after = project.reader();
    let now = |path: &str| name_of(path, &after.laid_json(path).unwrap_or_default());
    match (&made[..], &gone[..]) {
        ([], []) => fields_told(project, step, &after, &changed),
        ([one], []) => Some(format!("{} added", now(one))),
        (many, []) => Some(format!("{} added", things(many))),
        ([], [(_, name)]) => Some(format!("{name} deleted")),
        ([], many) => Some(format!("{} deleted", things(&paths(many)))),
        ([to], [(from, name)]) if table_of(from) == table_of(to) => {
            Some(if parent_of(from) != parent_of(to) {
                format!("{name} moved to {}", group_of(project, to))
            } else if *name == now(to) {
                format!("{} renamed to {}", title_of_file(from), title_of_file(to))
            } else {
                format!("{name} renamed to {}", now(to))
            })
        }
        (to, from) if to.len() == from.len() => {
            let into = group_of(project, to[0]);
            let what = things(&paths(from));
            Some(if to.iter().all(|path| group_of(project, path) == into) {
                format!("{what} moved to {into}")
            } else {
                format!("{what} moved")
            })
        }
        _ => None,
    }
}

/// What changed of the fields of the things at `changed`, each as it is laid over what is under
/// it.
fn fields_told(
    project: &Project,
    step: &EditStep,
    after: &FolderReader,
    changed: &[&str],
) -> Option<String> {
    let before = project.reader_of(&project.files.with(&step.before));
    let mut told: Vec<FieldChange> = Vec::new();
    let mut name = String::new();
    for path in changed {
        let (was, now) = (before.laid_json(path)?, after.laid_json(path)?);
        let mut changes = Vec::new();
        differences(after, (&was, &now), "", &mut changes);
        if changes.is_empty() {
            return None;
        }
        if let ([_], [one]) = (changed, &changes[..]) {
            let (old, new) = (name_of(path, &was), name_of(path, &now));
            if old != new && one.new == Some(shown(after, &Value::from(new.as_str()))?) {
                return Some(format!("{old} renamed to {new}"));
            }
        }
        if changed.len() > 1 && changes.len() > 1 {
            return Some(format!("{} changed", things(changed)));
        }
        name = name_of(path, &now);
        told.extend(changes);
    }
    if let [_] = changed {
        return Some(match &told[..] {
            [one] => format!("{name} · {}", one.said()),
            [first, rest @ ..] if rest.iter().all(|change| change == first) => {
                format!("{name} · {}", first.said())
            }
            many if fields_of(many).len() <= 3 => {
                let fields = fields_of(many);
                format!("{name} · {}", words::join_and(&fields))
            }
            many => format!("{name} · {} values", many.len()),
        });
    }
    let (first, rest) = told.split_first()?;
    let what = things(changed);
    Some(if rest.iter().all(|change| change == first) {
        format!("{what} · {}", first.said())
    } else if rest.iter().all(|change| change.field == first.field) {
        format!("{what} · {}", first.field)
    } else {
        format!("{what} changed")
    })
}

/// The fields `changes` are of, each once.
fn fields_of(changes: &[FieldChange]) -> Vec<String> {
    let mut fields: Vec<String> = Vec::new();
    for change in changes {
        if !fields.contains(&change.field) {
            fields.push(change.field.clone());
        }
    }
    fields
}

/// A field of a thing that changed: its name in words, and the values it went from and to where
/// they read in a line.
#[derive(PartialEq)]
struct FieldChange {
    field: String,
    old: Option<String>,
    new: Option<String>,
}

impl FieldChange {
    fn said(&self) -> String {
        match (&self.old, &self.new) {
            (Some(old), Some(new)) => format!("{} {old} → {new}", self.field),
            _ => self.field.clone(),
        }
    }
}

/// Every value `now` holds otherwise than `was` does, each at the deepest place that tells them
/// apart.
fn differences(
    after: &FolderReader,
    (was, now): (&Value, &Value),
    field: &str,
    found: &mut Vec<FieldChange>,
) {
    match (was, now) {
        (was, now) if was == now => {}
        (Value::Object(was), Value::Object(now)) => {
            for (name, value) in now {
                let before = was.get(name).unwrap_or(&Value::Null);
                differences(after, (before, value), name, found);
            }
            for (name, value) in was {
                if !now.contains_key(name) {
                    differences(after, (value, &Value::Null), name, found);
                }
            }
        }
        (Value::Array(was), Value::Array(now)) if was.len() == now.len() && !as_one(was, now) => {
            for (was, now) in was.iter().zip(now) {
                differences(after, (was, now), field, found);
            }
        }
        (was, now) => found.push(FieldChange {
            field: thing_named(after, field).unwrap_or_else(|| schema::title(field)),
            old: shown(after, was),
            new: shown(after, now),
        }),
    }
}

/// Whether two lists of numbers differ in more than one, and so as one value: a colour, a spot.
fn as_one(was: &[Value], now: &[Value]) -> bool {
    let numbers = |list: &[Value]| list.iter().all(Value::is_number);
    let unlike = was.iter().zip(now).filter(|(was, now)| was != now).count();
    numbers(was) && numbers(now) && unlike > 1
}

/// `value` as a line shows it, none for one a line has no room for.
fn shown(after: &FolderReader, value: &Value) -> Option<String> {
    const LONGEST: usize = 32;
    match value {
        Value::Null => Some("nothing".to_owned()),
        Value::Bool(true) => Some("yes".to_owned()),
        Value::Bool(false) => Some("no".to_owned()),
        Value::Number(number) => Some(match number.as_f64() {
            Some(float) if !number.is_i64() && !number.is_u64() => {
                ((float * 1000.0).round() / 1000.0).to_string()
            }
            _ => number.to_string(),
        }),
        Value::String(text) => {
            let named = thing_named(after, text);
            Some(named.unwrap_or_else(|| words::clip(text, LONGEST)))
        }
        Value::Array(_) | Value::Object(_) => None,
    }
}

/// What the thing at `path` is called, where `path` is one of a thing.
fn thing_named(after: &FolderReader, path: &str) -> Option<String> {
    table_of(path)?;
    Some(name_of(path, &after.laid_json(path).unwrap_or_default()))
}

fn name_of(path: &str, fields: &Value) -> String {
    if path == SETTINGS_FILE {
        return "The game".to_owned();
    }
    if path == RULES_FILE {
        return "The rules".to_owned();
    }
    table_of(path)
        .and_then(|table| systems::registry().shown_name(table, fields))
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| title_of_file(path))
}

/// How many things are at `paths`, by what their list calls them when they are all of one kind.
fn things(paths: &[&str]) -> String {
    let table = paths.first().and_then(|path| table_of(path));
    let alike = paths.iter().all(|path| table_of(path) == table);
    let list = LISTS.iter().find(
        |list| matches!(list.holds, ListedThings::Kind(kind) if alike && Some(kind) == table),
    );
    let kind = list.map_or("things".to_owned(), |list| list.title.to_lowercase());
    format!("{} {kind}", paths.len())
}

fn paths<'a>(named: &[(&'a str, String)]) -> Vec<&'a str> {
    named.iter().map(|(path, _)| *path).collect()
}

fn group_of(project: &Project, path: &str) -> String {
    let list = table_of(path).and_then(lists::list_of_kind);
    let named = |list| lists::group_name(&project.files.index(), list, parent_of(path));
    list.map_or_else(|| title_of_file(parent_of(path)), named)
}
