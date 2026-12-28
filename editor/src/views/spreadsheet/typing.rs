//! What is typed over marked cells: read for each of them, and written as one step.

use std::collections::{BTreeMap, HashSet};

use engine::core::content::{ContentFile, RULES_FILE, SchemaMark};
use engine::field;
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::ItemDef;
use serde_json::{Map, Value};
use ui::words;

use super::columns::{CellHolds, ColumnSource, SpreadsheetColumn, held_or_worn};
use super::paste::words_for;
use super::rows::SpreadsheetRow;
use crate::app::Editor;
use crate::body_names::{self, NameKind};
use crate::forms;
use crate::mentions;
use crate::names::in_words;
use crate::project::{ContentEdit, Project};
use crate::relative::{is_relative, number_typed, time_typed};
use crate::schema::{self, Bounds};

/// A cell and what is to stand in it: nothing where it is emptied.
#[derive(Clone)]
pub(super) struct CellWrite {
    pub row: SpreadsheetRow,
    pub column: SpreadsheetColumn,
    pub value: Option<Value>,
}

/// What `text` makes of the cell of `row`: nothing where it empties it, or why it can't be.
pub(super) fn read_cell(
    project: &Project,
    root: &Value,
    (row, column): (&SpreadsheetRow, &SpreadsheetColumn),
    text: &str,
) -> Result<Option<Value>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let held = &*schema::bounded(&column.schema, schema::non_null(root, &column.schema));
    match column.holds(root) {
        CellHolds::Number { whole } => {
            let before = column.number(row);
            let timed = SchemaMark::Unit.text_on(held) == Some("s");
            let number = timed
                .then(|| time_typed(text))
                .flatten()
                .or_else(|| number_typed(text, before, whole));
            number_value(number, whole, Bounds::of(held), text).map(Some)
        }
        CellHolds::Numbers { whole } => numbers(
            root,
            &column.schema,
            column.get(row).as_deref(),
            text,
            whole,
        )
        .map(Some),
        CellHolds::Formula => match &column.source {
            ColumnSource::Amount(counted) => counted
                .read(project, (root, &column.schema), &row.value, text)
                .map(Some),
            _ => Ok(None),
        },
        CellHolds::Text if column.names_things(root) => {
            let held = column.get(row);
            let held = held.as_deref().and_then(Value::as_str).unwrap_or_default();
            Ok(Some(Value::String(mentions::written(project, text, held))))
        }
        CellHolds::Text => Ok(Some(Value::String(text.to_owned()))),
        CellHolds::YesOrNo => match text.to_lowercase().as_str() {
            "yes" | "y" | "true" => Ok(Some(Value::Bool(true))),
            "no" | "n" | "false" => Ok(Some(Value::Bool(false))),
            _ => Err(format!("“{text}” is neither yes nor no")),
        },
        CellHolds::Named => named(project, root, column, text)
            .map(Some)
            .ok_or_else(|| format!("nothing here is called “{text}”")),
        CellHolds::Stacks => match schema::stacks_of(root, held) {
            Some(shape) => forms::read_stacks(project, &shape, text).map(Some),
            None => Ok(None),
        },
        CellHolds::Shaped => serde_json::from_str::<Value>(text)
            .ok()
            .filter(|value| schema::fits(root, held, value))
            .map(Some)
            .ok_or_else(|| format!("{} isn't typed: open it", column.title)),
    }
}

fn number_value(
    number: Option<f64>,
    whole: bool,
    bounds: Bounds,
    text: &str,
) -> Result<Value, String> {
    let wanted = if whole { "a whole number" } else { "a number" };
    let number = number.ok_or_else(|| format!("“{text}” is not {wanted}"))?;
    match bounds.refuse(number) {
        Some(reason) => Err(reason),
        None if whole => Ok(Value::from(number as i64)),
        None => Ok(Value::from(number)),
    }
}

