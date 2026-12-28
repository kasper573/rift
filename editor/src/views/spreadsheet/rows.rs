//! The rows of a table: read from the files that hold them, and filtered and sorted as it is shown.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use engine::core::content::{ContentFolder, RULES_FILE, RuleRow, fields_file, row_pointer};
use engine::core::script::RunnerKind;
use serde_json::Value;

use super::columns::{
    ColumnSource, SpreadsheetColumn, columns_of, first_columns, formula_column, formula_id,
};
use super::formula::Formula;
use crate::app::Editor;
use crate::does::{counted, is_script};
use crate::forms;
use crate::names;
use crate::project::{Project, ProjectFiles};
use crate::rules;
use crate::schema;
use crate::user::{FilterTest, TableFilter, TableView};

/// Where a table's rows come from.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SheetRows {
    /// Every file of the kind, a row each.
    Files,
    /// Every row of a table of the game's rules.
    Rules,
}

impl SheetRows {
    pub fn of(table: &str) -> SheetRows {
        if rules::lists(table) {
            SheetRows::Rules
        } else {
            SheetRows::Files
        }
    }
}

/// A row as its table reads it: a file of the kind, or an entry of the rules, at `pointer`.
#[derive(Clone)]
pub struct SpreadsheetRow {
    /// The path of the thing it is.
    pub key: String,
    pub file: String,
    pub pointer: String,
    pub name: String,
    /// What tells it from the other rows of its name.
    pub apart: Option<String>,
    pub value: Arc<Value>,
    /// What its file states itself, for one laid over others.
    own: Option<Arc<Value>>,
    /// How many files name it.
    pub used: usize,
}

impl SpreadsheetRow {
    /// Its name, and what tells it from the other rows of that name.
    pub fn called(&self) -> String {
        match &self.apart {
            Some(apart) => format!("{} · {apart}", self.name),
            None => self.name.clone(),
        }
    }

    /// Whether what stands at `path` comes from something under the row's thing.
    pub(super) fn inherits(&self, path: &[String]) -> bool {
        self.own.as_ref().is_some_and(|own| {
            let mut at: &Value = own;
            for step in path {
                match at.get(step) {
                    Some(held) => at = held,
                    None => return at.is_object(),
                }
            }
            false
        })
    }
}

/// What a table shows, worked out again only once what it is worked out from changes.
#[derive(Default)]
pub(super) struct SheetBuilt {
    rows: Option<RowsBuilt>,
    /// The columns, and the files they are of: an item has one for each body.
    columns: Option<(ProjectFiles, Arc<Vec<SpreadsheetColumn>>)>,
    shown: Option<ShownBuilt>,
    /// The columns it opened with: they stay as its things are edited, so none comes or goes under
    /// the pointer.
    opened: Option<Vec<String>>,
}

struct RowsBuilt {
    files: ProjectFiles,
    generation: u64,
    rows: Arc<Vec<SpreadsheetRow>>,
    by_file: HashMap<String, usize>,
}

struct ShownBuilt {
    all: Arc<Vec<SpreadsheetRow>>,
    view: TableView,
    shown: Arc<Vec<SpreadsheetRow>>,
}

/// A table as it is shown now.
#[derive(Clone)]
pub struct SheetShown {
    pub rows: Arc<Vec<SpreadsheetRow>>,
    pub columns: Arc<Vec<SpreadsheetColumn>>,
    pub view: TableView,
    /// How many rows there are in all.
    pub total: usize,
}

impl SheetShown {
    /// The columns shown, in their order.
    pub fn picked(&self) -> Vec<SpreadsheetColumn> {
        let find = |id: &String| self.columns.iter().find(|column| column.id == *id);
        self.view.columns.iter().filter_map(find).cloned().collect()
    }
}

