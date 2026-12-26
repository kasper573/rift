//! What an edit changed in a list of what a thing does, each row told as its page says it.

use engine::core::content::{ContentFile, table_of};
use engine::core::script::{RoutineDef, RunnerKind};
use serde_json::{Map, Value};
use ui::words;

use super::row::{self, Said};
use super::{Held, Owner, Parts, Rows, held, keyed, outline, rows_of, shape_of};
use crate::expression::Known;
use crate::forms;
use crate::project::Project;
use crate::schema::{self, SchemaKind};

/// The changes that make `now` of `was`, a list of what a thing does or its topics, `shape` being
/// what the type `root` describes says they hold and `path` the thing they are of: none where they
/// are neither, or where too much of them changed to tell row by row.
pub(crate) fn rows_told(
    project: &Project,
    (path, root): (&str, &Value),
    shape: &Value,
    (was, now): (&Value, &Value),
) -> Option<Vec<String>> {
    if let Some((names, _)) = super::outline::routine_fields(root, shape) {
        return routines_told(project, names, (rows_in(was)?, rows_in(now)?));
    }
    let table = table_of(path).unwrap_or_default();
    let telling = Telling {
        project,
        root,
        owner: Owner {
            table: table.to_owned(),
            kind: RunnerKind::named(table),
            borne: None,
            lands_on_several: None,
        },
    };
    let told: Vec<String> = match schema::kind(root, schema::non_null(root, shape)) {
        SchemaKind::Array(items) => {
            let list = List {
                rows: schema::resolve(root, items),
                of: Of::Rows(rows_of(root, items)?),
                them: true,
            };
            let changes = telling.list(&list, (rows_in(was)?, rows_in(now)?))?;
            changes.iter().map(Change::said).collect()
        }
        SchemaKind::Map(lists) => {
            let Held::Steps(rows) = held(root, lists) else {
                return None;
            };
            let list = List {
                rows,
                of: Of::Rows(Rows::Steps),
                them: true,
            };
            telling.topics(&list, (topics_in(was)?, topics_in(now)?))?
        }
        _ => return None,
    };
    (!told.is_empty()).then_some(told)
}

/// What was done to the topics of a thing of the shape `root` between `was` and `now`, where that
/// is all that was done to it, but for the steps that go to them.
pub(crate) fn topic_step(root: &Value, was: &Value, now: &Value) -> Option<String> {
    let (field, _) = Parts::of(root, root).topics?;
    let none = Map::new();
    let topics = |thing: &'_ Value| thing.get(field).and_then(Value::as_object).cloned();
    let (before, after) = (topics(was), topics(now));
    let (before, after) = (before.unwrap_or(none.clone()), after.unwrap_or(none));
    let gone: Vec<&String> = before
        .keys()
        .filter(|name| !after.contains_key(*name))
        .collect();
    let came: Vec<&String> = after
        .keys()
        .filter(|name| !before.contains_key(*name))
        .collect();
    let (said, was, now) = match (&gone[..], &came[..]) {
        ([from], [to]) => {
            let mut renamed = was.clone();
            let held = renamed.get_mut(field)?.as_object_mut()?;
            let lines = held.shift_remove(*from)?;
            held.insert((*to).clone(), lines);
            outline::retopic(&mut renamed, from, Some(to));
            (format!("# {from} renamed to # {to}"), renamed, now.clone())
        }
        ([], [added]) => {
            let without = without_topic(now, field, added);
            (format!("# {added} added"), without_empty(was), without)
        }
        ([gone], []) => {
            let mut without = was.clone();
            let held = without.get_mut(field)?.as_object_mut()?;
            held.shift_remove(*gone)?;
            outline::retopic(&mut without, gone, None);
            let said = format!("# {gone} removed");
            (said, without_empty(&without), without_empty(now))
        }
        _ => return None,
    };
    (was == now).then_some(said)
}

