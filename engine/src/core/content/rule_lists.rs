//! The game's rules held by row. An act on them changes a few rows of lists that may be long, so a
//! row that stays is one and the same in the rules before and after, with all that was worked out of
//! it, and what follows from an act is worked out of the rows that changed.

use std::io;
use std::sync::{Arc, OnceLock};

use imbl::{OrdMap, Vector};
use serde::Deserialize;
use serde_json::Value;

use super::files::RULES_FILE;
use super::identity::Heads;
use super::layers::LayerFile;
use super::locate::JsonIndex;
use super::report::{ContentProblem, ErrorPlace, LoadError};

/// The rules as their file keeps them: a copy costs nothing, and a change what it touches.
#[derive(Clone, Default)]
pub struct RuleLists {
    lists: Vec<(String, RuleList)>,
    /// Whether their file is there and holds lists by name.
    reads: bool,
    /// The text they were read of, which places what is in them: none where it is laid out as the
    /// game does it, as it is again once they were changed.
    text: Option<Arc<JsonIndex>>,
    errors: Vec<LoadError>,
}

#[derive(Clone)]
enum RuleList {
    Rows(RuleRows),
    /// What stands there in place of a list.
    Other(Value),
}

/// The rows of one list, in its order.
#[derive(Clone, Default)]
pub struct RuleRows {
    rows: Vector<Arc<RuleRow>>,
    /// Those of a word of their own by it, and the first of any that share one.
    by_word: OrdMap<Arc<str>, Arc<RuleRow>>,
}

/// A row as its list states it.
pub struct RuleRow {
    fields: Value,
    word: Arc<str>,
    id: Option<String>,
    /// How many lines it takes in its file.
    lines: usize,
    /// The row as the game writes it, once it was read whole: none where that is this very one.
    arranged: OnceLock<Option<Arc<RuleRow>>>,
}

/// Only what a row goes by, all else it holds read past.
#[derive(Default, Deserialize)]
struct NamedRow {
    #[serde(default)]
    word: String,
    #[serde(default)]
    id: Option<String>,
}

impl RuleLists {
    /// The rules that reading their file gave: no lists where that isn't there.
    pub fn read(file: io::Result<Vec<u8>>) -> RuleLists {
        // Rules that state a key twice are refused, yet what names their rows finds them still.
        let stated = |bytes: &Vec<u8>| serde_json::from_slice::<Value>(bytes).ok();
        let stated = file.as_ref().ok().and_then(stated);
        let bytes = file.as_ref().ok().cloned();
        let layer = LayerFile::of_bytes(RULES_FILE, file, Heads::default());
        let mut errors = layer.errors;
        let lists = match layer.own.or(stated) {
            Some(Value::Object(lists)) => Some(lists),
            Some(_) if errors.is_empty() => {
                let problem =
                    ContentProblem::new("wrong type", "no object", "the game's tables by name");
                let at = layer.index.as_ref().and_then(|index| index.position(""));
                errors.push(error_at(at, "", problem));
                None
            }
            _ => None,
        };
        let reads = lists.is_some();
        let lists = lists.unwrap_or_default().into_iter();
        let lists = lists.map(|(table, list)| (table, RuleList::of(list)));
        let mut rules = RuleLists {
            lists: lists.collect(),
            reads,
            text: layer.index,
            errors,
        };
        if rules.errors.is_empty() && bytes.is_some_and(|bytes| bytes == rules.to_bytes()) {
            rules.text = None;
        }
        rules
    }

    /// The rows of `table`: none where the rules hold no list of them.
    pub fn rows(&self, table: &str) -> Option<&RuleRows> {
        match self.list(table)? {
            RuleList::Rows(rows) => Some(rows),
            RuleList::Other(_) => None,
        }
    }

    /// The row of `table` that goes by `word`.
    pub fn row(&self, table: &str, word: &str) -> Option<&Arc<RuleRow>> {
        self.rows(table)?.by_word.get(word)
    }

    /// Has `change` change the rows of `table`, a list of none where the rules hold none: nothing
    /// where it gives none, or where something else stands in place of the list.
    pub fn change(
        &mut self,
        table: &str,
        change: impl FnOnce(&mut RuleRows) -> Option<()>,
    ) -> Option<()> {
        if !self.reads {
            return None;
        }
        let mut rows = match self.list(table) {
            Some(RuleList::Rows(rows)) => rows.clone(),
            Some(RuleList::Other(_)) => return None,
            None => RuleRows::default(),
        };
        change(&mut rows)?;
        self.put(table, rows);
        Some(())
    }