/// The table of the kind `table` as filtered and sorted by its view.
pub fn sheet_of(editor: &mut Editor, table: &str) -> Option<SheetShown> {
    let all = rows_cached(editor, table)?;
    let mut view = view_of(editor, table);
    let project = editor.project.as_ref()?;
    let built = &mut editor.views.spreadsheet.view_or_default(table).built;
    let known = built.columns.take();
    let known = known.filter(|(files, _)| files.revision() == project.files.revision());
    let (_, plain) = built.columns.insert(known.unwrap_or_else(|| {
        let columns = columns_of(project, &all, table);
        (project.files.clone(), Arc::new(columns))
    }));
    let formulas = view.formulas.iter().filter(|text| {
        let id = formula_id(text);
        !plain.iter().any(|column| column.id == id)
    });
    let worked: Vec<SpreadsheetColumn> = formulas
        .filter_map(|text| Formula::read(text, plain).ok().map(formula_column))
        .collect();
    let columns = if worked.is_empty() {
        plain.clone()
    } else {
        Arc::new(plain.iter().cloned().chain(worked).collect())
    };
    if view.columns.is_empty() {
        let opened = &mut built.opened;
        view.columns = opened
            .get_or_insert_with(|| first_columns(table, &columns, &all))
            .clone();
    }
    let total = all.len();
    if let Some(shown) = &built.shown
        && Arc::ptr_eq(&shown.all, &all)
        && shown.view == view
    {
        let rows = shown.shown.clone();
        return Some(SheetShown {
            rows,
            columns,
            view,
            total,
        });
    }
    let sheet = Sheet {
        project,
        table,
        root: project.shapes.shape_of(table),
        columns: &columns,
    };
    let passes = |row: &&SpreadsheetRow| {
        let mut filters = view.filters.iter();
        filters.all(|filter| sheet.passes(row, filter))
    };
    let mut rows: Vec<SpreadsheetRow> = all.iter().filter(passes).cloned().collect();
    if let Some(by) = &view.sorted_by {
        let column = columns.iter().find(|column| column.id == *by);
        sheet.sort(&mut rows, column, view.descending);
    }
    let rows = Arc::new(rows);
    built.shown = Some(ShownBuilt {
        all,
        view: view.clone(),
        shown: rows.clone(),
    });
    Some(SheetShown {
        rows,
        columns,
        view,
        total,
    })
}

/// Whether `text` is among those `wanted` lists.
fn one_of(wanted: &str, text: &str) -> bool {
    let mut among = wanted.split(',').map(str::trim);
    among.any(|one| one.eq_ignore_ascii_case(text))
}

/// How the table of `table` is shown, as it was left.
pub(super) fn view_of(editor: &Editor, table: &str) -> TableView {
    editor
        .remembered()
        .and_then(|game| game.tables.get(table).cloned())
        .unwrap_or_default()
}

pub(super) fn save_view(editor: &mut Editor, table: &str, view: TableView) {
    editor.remember(|game| {
        game.tables.insert(table.to_owned(), view);
    });
}

fn rows_of(project: &Project, table: &str) -> Vec<SpreadsheetRow> {
    match SheetRows::of(table) {
        SheetRows::Files => {
            let paths = project.files.paths_of(table).into_iter();
            let rows = paths.filter_map(|path| file_row(project, path));
            let mut rows: Vec<SpreadsheetRow> = rows.collect();
            rows.sort_by_cached_key(|row| (row.name.to_lowercase(), row.key.clone()));
            rows
        }
        SheetRows::Rules => {
            let reader = project.reader();
            let Some(words) = reader.scope().files_named(table) else {
                return Vec::new();
            };
            let rules = project.files.rules();
            let Some(rows) = rules.rows(table) else {
                return Vec::new();
            };
            let row = |(index, row): (usize, &Arc<RuleRow>)| {
                let pointer = row_pointer(table, index);
                let value = row.fields();
                let word = words.row_listed(RULES_FILE, index)?;
                let key = rules::path_of(table, word);
                Some(SpreadsheetRow {
                    name: rules::name_of(project, table, word),
                    apart: None,
                    file: RULES_FILE.to_owned(),
                    pointer,
                    value: Arc::new(value.clone()),
                    own: None,
                    used: project.uses_of(&key),
                    key,
                })
            };
            rows.iter().enumerate().map_while(row).collect()
        }
    }
}

