//! What a step of the history did, in words: what became of the things it touched, worked out from
//! their files before it and after it.

use engine::core::content::files::{may_be_left_out, without_extension};
use engine::core::content::locate;
use engine::core::content::{
    FolderReader, How, RULES_FILE, SETTINGS_FILE, SchemaMark, fields_file, parent_of, table_of,
};
use engine::systems;
use engine::systems::area::Place;
use serde_json::Value;
use ui::words;

use super::files::{content_holding, fields_in};
use super::history::EditStep;
use super::{Project, laid_path};
use crate::does;
use crate::forms::{metres, named_in};
use crate::lists::{self, LISTS, ListedThings};
use crate::moves::{PathMove, file_name};
use crate::names::{in_words, title_of_file};
use crate::schema::{self, SchemaKind};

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
            // One of its parts made anew, its model or its map, is what the act was about, and
            // only the act's own words say so.
            let made_anew = change.bytes.is_some() && project.files.contains(&change.file);
            if beside && made_anew {
                return None;
            }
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
        let root = match *path {
            SETTINGS_FILE => &project.shapes.settings,
            path => (project.shapes).shape_of(table_of(path).unwrap_or_default()),
        };
        if let ([_], Some(said)) = (changed, does::topic_step(root, &was, &now)) {
            return Some(format!("{} · {said}", name_of(path, &now)));
        }
        let whole = Told {
            project,
            after,
            path,
            root,
            schema: root,
            field: "",
        };
        let mut changes = Vec::new();
        differences(&whole, (&was, &now), &mut changes);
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
        let mut fields: Vec<String> = Vec::new();
        for change in &told {
            if !fields.contains(&change.field) {
                fields.push(change.field.clone());
            }
        }
        return Some(match (&told[..], &fields[..]) {
            ([first, rest @ ..], _) if rest.iter().all(|change| change == first) => {
                format!("{name} · {}", first.said())
            }
            (_, few) if few.len() <= 3 => format!("{name} · {}", words::join_and(few)),
            (_, many) => format!("{name} · {} values", many.len()),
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

/// A field of a thing that changed: what its page calls it, and the values it went from and to
/// where they read in a line.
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

/// A value of a thing as its change is told: what describes it within the shape `root` of its
/// type, and what its page calls the field it is or is in.
#[derive(Clone, Copy)]
struct Told<'t> {
    project: &'t Project,
    after: &'t FolderReader,
    /// The thing it is of.
    path: &'t str,
    root: &'t Value,
    schema: &'t Value,
    field: &'t str,
}

impl Told<'_> {
    /// What holds under `name` in it, where it holds `value`: a field by what its type calls it
    /// on a page, an entry kept under a word or a thing by the name of that.
    fn held<'t>(&'t self, name: &'t str, label: &'t mut String, value: &Value) -> Told<'t> {
        let shape = self.shape_of(value);
        let field = match schema::kind(self.root, shape) {
            SchemaKind::Map(entries) => {
                let named = thing_named(self.after, name);
                *label = named.unwrap_or_else(|| schema::title(name));
                entries
            }
            _ => {
                let field = schema::property(shape, name);
                *label = schema::label(name, field);
                field
            }
        };
        Told {
            schema: field,
            field: label.as_str(),
            ..*self
        }
    }

    fn change(&self, was: &Value, now: &Value) -> FieldChange {
        FieldChange {
            field: self.field.to_owned(),
            old: self.shown(was),
            new: self.shown(now),
        }
    }

    /// Whether it is a field laid as one value whatever `value` holds.
    fn is_one_value(&self, value: &Value) -> bool {
        let how = SchemaMark::Lays.text_on(self.shape_of(value));
        !self.field.is_empty() && how.and_then(|how| how.parse().ok()) == Some(How::Value)
    }

    /// The shape `value` of it has.
    fn shape_of(&self, value: &Value) -> &Value {
        schema::settle(self.root, schema::non_null(self.root, self.schema), value)
    }

    /// `value` of it as a line shows it: what stands for something by the name its page says, and
    /// a place by its area and where in it.
    fn shown(&self, value: &Value) -> Option<String> {
        if SchemaMark::Place.is_on(self.shape_of(value)) {
            let place: Place = self.after.from_json(value).ok()?;
            let area = thing_named(self.after, self.after.path_of(place.area)?)?;
            return Some(format!(
                "{area} {}, {}",
                metres(place.at.x),
                metres(place.at.y)
            ));
        }
        let text = value.as_str();
        let named = text.and_then(|text| named_in(self.project, self.root, self.schema, text));
        named.or_else(|| shown(self.after, value))
    }
}