    /// Has the row at `index` of `table` state `fields`.
    pub fn restate(&mut self, table: &str, index: usize, fields: Value) -> Option<()> {
        self.change(table, |rows| rows.replace(index, RuleRow::new(fields)))
    }

    /// These rules with each row as `arranged` gives it, and the lists in the order of `tables`, one
    /// of no rows left out: those of any other name come last.
    pub(super) fn arranged<'t>(
        &self,
        tables: impl Iterator<Item = &'t str>,
        arranged: impl Fn(&str, &Arc<RuleRow>) -> Arc<RuleRow>,
    ) -> RuleLists {
        let mut left = self.lists.clone();
        let mut lists = Vec::with_capacity(left.len());
        for table in tables {
            let Some(at) = left.iter().position(|(known, _)| known == table) else {
                continue;
            };
            let (table, mut list) = left.remove(at);
            if let RuleList::Rows(rows) = &mut list {
                rows.each_as(|row| arranged(&table, row));
                if rows.rows.is_empty() {
                    continue;
                }
            }
            lists.push((table, list));
        }
        lists.extend(left);
        RuleLists {
            lists,
            reads: self.reads,
            text: None,
            errors: Vec::new(),
        }
    }

    pub(super) fn tables(&self) -> impl Iterator<Item = &str> {
        self.lists.iter().map(|(table, _)| table.as_str())
    }

    /// Whether their file is there and holds lists by name.
    pub fn reads(&self) -> bool {
        self.reads
    }

    /// Whether something else stands in place of the list of `table`.
    pub(super) fn holds_no_list_of(&self, table: &str) -> bool {
        matches!(self.list(table), Some(RuleList::Other(_)))
    }

    /// What is wrong with their file as JSON.
    pub(super) fn errors(&self) -> &[LoadError] {
        &self.errors
    }

    /// What places what is in them: nothing where their file isn't there.
    pub(super) fn index(self: &Arc<Self>) -> Option<Arc<JsonIndex>> {
        let laid_out = || {
            self.reads
                .then(|| Arc::new(JsonIndex::of_rules(self.clone())))
        };
        self.text.clone().or_else(laid_out)
    }

    /// Whether their file is written as the game lays it out.
    pub fn laid_out(&self) -> bool {
        self.reads && self.text.is_none()
    }

    /// Whether they state the very same as `other`, in the same order.
    pub fn alike(&self, other: &RuleLists) -> bool {
        let alike = |one: &RuleList, other: &RuleList| match (one, other) {
            (RuleList::Rows(one), RuleList::Rows(other)) => one.alike(other),
            (RuleList::Other(one), RuleList::Other(other)) => states_alike(one, other),
            _ => false,
        };
        let mut lists = self.lists.iter().zip(&other.lists);
        self.lists.len() == other.lists.len()
            && self.reads
            && other.reads
            && lists.all(|((table, one), (named, other))| table == named && alike(one, other))
    }

    /// Their file as the game lays it out.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = serde_json::to_vec_pretty(&self.to_json()).unwrap_or_default();
        bytes.push(b'\n');
        bytes
    }

    /// Their file, as JSON.
    pub fn to_json(&self) -> Value {
        let lists = self.lists.iter().map(|(table, list)| {
            let list = match list {
                RuleList::Rows(rows) => rows.to_json(),
                RuleList::Other(other) => other.clone(),
            };
            (table.clone(), list)
        });
        Value::Object(lists.collect())
    }

    /// The line and column of what is at `pointer`, or of the nearest around it.
    pub(super) fn position(&self, pointer: &str) -> Option<(usize, usize)> {
        if let Some(text) = &self.text {
            return text.position(pointer);
        }
        let mut steps = pointer.splitn(4, '/').skip(1);
        let Some(table) = steps.next() else {
            return Some((1, 1));
        };
        let Some(at) = self.lists.iter().position(|(known, _)| known == table) else {
            return Some((1, 1));
        };
        let before: usize = self.lists[..at].iter().map(|(_, list)| list.lines()).sum();
        let line = 2 + before;
        let of_list = (line, LISTS_AT + table.len() + "\"\": ".len());
        let RuleList::Rows(rows) = &self.lists[at].1 else {
            return Some(of_list);
        };
        let index = steps.next().and_then(|step| step.parse::<usize>().ok());
        let Some((index, row)) = index.and_then(|index| Some((index, rows.rows.get(index)?)))
        else {
            return Some(of_list);
        };
        let before: usize = rows.iter().take(index).map(|row| row.lines).sum();
        let within = steps.next().map(|rest| format!("/{rest}"));
        let text = serde_json::to_string_pretty(&row.fields).ok()?;
        let (down, column) = JsonIndex::of(&text).position(&within.unwrap_or_default())?;
        Some((line + 1 + before + down - 1, ROWS_AT - 1 + column))
    }

    /// What is wrong at `pointer` in them.
    pub(super) fn error(&self, pointer: &str, problem: ContentProblem) -> LoadError {
        error_at(self.position(pointer), pointer, problem)
    }

    fn list(&self, table: &str) -> Option<&RuleList> {
        let mut lists = self.lists.iter();
        lists
            .find(|(known, _)| known == table)
            .map(|(_, list)| list)
    }

    fn put(&mut self, table: &str, rows: RuleRows) {
        self.text = None;
        self.errors.clear();
        let known = self.lists.iter_mut().find(|(known, _)| known == table);
        match known {
            Some((_, list)) => *list = RuleList::Rows(rows),
            None => self.lists.push((table.to_owned(), RuleList::Rows(rows))),
        }
    }
}