fn file_row(project: &Project, path: String) -> Option<SpreadsheetRow> {
    let value = project.laid_json(&path)?;
    Some(SpreadsheetRow {
        value,
        own: project.files.json(&fields_file(&path)),
        name: forms::name_of_thing(project, &path),
        apart: None,
        used: project.uses_of(&path),
        file: path.clone(),
        pointer: String::new(),
        key: path,
    })
}

/// The rows of `table` as the files stand: read again only from the files that changed since they
/// were last read, while the folder holds the same paths and nothing under a thing changed.
fn rows_cached(editor: &mut Editor, table: &str) -> Option<Arc<Vec<SpreadsheetRow>>> {
    let project = editor.project.as_ref()?;
    let built = &mut editor.views.spreadsheet.view_or_default(table).built.rows;
    let (files, generation) = (&project.files, project.generation);
    let kept = built.take();
    let again = match kept {
        Some(kept)
            if kept.files.revision() == files.revision() && kept.generation == generation =>
        {
            kept
        }
        Some(kept) if kept.files.paths_revision() == files.paths_revision() => {
            rows_again(project, table, kept)
        }
        _ => RowsBuilt::of(project, table),
    };
    let rows = again.rows.clone();
    *built = Some(again);
    Some(rows)
}

fn rows_again(project: &Project, table: &str, kept: RowsBuilt) -> RowsBuilt {
    let changed = project.files.changed_since(&kept.files);
    let of_row = |file: &String| kept.by_file.get(file).copied();
    let reader = project.reader();
    let names = reader.scope().files_named(table);
    let alone = |index: &usize| {
        let key = &kept.rows[*index].key;
        names.is_some_and(|names| names.based_on(key).next().is_none())
    };
    let touched: Option<Vec<usize>> = changed.iter().map(of_row).collect();
    let touched =
        touched.filter(|rows| rows.iter().all(alone) && SheetRows::of(table) == SheetRows::Files);
    let Some(touched) = touched.filter(|rows| !rows.is_empty()) else {
        return RowsBuilt::of(project, table);
    };
    let mut rows = kept.rows;
    let held = Arc::make_mut(&mut rows);
    for index in touched {
        match file_row(project, held[index].key.clone()) {
            Some(row) => held[index] = row,
            None => return RowsBuilt::of(project, table),
        }
    }
    tell_apart(project, held);
    RowsBuilt {
        files: project.files.clone(),
        generation: kept.generation,
        rows,
        by_file: kept.by_file,
    }
}

fn tell_apart(project: &Project, rows: &mut [SpreadsheetRow]) {
    let named: Vec<(&str, &str)> = (rows.iter())
        .map(|row| (row.key.as_str(), row.name.as_str()))
        .collect();
    let told = names::told_apart(&project.files.index(), &named);
    for (row, apart) in rows.iter_mut().zip(told) {
        row.apart = apart;
    }
}

impl RowsBuilt {
    fn of(project: &Project, table: &str) -> RowsBuilt {
        let mut rows = rows_of(project, table);
        tell_apart(project, &mut rows);
        RowsBuilt {
            files: project.files.clone(),
            generation: project.generation,
            by_file: rows
                .iter()
                .enumerate()
                .map(|(index, row)| (fields_file(&row.file), index))
                .collect(),
            rows: Arc::new(rows),
        }
    }
}

struct Sheet<'s> {
    project: &'s Project,
    table: &'s str,
    root: &'s Value,
    columns: &'s [SpreadsheetColumn],
}