/// One number for all ranks, or one for each with commas between; a relative one works on each.
fn numbers(
    root: &Value,
    schema: &Value,
    before: Option<&Value>,
    text: &str,
    whole: bool,
) -> Result<Value, String> {
    let bounds = schema::step_of(root, schema).map(|one| Bounds::of(&one));
    let bounds = bounds.unwrap_or_default();
    let one = |before: Option<f64>, text: &str| {
        number_value(number_typed(text, before, whole), whole, bounds, text)
    };
    match before {
        Some(Value::Array(each)) if is_relative(text) => each
            .iter()
            .map(|before| one(before.as_f64(), text))
            .collect::<Result<Vec<Value>, String>>()
            .map(Value::Array),
        _ if text.contains(',') => text
            .split(',')
            .map(|text| one(None, text.trim()))
            .collect::<Result<Vec<Value>, String>>()
            .map(Value::Array),
        before => one(before.and_then(Value::as_f64), text),
    }
}

/// The thing or the word `text` calls by its name in a cell of `column`.
pub(super) fn named(
    project: &Project,
    root: &Value,
    column: &SpreadsheetColumn,
    text: &str,
) -> Option<Value> {
    let called = text.to_lowercase();
    let same = |name: &str| name.to_lowercase() == called;
    let table = schema::table_of(schema::non_null(root, &column.schema));
    if let Some(table) = table.filter(|_| !matches!(column.source, ColumnSource::HeldOrWorn)) {
        return forms::thing_called(project, table, text).map(Value::String);
    }
    words_for(project, root, column)
        .into_iter()
        .find(|(word, name)| same(word) || same(name))
        .map(|(word, _)| Value::String(word))
}

/// Each way a category's things are held and each place they are worn, with what it is called.
pub(super) fn places_worn(project: &Project, root: &Value) -> Vec<(String, String)> {
    let held = schema::property(root, &field!(EquipmentCategoryDef, held)[1..]);
    let held_as = schema::words_of(root, schema::non_null(root, held));
    let mut places: Vec<(String, String)> = held_as
        .into_iter()
        .map(|word| {
            let called = schema::called(root, held, &word);
            (word, called)
        })
        .collect();
    let content = project.content.as_ref();
    let slots = content.and_then(|content| {
        let row = Some((EquipmentCategoryDef::TABLE, ""));
        body_names::choices(content, NameKind::Slot, row, "")
    });
    for slot in slots.into_iter().flatten() {
        let called = words::capitalised(&in_words(&slot.name));
        places.push((slot.name, called));
    }
    places
}

/// The cells of `cells` that typing `text` over them changes. A relative edit reaches none that
/// shows what another of them states, which follows that one, nor, among several, one that holds
/// no number to work on.
pub(super) fn reached<'c>(
    project: &Project,
    cells: Vec<(&'c SpreadsheetRow, &'c SpreadsheetColumn)>,
    text: &str,
) -> Vec<(&'c SpreadsheetRow, &'c SpreadsheetColumn)> {
    if !is_relative(text) {
        return cells;
    }
    let alone = cells.len() == 1;
    let marked: HashSet<(String, String)> = cells
        .iter()
        .map(|(row, column)| (row.key.clone(), column.id.clone()))
        .collect();
    let reader = project.reader();
    cells
        .into_iter()
        .filter(|(row, column)| alone || column.get(row).is_some())
        .filter(|cell| alone || !holds_no_number(cell))
        .filter(|(row, column)| {
            let Some(path) = column.field() else {
                return true;
            };
            let base = engine::core::content::table_of(&row.key)
                .and_then(|table| reader.scope().files_named(table)?.base_of(&row.key));
            !(row.inherits(&path)
                && base.is_some_and(|base| marked.contains(&(base.to_owned(), column.id.clone()))))
        })
        .collect()
}

/// Whether the cell of `row` holds a formula where a number is typed over it.
pub(super) fn holds_no_number((row, column): &(&SpreadsheetRow, &SpreadsheetColumn)) -> bool {
    let held = column.get(row).filter(|_| column.numeric);
    held.is_some_and(|held| !held.is_number())
}