/// The columns that the lists and the rows of each begin at in a file the game lays out.
const LISTS_AT: usize = 3;
const ROWS_AT: usize = 5;

impl RuleList {
    fn of(list: Value) -> RuleList {
        match list {
            Value::Array(rows) => RuleList::Rows(rows.into_iter().map(RuleRow::new).collect()),
            other => RuleList::Other(other),
        }
    }

    fn lines(&self) -> usize {
        match self {
            RuleList::Rows(rows) if rows.rows.is_empty() => 1,
            RuleList::Rows(rows) => 2 + rows.iter().map(|row| row.lines).sum::<usize>(),
            RuleList::Other(other) => lines_of(other),
        }
    }
}

impl RuleRows {
    pub fn iter(&self) -> impl Iterator<Item = &Arc<RuleRow>> {
        self.rows.iter()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&Arc<RuleRow>> {
        self.rows.get(index)
    }

    /// The place of the row that goes by `word`.
    pub fn index_of(&self, word: &str) -> Option<usize> {
        let row = self.by_word.get(word)?;
        self.rows.iter().position(|known| Arc::ptr_eq(known, row))
    }

    /// The rows of `list` as JSON states them: none where it is no list.
    pub fn of_json(list: Value) -> Option<RuleRows> {
        match RuleList::of(list) {
            RuleList::Rows(rows) => Some(rows),
            RuleList::Other(_) => None,
        }
    }

    pub fn to_json(&self) -> Value {
        self.iter().map(|row| row.fields.clone()).collect()
    }

    pub fn push(&mut self, row: Arc<RuleRow>) {
        self.insert(self.rows.len(), row);
    }

    /// Puts `row` at `index`, before what is there.
    pub fn insert(&mut self, index: usize, row: Arc<RuleRow>) {
        let shares_word = self.by_word.contains_key(&row.word);
        self.rows.insert(index, row.clone());
        if shares_word {
            self.find_first(&row.word);
        } else {
            self.by_word.insert(row.word.clone(), row);
        }
    }

    pub fn remove(&mut self, index: usize) -> Option<Arc<RuleRow>> {
        if index >= self.rows.len() {
            return None;
        }
        let row = self.rows.remove(index);
        self.find_first(&row.word);
        Some(row)
    }

    /// Puts `row` in the place of the one at `index`.
    pub fn replace(&mut self, index: usize, row: Arc<RuleRow>) -> Option<()> {
        self.remove(index)?;
        self.insert(index, row);
        Some(())
    }

    /// How many rows of these `other`, made of these since, begins with, and how many it then ends
    /// with.
    pub(super) fn stand_around(&self, other: &RuleRows) -> (usize, usize) {
        let same = |(one, other): &(&Arc<RuleRow>, &Arc<RuleRow>)| one.stands_as(other);
        if self.rows.ptr_eq(&other.rows) {
            return (self.rows.len(), 0);
        }
        let first = self.iter().zip(other.iter()).take_while(same).count();
        let most = self.len().min(other.len()) - first;
        let ends = self.rows.iter().rev().zip(other.rows.iter().rev());
        (first, ends.take(most).take_while(same).count())
    }

    fn each_as(&mut self, now: impl Fn(&Arc<RuleRow>) -> Arc<RuleRow>) {
        let otherwise = |(at, row): (usize, &Arc<RuleRow>)| {
            let now = now(row);
            (!Arc::ptr_eq(row, &now)).then_some((at, now))
        };
        let changed: Vec<_> = self.rows.iter().enumerate().filter_map(otherwise).collect();
        for (at, row) in changed {
            self.replace(at, row);
        }
    }

    fn alike(&self, other: &RuleRows) -> bool {
        let mut rows = self.iter().zip(other.iter());
        self.len() == other.len()
            && rows.all(|(one, other)| {
                Arc::ptr_eq(one, other) || states_alike(&one.fields, &other.fields)
            })
    }

    fn find_first(&mut self, word: &Arc<str>) {
        let first = self.rows.iter().find(|row| row.word == *word).cloned();
        match first {
            Some(row) => self.by_word.insert(word.clone(), row),
            None => self.by_word.remove(word),
        };
    }
}

impl FromIterator<Arc<RuleRow>> for RuleRows {
    fn from_iter<Rows: IntoIterator<Item = Arc<RuleRow>>>(rows: Rows) -> RuleRows {
        let rows: Vector<Arc<RuleRow>> = rows.into_iter().collect();
        let mut by_word = OrdMap::new();
        for row in &rows {
            by_word
                .entry(row.word.clone())
                .or_insert_with(|| row.clone());
        }
        RuleRows { rows, by_word }
    }
}

impl RuleRow {
    /// The row that states `fields`.
    pub fn new(fields: Value) -> Arc<RuleRow> {
        let NamedRow { word, id } = NamedRow::deserialize(&fields).unwrap_or_default();
        Arc::new(RuleRow {
            lines: lines_of(&fields),
            fields,
            word: word.into(),
            id,
            arranged: OnceLock::new(),
        })
    }