/// Every field `now` holds otherwise than `was` does, each at the deepest place its page shows
/// as one: a list whose entries hold more than a value each is one field, whatever changed in
/// it, and so is a list of numbers more than one of which changed. What holds several fields and
/// is one value, as a place or a cursor's picture, is one field too, and says which it is of
/// where only one of them changed. A list of what the thing does is told by its rows.
fn differences(told: &Told, (was, now): (&Value, &Value), found: &mut Vec<FieldChange>) {
    let one_each = |list: &[Value]| !list.iter().any(|held| held.is_array() || held.is_object());
    if alike(was, now) {
        return;
    }
    let place = (told.path, told.root);
    if let Some(rows) = does::rows_told(told.project, place, told.schema, (was, now)) {
        found.extend(rows.into_iter().map(|row| FieldChange {
            field: row,
            old: None,
            new: None,
        }));
        return;
    }
    match (was, now) {
        (Value::Object(_), Value::Object(_)) if SchemaMark::Place.is_on(told.shape_of(now)) => {
            found.push(told.change(was, now));
        }
        (Value::Object(_), Value::Object(_)) if told.is_one_value(now) => {
            let mut within = Vec::new();
            fields_apart(told, (was, now), &mut within);
            match <[FieldChange; 1]>::try_from(within) {
                Ok([one]) => found.push(FieldChange {
                    field: format!("{} · {}", told.field, one.field),
                    ..one
                }),
                Err(_) => found.push(told.change(was, now)),
            }
        }
        (Value::Object(_), Value::Object(_)) => fields_apart(told, (was, now), found),
        (Value::Array(was), Value::Array(now))
            if was.len() == now.len() && one_each(was) && one_each(now) && !as_one(was, now) =>
        {
            for (was, now) in was.iter().zip(now) {
                differences(told, (was, now), found);
            }
        }
        (was, now) => found.push(told.change(was, now)),
    }
}

/// The [`differences`] of each field of two values that hold their fields by name.
fn fields_apart(told: &Told, (was, now): (&Value, &Value), found: &mut Vec<FieldChange>) {
    let (Some(was), Some(now)) = (was.as_object(), now.as_object()) else {
        return;
    };
    let gone = was.iter().filter(|(name, _)| !now.contains_key(*name));
    let gone = gone.map(|(name, value)| (name, value, &Value::Null));
    let held = now.iter().map(|(name, value)| {
        let before = was.get(name).unwrap_or(&Value::Null);
        (name, before, value)
    });
    for (name, before, value) in held.chain(gone) {
        let shaped = if value.is_null() { before } else { value };
        let mut label = String::new();
        let field = told.held(name, &mut label, shaped);
        differences(&field, (before, value), found);
    }
}

/// Where `now` first holds something else than `was`: the row that came to a list, or the list one
/// went from. None where they read alike.
pub(super) fn first_apart(was: &Value, now: &Value) -> Option<String> {
    let mut at = String::new();
    let (mut was, mut now) = (was, now);
    if alike(was, now) {
        return None;
    }
    loop {
        let (name, held, holds) = match (was, now) {
            (Value::Object(before), Value::Object(after)) => {
                let held = |name: &String| before.get(name).unwrap_or(&Value::Null);
                let changed = after.iter().find(|(name, now)| !alike(held(name), now));
                let gone = || before.keys().find(|name| !after.contains_key(*name));
                let Some(name) = changed.map(|(name, _)| name).or_else(gone) else {
                    return Some(at);
                };
                let holds = after.get(name).unwrap_or(&Value::Null);
                (locate::escape(name), held(name), holds)
            }
            (Value::Array(before), Value::Array(after)) => {
                let mut unlike = before.iter().zip(after);
                let first = unlike.position(|(was, now)| !alike(was, now));
                let same = first.unwrap_or(before.len().min(after.len()));
                let moved = unlike.any(|(was, now)| !alike(was, now));
                if after.len() < before.len() {
                    return Some(at);
                }
                if after.len() > before.len() || moved {
                    return Some(format!("{at}/{same}"));
                }
                (same.to_string(), &before[same], &after[same])
            }
            _ => return Some(at),
        };
        at = format!("{at}/{name}");
        (was, now) = (held, holds);
    }
}

/// Whether two values read alike, a number however it is written.
fn alike(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::Number(one), Value::Number(other)) => {
            one == other || one.as_f64() == other.as_f64()
        }
        (Value::Array(one), Value::Array(other)) => {
            one.len() == other.len() && one.iter().zip(other).all(|(one, other)| alike(one, other))
        }
        (Value::Object(one), Value::Object(other)) => {
            one.len() == other.len()
                && one
                    .iter()
                    .all(|(name, one)| other.get(name).is_some_and(|other| alike(one, other)))
        }
        (one, other) => one == other,
    }
}

/// Whether two lists of numbers differ in more than one, and so as one value: a colour, a spot.
fn as_one(was: &[Value], now: &[Value]) -> bool {
    let numbers = |list: &[Value]| list.iter().all(Value::is_number);
    let unlike = was
        .iter()
        .zip(now)
        .filter(|(was, now)| !alike(was, now))
        .count();
    numbers(was) && numbers(now) && unlike > 1
}

/// `value` as a line shows it, none for one a line has no room for.
fn shown(after: &FolderReader, value: &Value) -> Option<String> {
    const LONGEST: usize = 32;
    match value {
        Value::Null => Some("nothing".to_owned()),
        Value::Bool(true) => Some("yes".to_owned()),
        Value::Bool(false) => Some("no".to_owned()),
        Value::Number(number) => number.as_f64().map(words::figure),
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