/// The thing `value` with neither the topic `topic` nor a step that goes to it.
fn without_topic(value: &Value, field: &str, topic: &str) -> Value {
    fn take_steps(value: &mut Value, topic: &str) {
        match value {
            Value::Array(rows) => {
                rows.retain(|row| !outline::topics_of(row).any(|to| to == topic));
                rows.iter_mut().for_each(|row| take_steps(row, topic));
            }
            Value::Object(fields) => fields.values_mut().for_each(|held| take_steps(held, topic)),
            _ => {}
        }
    }
    let mut value = value.clone();
    if let Some(topics) = value.get_mut(field).and_then(Value::as_object_mut) {
        topics.shift_remove(topic);
    }
    take_steps(&mut value, topic);
    without_empty(&value)
}

/// `value` without the lists and the objects in it that hold nothing.
fn without_empty(value: &Value) -> Value {
    let holds = |value: &Value| match value {
        Value::Array(rows) => !rows.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        _ => true,
    };
    match value {
        Value::Array(rows) => rows.iter().map(without_empty).collect(),
        Value::Object(fields) => {
            let held = fields
                .iter()
                .map(|(name, held)| (name.clone(), without_empty(held)));
            Value::Object(held.filter(|(_, held)| holds(held)).collect())
        }
        value => value.clone(),
    }
}

/// The routines a thing came to share and those it no longer does, `names` being the field of a
/// row that names one: none where it shares the same ones.
fn routines_told(
    project: &Project,
    names: &str,
    (was, now): (&[Value], &[Value]),
) -> Option<Vec<String>> {
    let shared = |rows: &[Value], elsewhere: &[Value]| -> Vec<String> {
        let named = |row: &Value| row.get(names).and_then(Value::as_str).map(str::to_owned);
        let others: Vec<_> = elsewhere.iter().filter_map(named).collect();
        let only_here = rows.iter().filter_map(named);
        only_here
            .filter(|path| !others.contains(path))
            .map(|path| forms::name_in(project, RoutineDef::TABLE, &path))
            .collect()
    };
    let changes = match (shared(was, now), shared(now, was)) {
        (gone, came) if gone.is_empty() && came.is_empty() => return None,
        (gone, came) if gone.len() == 1 && came.len() == 1 => {
            vec![Change::Reworded(gone.concat(), came.concat())]
        }
        (gone, came) => {
            let gone = gone.into_iter().map(Change::Removed);
            gone.chain(came.into_iter().map(Change::Added)).collect()
        }
    };
    Some(changes.iter().map(Change::said).collect())
}

/// A change to the rows of a list, each as its page says it.
#[derive(PartialEq)]
enum Change {
    Added(String),
    Removed(String),
    Moved(String),
    /// What the row said, and what it says.
    Reworded(String, String),
    /// A part of the row that its sentence leaves out.
    Within(String, String),
}

impl Change {
    fn said(&self) -> String {
        const LONGEST: usize = 40;
        let clip = |row: &str| words::clip(row, LONGEST);
        match self {
            Change::Added(row) => format!("{} added", clip(row)),
            Change::Removed(row) => format!("{} removed", clip(row)),
            Change::Moved(row) => format!("{} moved", clip(row)),
            Change::Reworded(was, now) if clip(was) == clip(now) => {
                format!("{} changed", clip(now))
            }
            Change::Reworded(was, now) => format!("{} → {}", clip(was), clip(now)),
            Change::Within(row, part) => format!("{} · {part}", clip(row)),
        }
    }
}

/// What the rows of a list are.
#[derive(Clone, Copy)]
enum Of<'a> {
    Rows(Rows),
    /// The rows the step written with this word holds a list of.
    Branches(&'a str),
}

struct List<'a> {
    rows: &'a Value,
    of: Of<'a>,
    /// Whether the heading the list stands under is about someone.
    them: bool,
}

struct Telling<'a> {
    project: &'a Project,
    root: &'a Value,
    owner: Owner,
}