    pub fn fields(&self) -> &Value {
        &self.fields
    }

    /// The word it goes by: an empty one where it states none.
    pub fn word(&self) -> &str {
        &self.word
    }

    /// Its identity, where it states one.
    pub(super) fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// The row as `arrange` lays it out, itself where that is how it is: asked once, and again only
    /// where `arrange` gave none.
    pub(super) fn arranged(
        self: &Arc<Self>,
        arrange: impl FnOnce(&Value) -> Option<Value>,
    ) -> Arc<RuleRow> {
        let known = self.arranged.get().cloned().or_else(|| {
            let arranged = arrange(&self.fields)?;
            let otherwise = !states_alike(&arranged, &self.fields);
            let arranged = otherwise.then(|| {
                let arranged = RuleRow::new(arranged);
                let _ = arranged.arranged.set(None);
                arranged
            });
            Some(self.arranged.get_or_init(|| arranged).clone())
        });
        known.flatten().unwrap_or_else(|| self.clone())
    }

    /// Whether `now` is this very row, or it as the game writes it.
    fn stands_as(self: &Arc<Self>, now: &Arc<RuleRow>) -> bool {
        let arranged = self.arranged.get().and_then(Option::as_ref);
        Arc::ptr_eq(self, now) || arranged.is_some_and(|arranged| Arc::ptr_eq(arranged, now))
    }

    /// How much text it takes in its file, at least.
    pub(super) fn size(&self) -> usize {
        size_of_text(&self.fields)
    }
}

fn error_at(at: Option<(usize, usize)>, pointer: &str, problem: ContentProblem) -> LoadError {
    let at = at.map_or(ErrorPlace::WholeFile, |(line, column)| ErrorPlace::Json {
        line,
        column,
        pointer: pointer.to_owned(),
    });
    LoadError {
        file: RULES_FILE.to_owned(),
        at,
        problem,
    }
}

/// Whether two values are written alike, their keys in the same order.
fn states_alike(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::Object(one), Value::Object(other)) => {
            let mut fields = one.iter().zip(other);
            one.len() == other.len()
                && fields
                    .all(|((key, one), (named, other))| key == named && states_alike(one, other))
        }
        (Value::Array(one), Value::Array(other)) => {
            let mut values = one.iter().zip(other);
            one.len() == other.len() && values.all(|(one, other)| states_alike(one, other))
        }
        _ => one == other,
    }
}

/// How many lines `value` takes as the game lays it out.
fn lines_of(value: &Value) -> usize {
    let held: Option<usize> = match value {
        Value::Object(fields) if !fields.is_empty() => Some(fields.values().map(lines_of).sum()),
        Value::Array(values) if !values.is_empty() => Some(values.iter().map(lines_of).sum()),
        _ => None,
    };
    held.map_or(1, |held| held + 2)
}

fn size_of_text(value: &Value) -> usize {
    match value {
        Value::Object(fields) => {
            let fields = fields.iter();
            2 + fields
                .map(|(key, value)| key.len() + 4 + size_of_text(value))
                .sum::<usize>()
        }
        Value::Array(values) => {
            2 + values
                .iter()
                .map(|one| 1 + size_of_text(one))
                .sum::<usize>()
        }
        Value::String(text) => 2 + text.len(),
        Value::Null | Value::Bool(_) => 4,
        Value::Number(_) => 1,
    }
}
