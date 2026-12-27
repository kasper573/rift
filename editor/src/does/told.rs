//! What an edit changed in what a thing does, each node and row told as its page says it.

use std::collections::BTreeMap;

use engine::core::content::{ContentFile, SchemaMark, table_of};
use engine::core::script::{
    Dot, RoutineDef, RoutineUse, RunnerKind, Script, ScriptNode, Vocabulary, WrittenNode, dot_at,
    written_nodes,
};
use engine::{field, field_name};
use serde_json::Value;
use ui::words;

use super::{are_lasting, is_script, keyed, kinds_in, lasting_said, row, shape_of};
use crate::forms;
use crate::project::Project;
use crate::schema;

/// The changes that make `now` of `was`, the script of a thing, its rows that last or the routines
/// it shares, `shape` being what the type `root` describes says they hold and `path` the thing they
/// are of: none where they are none of those, or where too much of them changed to tell one by one.
pub(crate) fn rows_told(
    project: &Project,
    (path, root): (&str, &Value),
    shape: &Value,
    (was, now): (&Value, &Value),
) -> Option<Vec<String>> {
    let owner = table_of(path).and_then(RunnerKind::named);
    let telling = Telling {
        project,
        root,
        owner,
    };
    let changes = if is_script(root, shape) {
        telling.script(shape, (was, now))?
    } else {
        let rows = schema::item_of(root, shape)?;
        let named = schema::property(rows, field_name!(RoutineUse, routine));
        let lists = (rows_in(was)?, rows_in(now)?);
        if schema::table_of(named) == Some(RoutineDef::TABLE) {
            telling.routines(lists)
        } else if are_lasting(root, rows) {
            telling.lasting(rows, lists)?
        } else {
            return None;
        }
    };
    (!changes.is_empty()).then(|| changes.iter().map(Change::said).collect())
}

/// The word the node at `at` of the file `file` is written with, and its sentence.
pub(crate) fn node_said(project: &Project, file: &str, at: &str) -> Option<(String, String)> {
    let written = project.files.json(file)?;
    let node = WrittenNode::of(written.pointer(at)?)?;
    let root = schema::of_type::<ScriptNode>();
    let shape = shape_of(root, root, node.word)?;
    let owner = table_of(file).and_then(RunnerKind::named);
    let said = row::lay(project, root, node.word, (shape, node.body), owner).words();
    Some((node.word.to_owned(), said))
}

/// A change to one of the nodes or the rows of what a thing does, each as its page says it.
enum Change {
    Added(String),
    Removed(String),
    Moved(String),
    /// What it said, and what it says.
    Reworded(String, String),
    /// A part of it that its sentence leaves out.
    Within(String, String),
    /// Where it leads on to by one of its ways, called so where it has more: nowhere, where that
    /// is none.
    Leads(String, Option<String>, Option<String>),
    /// How many nodes came at once, were taken off, or stand elsewhere on the diagram.
    ManyAdded(usize),
    ManyRemoved(usize),
    Rearranged(usize),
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
            Change::Leads(row, way, to) => {
                let way = way
                    .as_deref()
                    .map_or_else(String::new, |way| format!(" · {way}"));
                match to {
                    Some(to) => format!("{}{way} leads to {}", clip(row), clip(to)),
                    None => format!("{}{way} ends", clip(row)),
                }
            }
            Change::ManyAdded(nodes) => format!("{nodes} nodes added"),
            Change::ManyRemoved(nodes) => format!("{nodes} nodes removed"),
            Change::Rearranged(nodes) => format!("{nodes} nodes moved"),
        }
    }
}

/// Up to how many nodes that come or go at once are told each by its words.
const TOLD_APART: usize = 3;

struct Telling<'a> {
    project: &'a Project,
    root: &'a Value,
    owner: Option<RunnerKind>,
}

/// How the rows of a list read, and what tells one of them from what it was.
struct Rows<'f> {
    said: &'f dyn Fn(&Value) -> Option<String>,
    apart: &'f dyn Fn(&Value, &Value) -> Option<Vec<Change>>,
}