impl Telling<'_> {
    /// What makes the topics `now` of the topics `was`, each a list like `list`.
    fn topics(&self, list: &List, (was, now): (Topics, Topics)) -> Option<Vec<String>> {
        let gone: Vec<_> = was
            .iter()
            .filter(|(name, _)| now.iter().all(|(held, _)| held != name))
            .collect();
        let came: Vec<_> = now
            .iter()
            .filter(|(name, _)| was.iter().all(|(held, _)| held != name))
            .collect();
        let mut told = match (&gone[..], &came[..]) {
            ([(old, lines)], [(new, same)]) if lines == same => {
                vec![format!("# {old} renamed to # {new}")]
            }
            _ => {
                let gone = gone.iter().map(|(name, _)| format!("# {name} removed"));
                let came = came.iter().map(|(name, _)| format!("# {name} added"));
                gone.chain(came).collect()
            }
        };
        for (name, lines) in &now {
            let before = was
                .iter()
                .find(|(held, before)| held == name && before != lines);
            if let Some((_, before)) = before {
                let changes = self.list(list, (rows_in(before)?, rows_in(lines)?))?;
                told.extend(changes.iter().map(Change::said));
            }
        }
        Some(told)
    }

    fn list(&self, list: &List, (was, now): (&[Value], &[Value])) -> Option<Vec<Change>> {
        let each = |rows: &[Value], change: fn(String) -> Change| {
            let said = rows.iter().map(|row| self.sentence(list, row).map(change));
            said.collect::<Option<Vec<Change>>>()
        };
        if was.is_empty() {
            return each(now, Change::Added);
        }
        if now.is_empty() {
            return each(was, Change::Removed);
        }
        if was.len() == now.len() {
            if let Some(moved) = moved(was, now) {
                return each(std::slice::from_ref(moved), Change::Moved);
            }
            let unlike = was.iter().zip(now).filter(|(was, now)| was != now);
            let told = unlike.map(|(was, now)| self.row(list, (was, now)));
            let told = told.collect::<Option<Vec<_>>>()?;
            return Some(told.into_iter().flatten().collect());
        }
        let grew = now.len() > was.len();
        let (more, fewer) = if grew { (now, was) } else { (was, now) };
        let change = if grew { Change::Added } else { Change::Removed };
        if more.len() != fewer.len() + 1 {
            return None;
        }
        let at = (more.iter().zip(fewer))
            .position(|(one, other)| one != other)
            .unwrap_or(fewer.len());
        if more[at + 1..] == fewer[at..] {
            return each(&more[at..=at], change);
        }
        self.carried(list, (more, fewer), grew)
    }

    /// The row of `more` that `fewer` holds within another of its rows, where that is all that
    /// tells them apart.
    fn carried(
        &self,
        list: &List,
        (more, fewer): (&[Value], &[Value]),
        grew: bool,
    ) -> Option<Vec<Change>> {
        (0..more.len()).find_map(|at| {
            let others = more[..at].iter().chain(&more[at + 1..]);
            let mut unlike = others.zip(fewer).filter(|(one, other)| one != other);
            let (one, other) = unlike.next().filter(|_| unlike.next().is_none())?;
            let row = self.sentence(list, &more[at])?;
            let pair = if grew { (other, one) } else { (one, other) };
            let came = if grew {
                Change::Removed(row.clone())
            } else {
                Change::Added(row.clone())
            };
            (self.row(list, pair)? == [came]).then(|| vec![Change::Moved(row)])
        })
    }

    /// What tells the row `now` from the row `was`.
    fn row(&self, list: &List, (was, now): (&Value, &Value)) -> Option<Vec<Change>> {
        let sentences = (self.sentence(list, was)?, self.sentence(list, now)?);
        let (said, shape, held_was) = self.reads(list, was)?;
        let (said_now, _, held_now) = self.reads(list, now)?;
        let reworded = (sentences.0 != sentences.1)
            .then(|| Change::Reworded(sentences.0.clone(), sentences.1.clone()));
        if said.word != said_now.word {
            return Some(reworded.into_iter().collect());
        }
        let them = match list.of {
            Of::Rows(Rows::Headings) => self.about_someone(now),
            _ => list.them,
        };
        let row = sentences.1;
        let mut found: Vec<Change> = Vec::new();
        let shape = schema::non_null(self.root, shape);
        if let SchemaKind::Array(items) = schema::kind(self.root, shape) {
            let branches = List {
                rows: schema::resolve(self.root, items),
                of: Of::Branches(said.word),
                them,
            };
            return self.list(&branches, (rows_in(held_was)?, rows_in(held_now)?));
        }
        for (name, field) in schema::properties(shape) {
            let part = |held: &Value| held.get(name.as_str()).cloned().unwrap_or(Value::Null);
            let (was, now) = (part(held_was), part(held_now));
            if was == now {
                continue;
            }
            let (rows, title) = match held(self.root, field) {
                Held::Steps(rows) => (Some(rows), row::list_heading(said.word, name)),
                Held::Else(rows) => (Some(rows), Some("if not")),
                _ => (None, None),
            };
            let steps = rows.and_then(|rows| {
                let steps = List {
                    rows,
                    of: Of::Rows(Rows::Steps),
                    them,
                };
                self.list(&steps, (rows_in(&was)?, rows_in(&now)?))
            });
            match steps.filter(|told| !told.is_empty()) {
                Some(told) => found.extend(told),
                None if rows.is_none() && reworded.is_some() => {}
                None => {
                    let title = title.map_or_else(|| schema::label(name, field), str::to_owned);
                    found.push(Change::Within(row.clone(), title));
                }
            }
        }
        Some(reworded.into_iter().chain(found).collect())
    }

    /// How a row of `list` reads, the shape of what it holds, and what it holds.
    fn reads<'v>(
        &'v self,
        list: &List<'v>,
        row: &'v Value,
    ) -> Option<(Said, &'v Value, &'v Value)> {
        let kind = match list.of {
            Of::Branches(of) => return Some((*row::branch_said(of)?, list.rows, row)),
            Of::Rows(kind) => kind,
        };
        let (word, body) = keyed(row)?;
        let shape = shape_of(self.root, list.rows, word)?;
        let said = match kind {
            Rows::Steps => row::step_said(word)?,
            Rows::Lasting => row::row_said(word)?,
            Rows::Headings => {
                let said = row::heading_said(word)?;
                let reads = self.owner.heading_reads(word).unwrap_or(said.reads);
                return Some((Said { reads, ..*said }, shape, body));
            }
        };
        Some((*said, shape, body))
    }

    fn sentence(&self, list: &List, row: &Value) -> Option<String> {
        let (said, shape, body) = self.reads(list, row)?;
        let laid = row::lay_in(
            self.project,
            self.root,
            &said,
            (shape, body),
            Known {
                them: list.them,
                ..Known::BOTH
            },
        );
        Some(laid.words())
    }

    fn about_someone(&self, heading: &Value) -> bool {
        let answers = self.owner.answers(self.project, heading);
        answers.is_none_or(|answers| answers.about_someone)
    }
}

/// Topics, each by its name with the lines it holds.
type Topics<'v> = Vec<(&'v String, &'v Value)>;

/// The topics `held` holds: none where it is not there.
fn topics_in(held: &Value) -> Option<Topics<'_>> {
    match held {
        Value::Null => Some(Vec::new()),
        held => Some(held.as_object()?.iter().collect()),
    }
}

/// The rows `list` holds: none where it is not there.
fn rows_in(list: &Value) -> Option<&[Value]> {
    match list {
        Value::Null => Some(&[]),
        list => list.as_array().map(Vec::as_slice),
    }
}

/// The row that stands elsewhere in `now` than in `was`, where the rows are the same and one
/// was moved.
fn moved<'v>(was: &'v [Value], now: &'v [Value]) -> Option<&'v Value> {
    let unlike = |at: &usize| was[*at] != now[*at];
    let from = (0..was.len()).find(unlike)?;
    let to = (0..was.len()).rfind(unlike)?;
    if was[from] == now[to] && was[from + 1..=to] == now[from..to] {
        Some(&was[from])
    } else if was[to] == now[from] && was[from..to] == now[from + 1..=to] {
        Some(&was[to])
    } else {
        None
    }
}