impl Sheet<'_> {
    fn text(&self, column: &SpreadsheetColumn, row: &SpreadsheetRow) -> String {
        column.text(self.project, self.root, row)
    }

    /// Whether `row` passes `filter`: a value the row hasn't is only ever *not* something. A filter
    /// of a column the table hasn't holds of no row.
    fn passes(&self, row: &SpreadsheetRow, filter: &TableFilter) -> bool {
        let wanted = filter.value.trim();
        if filter.field == NAME {
            let is = row.name.eq_ignore_ascii_case(wanted);
            let holds = row.name.to_lowercase().contains(&wanted.to_lowercase());
            return match filter.test {
                FilterTest::Is => is,
                FilterTest::IsNot => !is,
                FilterTest::Has => holds,
                FilterTest::HasNot => !holds,
                FilterTest::IsOneOf => one_of(wanted, &row.name),
                _ => true,
            };
        }
        let Some(column) = self.columns.iter().find(|column| column.id == filter.field) else {
            return false;
        };
        let text = self.text(column, row);
        let set = !text.is_empty();
        let number = || Some((column.number(row)?, wanted.parse::<f64>().ok()?));
        let is = || match number() {
            Some((have, want)) => have == want,
            None => text.eq_ignore_ascii_case(wanted),
        };
        match filter.test {
            FilterTest::Is => set && is(),
            FilterTest::IsNot => !(set && is()),
            FilterTest::Below => number().is_some_and(|(have, want)| have < want),
            FilterTest::Above => number().is_some_and(|(have, want)| have > want),
            FilterTest::IsSet => set,
            FilterTest::IsNotSet => !set,
            FilterTest::IsOneOf => one_of(wanted, &text),
            FilterTest::Has => self.lists(column, row, wanted),
            FilterTest::HasNot => !self.lists(column, row, wanted),
        }
    }

    /// Whether what the cell holds holds `wanted`: one of a list by what it is called, or a part of
    /// a text.
    fn lists(&self, column: &SpreadsheetColumn, row: &SpreadsheetRow, wanted: &str) -> bool {
        let held = column.get(row);
        let holds = |said: &String| said.to_lowercase().contains(&wanted.to_lowercase());
        let owner = RunnerKind::named(self.table);
        if let Some(script) = held.as_deref()
            && is_script(self.root, &column.schema)
        {
            let said =
                counted::said_of_nodes(self.project, self.root, (&column.schema, script), owner);
            return said.iter().any(holds);
        }
        let Some(Value::Array(held)) = held.as_deref() else {
            let text = self.text(column, row).to_lowercase();
            return text.contains(&wanted.to_lowercase());
        };
        let list = schema::non_null(self.root, &column.schema);
        let schema::SchemaKind::Array(item) = schema::kind(self.root, list) else {
            return false;
        };
        held.iter().any(|held| {
            let said = counted::said_of_row(self.project, self.root, item, held, owner);
            let said =
                said.unwrap_or_else(|| vec![column_item(self.project, self.root, item, held)]);
            said.iter().any(holds)
        })
    }

    fn sort(&self, rows: &mut [SpreadsheetRow], column: Option<&SpreadsheetColumn>, last: bool) {
        rows.sort_by(|a, b| {
            let order = match column {
                Some(column) if column.numeric || matches!(column.source, ColumnSource::UsedBy) => {
                    ordered(column.number(a), column.number(b), last, f64::total_cmp)
                }
                Some(column) => {
                    let text = |row| {
                        Some(self.text(column, row).to_lowercase()).filter(|text| !text.is_empty())
                    };
                    ordered(text(a), text(b), last, String::cmp)
                }
                None if last => b.name.to_lowercase().cmp(&a.name.to_lowercase()),
                None => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            };
            order.then_with(|| a.key.cmp(&b.key))
        });
    }
}

/// What the name of a row goes by among the columns.
pub(super) const NAME: &str = "#name";

fn column_item(project: &Project, root: &Value, item: &Value, held: &Value) -> String {
    forms::worded_in(project, root, item, held)
        .unwrap_or_else(|| forms::sentence_in(project, root, schema::resolve(root, item), held))
}

/// `a` before `b`, or after where `last` go first, and those that hold nothing after all others
/// either way.
fn ordered<T>(
    a: Option<T>,
    b: Option<T>,
    last: bool,
    compare: impl Fn(&T, &T) -> Ordering,
) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) if last => compare(&b, &a),
        (Some(a), Some(b)) => compare(&a, &b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}