impl Telling<'_> {
    fn script(&self, shape: &Value, (was, now): (&Value, &Value)) -> Option<Vec<Change>> {
        let kinds = kinds_in(self.root, shape);
        let before: Vec<(&str, WrittenNode)> = written_nodes(was).collect();
        let after: Vec<(&str, WrittenNode)> = written_nodes(now).collect();
        let at = |nodes: &[(&str, WrittenNode)], key: &str| {
            let mut nodes = nodes.iter();
            nodes
                .find(|(at, _)| *at == key)
                .map(|(_, node)| node.value.clone())
        };
        let said = |node: &WrittenNode| {
            let shape = shape_of(self.root, kinds, node.word)?;
            let body = (shape, node.body);
            Some(row::lay(self.project, self.root, node.word, body, self.owner).words())
        };
        let only_in = |here: &[(&str, WrittenNode)], elsewhere: &[(&str, WrittenNode)]| {
            let missing = here.iter().filter(|(key, _)| at(elsewhere, key).is_none());
            missing
                .map(|(_, node)| said(node))
                .collect::<Option<Vec<String>>>()
        };
        let mut changes = match only_in(&after, &before)? {
            many if many.len() > TOLD_APART => vec![Change::ManyAdded(many.len())],
            few => few.into_iter().map(Change::Added).collect(),
        };
        match only_in(&before, &after)? {
            many if many.len() > TOLD_APART => changes.push(Change::ManyRemoved(many.len())),
            few => changes.extend(few.into_iter().map(Change::Removed)),
        }
        // The wires to and from a node come and go with it.
        let rewired = changes.is_empty();
        for (key, node) in &after {
            let Some(was) = at(&before, key).filter(|was| was != node.value) else {
                continue;
            };
            let was = WrittenNode::of(&was)?;
            changes.extend(self.node(kinds, (&was, node), &said)?);
            if !rewired {
                continue;
            }
            let (from, to) = (wires(&was), wires(node));
            let led = from
                .keys()
                .chain(to.keys().filter(|at| !from.contains_key(*at)));
            for way in led.filter(|way| from.get(*way) != to.get(*way)) {
                let leads = to
                    .get(way)
                    .and_then(|to| after.iter().find(|(key, _)| key == to));
                let leads = match leads {
                    Some((_, node)) => Some(said(node)?),
                    None => None,
                };
                let called = self.way_called(kinds, node, way);
                changes.push(Change::Leads(said(node)?, called, leads));
            }
        }
        if changes.is_empty() {
            let places = |script: &Value| script.pointer(field!(Script, layout)).cloned();
            let (from, to) = (places(was), places(now));
            let place = |of: &Option<Value>, key: &str| of.as_ref()?.get(key).cloned();
            let moved = after
                .iter()
                .filter(|(key, _)| place(&from, key) != place(&to, key));
            match moved.collect::<Vec<_>>()[..] {
                [] => {}
                [(_, node)] => changes.push(Change::Moved(said(node)?)),
                ref many => changes.push(Change::Rearranged(many.len())),
            }
        }
        Some(changes)
    }

    /// What `now` says otherwise than `was` did, but for where they lead.
    fn node(
        &self,
        kinds: &Value,
        (was, now): (&WrittenNode, &WrittenNode),
        said: &dyn Fn(&WrittenNode) -> Option<String>,
    ) -> Option<Vec<Change>> {
        let sentences = (said(was)?, said(now)?);
        if was.word != now.word {
            return Some(vec![Change::Reworded(sentences.0, sentences.1)]);
        }
        let mut found = Vec::new();
        let reworded = sentences.0 != sentences.1;
        let sentence = sentences.1.clone();
        if reworded {
            found.push(Change::Reworded(sentences.0, sentences.1));
        }
        if was.name() != now.name() {
            found.push(Change::Within(sentence.clone(), "name".to_owned()));
        }
        if was.reads().ne(now.reads()) {
            found.push(Change::Within(sentence.clone(), "what it reads".to_owned()));
        }
        let shape = shape_of(self.root, kinds, now.word)?;
        let lists = ways_listed(now.word);
        if lists.contains(&"") {
            found.extend(self.parts((now.word, ""), shape, (was.body, now.body))?);
            return Some(found);
        }
        for (name, field) in schema::properties(schema::non_null(self.root, shape)) {
            let part = |held: &Value| held.get(name.as_str()).cloned().unwrap_or(Value::Null);
            let (was, now_held) = (part(was.body), part(now.body));
            if was == now_held {
                continue;
            }
            if lists
                .iter()
                .any(|list| list.strip_prefix('/') == Some(name))
            {
                found.extend(self.parts((now.word, name), field, (&was, &now_held))?);
            } else if !reworded {
                found.push(Change::Within(sentence.clone(), schema::label(name, field)));
            }
        }
        Some(found)
    }

    /// What became of the ways on that the field `field` of what is written with `word` lists.
    fn parts(
        &self,
        (word, field): (&str, &str),
        shape: &Value,
        (was, now): (&Value, &Value),
    ) -> Option<Vec<Change>> {
        let item = schema::item_of(self.root, shape)?;
        let said = |part: &Value| {
            let part = (item, part);
            let laid = row::lay_part(self.project, self.root, (word, field), part, self.owner);
            Some(laid.words())
        };
        let apart = |was: &Value, now: &Value| self.apart(item, (was, now), &said);
        let rows = Rows {
            said: &said,
            apart: &apart,
        };
        let bare = |list: &Value| -> Option<Vec<Value>> {
            let ways = rows_in(list)?.iter();
            Some(ways.map(|way| self.without_wires(item, way)).collect())
        };
        rows.changes((&bare(was)?, &bare(now)?))
    }

    fn lasting(&self, rows: &Value, lists: (&[Value], &[Value])) -> Option<Vec<Change>> {
        let said = |row: &Value| lasting_said(self.project, self.root, rows, row, self.owner);
        let apart = |was: &Value, now: &Value| {
            let ((word, before), (same, after)) = (keyed(was)?, keyed(now)?);
            if word != same {
                return Some(vec![Change::Reworded(said(was)?, said(now)?)]);
            }
            let shape = shape_of(self.root, rows, word)?;
            let whole = |_: &Value| said(now);
            if said(was) != said(now) {
                return Some(vec![Change::Reworded(said(was)?, said(now)?)]);
            }
            self.apart(shape, (before, after), &whole)
        };
        let rows = Rows {
            said: &said,
            apart: &apart,
        };
        rows.changes(lists)
    }

    /// What tells `now` from `was`, both of the shape `shape`: how it reads, or the fields its
    /// sentence leaves out.
    fn apart(
        &self,
        shape: &Value,
        (was, now): (&Value, &Value),
        said: &dyn Fn(&Value) -> Option<String>,
    ) -> Option<Vec<Change>> {
        let (before, after) = (said(was)?, said(now)?);
        if before != after {
            return Some(vec![Change::Reworded(before, after)]);
        }
        let fields = schema::properties(schema::settle(self.root, shape, now));
        let unlike = fields
            .into_iter()
            .filter(|(name, _)| was.get(name) != now.get(name));
        let within = |(name, field): (&String, &Value)| {
            Change::Within(after.clone(), schema::label(name, field))
        };
        Some(unlike.map(within).collect())
    }

    /// `way`, of the shape `shape`, without where it leads and how that is drawn.
    fn without_wires(&self, shape: &Value, way: &Value) -> Value {
        let mut bare = way.clone();
        if let Some(fields) = bare.as_object_mut() {
            let shape = schema::non_null(self.root, shape);
            fields.retain(|name, _| !SchemaMark::Wire.is_on(schema::property(shape, name)));
        }
        bare
    }

    /// What the way on that `node` states at `way` is called, where it has more than one.
    fn way_called(&self, kinds: &Value, node: &WrittenNode, way: &str) -> Option<String> {
        let mut dots = node.dots().map(|dot| (dot_at(dot), dot));
        if let Some((_, dot)) = dots.find(|(at, _)| at == way) {
            let dots = Vocabulary::get().step_names().any(|step| step == node.word);
            let dots = dots.then(|| Vocabulary::get().step_dots(node.word).len());
            return dots.filter(|dots| *dots > 1).map(|_| dot.replace('_', " "));
        }
        let (at, _) = way.rsplit_once('/')?;
        let part = node.value.pointer(at)?;
        let (list, _) = at.rsplit_once('/')?;
        let body = shape_of(self.root, kinds, node.word)?;
        let field = list.rsplit('/').next().filter(|field| *field != node.word);
        let listed = match field {
            Some(field) => schema::property(schema::non_null(self.root, body), field),
            None => body,
        };
        let item = schema::item_of(self.root, listed)?;
        let of = (node.word, field.unwrap_or_default());
        Some(row::lay_part(self.project, self.root, of, (item, part), self.owner).words())
    }

    /// The routines a thing came to share and those it no longer does.
    fn routines(&self, (was, now): (&[Value], &[Value])) -> Vec<Change> {
        let shared = |rows: &[Value], elsewhere: &[Value]| -> Vec<String> {
            let named = |row: &Value| {
                let named = row.get(field_name!(RoutineUse, routine));
                named.and_then(Value::as_str).map(str::to_owned)
            };
            let others: Vec<_> = elsewhere.iter().filter_map(named).collect();
            let only_here = rows.iter().filter_map(named);
            only_here
                .filter(|path| !others.contains(path))
                .map(|path| forms::name_in(self.project, RoutineDef::TABLE, &path))
                .collect()
        };
        match (shared(was, now), shared(now, was)) {
            (gone, came) if gone.len() == 1 && came.len() == 1 => {
                vec![Change::Reworded(gone.concat(), came.concat())]
            }
            (gone, came) => {
                let gone = gone.into_iter().map(Change::Removed);
                gone.chain(came.into_iter().map(Change::Added)).collect()
            }
        }
    }
}

impl Rows<'_> {
    fn changes(&self, (was, now): (&[Value], &[Value])) -> Option<Vec<Change>> {
        let each = |rows: &[Value], change: fn(String) -> Change| {
            let said = rows.iter().map(|row| (self.said)(row).map(change));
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
            let told = unlike.map(|(was, now)| (self.apart)(was, now));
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
        (more[at + 1..] == fewer[at..]).then(|| each(&more[at..=at], change))?
    }
}

/// Where the lists stand whose entries each lead on from what is written with `word`, as pointers
/// from what it holds.
fn ways_listed(word: &str) -> Vec<&'static str> {
    let known = Vocabulary::get();
    if !known.step_names().any(|step| step == word) {
        return Vec::new();
    }
    let dots = known.step_dots(word).iter();
    dots.filter_map(|dot| match dot {
        Dot::Each(list) => Some(*list),
        Dot::Always(_) | Dot::Sometimes(_) => None,
    })
    .collect()
}

/// Each way on `node` states, by where it does, with the node it leads to.
fn wires(node: &WrittenNode) -> BTreeMap<String, String> {
    let leads = node.leads().into_iter();
    leads.map(|(at, to)| (at, to.to_owned())).collect()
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