/// Writes `cells` as one step called `label`, or says why it can't be.
pub(super) fn write(
    editor: &mut Editor,
    table: &str,
    cells: &[CellWrite],
    label: String,
) -> Result<(), String> {
    let Some(project) = editor.project.as_ref() else {
        return Ok(());
    };
    let mut edit = ContentEdit::new(label);
    let mut files: BTreeMap<String, Value> = BTreeMap::new();
    // What a new row counts is in points until its unit says otherwise, whichever stands first.
    let is_unit = |cell: &&CellWrite| matches!(cell.column.source, ColumnSource::Unit(_));
    let (units, others): (Vec<&CellWrite>, Vec<&CellWrite>) = cells.iter().partition(is_unit);
    for cell in others.into_iter().chain(units) {
        let file = &cell.row.file;
        if file == RULES_FILE {
            let written = edit.update_at_places(project, file, [&*cell.row.pointer], |rules| {
                if let Some(fields) = rules.pointer_mut(&cell.row.pointer) {
                    put(project, table, fields, cell);
                }
                Some(())
            });
            written.ok_or("its file doesn't read")?;
            continue;
        }
        if !files.contains_key(file) {
            let held = project.laid_json(file).map(|laid| (*laid).clone());
            files.insert(file.clone(), held.ok_or("its file doesn't read")?);
        }
        let whole = files.get_mut(file).expect("put there above");
        if let Some(fields) = whole.pointer_mut(&cell.row.pointer) {
            put(project, table, fields, cell);
        }
    }
    for (file, value) in &files {
        edit.write_laid(project, file, value);
    }
    editor.try_apply(edit)
}

fn put(project: &Project, table: &str, fields: &mut Value, cell: &CellWrite) {
    match &cell.column.source {
        ColumnSource::UsedBy | ColumnSource::Formula(_) => {}
        ColumnSource::Amount(counted) => counted.put_amount(fields, cell.value.clone()),
        ColumnSource::Unit(counted) => counted.put_unit(fields, cell.value.as_ref()),
        ColumnSource::First(path) => set_path(fields, path, cell.value.clone()),
        ColumnSource::WornBy { .. } => {
            let looks = fields.get(ItemDef::LOOKS).cloned().unwrap_or_default();
            let at = cell.column.look_in(&looks);
            let mut looks = match looks {
                Value::Array(looks) => looks,
                _ => Vec::new(),
            };
            match (at, cell.value.clone()) {
                (Some(at), Some(look)) => looks[at] = look,
                (Some(at), None) => {
                    looks.remove(at);
                }
                (None, Some(look)) => looks.push(look),
                (None, None) => {}
            }
            let looks = (!looks.is_empty()).then_some(Value::Array(looks));
            set_path(fields, &[ItemDef::LOOKS.to_owned()], looks);
        }
        ColumnSource::HeldOrWorn => {
            let root = project.shapes.shape_of(table);
            let held = field!(EquipmentCategoryDef, held)[1..].to_owned();
            let slot = field!(EquipmentCategoryDef, slot)[1..].to_owned();
            let value = cell.value.as_ref();
            let is_held = value.is_some_and(|value| {
                std::ptr::eq(held_or_worn(root, value), schema::property(root, &held))
            });
            let (states, clears) = if is_held { (held, slot) } else { (slot, held) };
            set_path(fields, &[clears], None);
            set_path(fields, &[states], cell.value.clone());
        }
    }
}

fn set_path(target: &mut Value, path: &[String], value: Option<Value>) {
    let Some((last, around)) = path.split_last() else {
        return;
    };
    let mut at = target;
    for step in around {
        if !at.get(step).is_some_and(Value::is_object) {
            if value.is_none() {
                return;
            }
            at[step.as_str()] = Value::Object(Map::new());
        }
        at = &mut at[step.as_str()];
    }
    let Some(fields) = at.as_object_mut() else {
        return;
    };
    match value {
        Some(value) => {
            fields.insert(last.clone(), value);
        }
        None => {
            fields.shift_remove(last);
        }
    }
}
