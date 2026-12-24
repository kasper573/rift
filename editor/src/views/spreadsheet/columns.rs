//! The columns a table can show: a field of the kind each, with what a cell of it says and how it is
//! edited.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::sync::Arc;

use engine::core::audio::playback::SfxDef;
use engine::core::content::{ContentFile, SchemaMark};
use engine::core::math::Rgb;
use engine::field;
use engine::systems::actor::{LookDef, LookRow, StanceRow};
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::ItemDef;
use engine::systems::registry;
use serde::Deserialize;
use serde_json::Value;
use ui::egui::Color32;
use ui::words;

use super::formula::Formula;
use super::rows::{SheetRows, SpreadsheetRow};
use super::{CellKind, cells};
use crate::does::AmountUnit;
use crate::does::counted::{self, CountedRow};
use crate::forms;
use crate::project::Project;
use crate::rules;
use crate::schema::{self, SchemaKind};
use crate::views::look_paste;

/// The id of the column that counts what names a row, and of the one that says where it is kept.
pub(super) const USED_BY: &str = "#used";
pub(super) const FILE: &str = "#file";

#[derive(Clone, Debug)]
pub enum ColumnSource {
    /// The path of the row's file.
    File,
    First(Vec<String>),
    /// What one body shows of something worn: of the looks the row has, the one for it.
    WornBy {
        /// The path of the body.
        body: String,
        /// The shared looks that are of that body.
        shared: BTreeSet<String>,
    },
    /// What a row of what the thing does states.
    Amount(Arc<CountedRow>),
    /// What that is counted in, beside it.
    Unit(Arc<CountedRow>),
    /// How many files name the row.
    UsedBy,
    /// Whether its things are held, or where they are worn: one choice of two fields.
    HeldOrWorn,
    /// Worked out from the row's other numbers.
    Formula(Arc<Formula>),
}

#[derive(Clone, Debug)]
pub struct SpreadsheetColumn {
    pub id: String,
    pub title: String,
    pub about: Option<String>,
    pub source: ColumnSource,
    pub schema: Value,
    pub numeric: bool,
    pub cell: CellKind,
}

/// What the cells of a column hold, by how they are typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CellHolds {
    Number {
        whole: bool,
    },
    /// One number for every rank, or one for each.
    Numbers {
        whole: bool,
    },
    /// A number, or a formula that works one out.
    Formula,
    Text,
    YesOrNo,
    /// One of a few words, or a thing by its name.
    Named,
    /// Things with how many of each.
    Stacks,
    /// Something a line of text can't say.
    Shaped,
}

impl SpreadsheetColumn {
    /// What the cell of `row` holds, a share by its hundredths where its unit is a cell of its own.
    pub fn get<'a>(&self, row: &'a SpreadsheetRow) -> Option<Cow<'a, Value>> {
        let held = match &self.source {
            ColumnSource::Amount(counted) => return counted.amount(&row.value),
            ColumnSource::Unit(counted) => return counted.unit(&row.value).map(Cow::Borrowed),
            ColumnSource::First(path) => dig(&row.value, path),
            ColumnSource::WornBy { .. } => {
                let looks = row.value.get(ItemDef::LOOKS)?;
                looks.get(self.look_in(looks)?)
            }
            ColumnSource::HeldOrWorn => {
                let held = row.value.pointer(field!(EquipmentCategoryDef, held));
                held.filter(|held| !held.is_null())
                    .or_else(|| row.value.pointer(field!(EquipmentCategoryDef, slot)))
            }
            ColumnSource::File | ColumnSource::UsedBy | ColumnSource::Formula(_) => None,
        };
        held.filter(|held| !held.is_null()).map(Cow::Borrowed)
    }

    /// Whether `row` has what a cell of the column can be written into: a unit is one of an amount.
    pub(super) fn takes(&self, row: &SpreadsheetRow) -> bool {
        !matches!(self.source, ColumnSource::Unit(_)) || self.get(row).is_some()
    }

    /// Which of `looks`, those of something worn, is for the body the column is of.
    pub(super) fn look_in(&self, looks: &Value) -> Option<usize> {
        let ColumnSource::WornBy { body, shared } = &self.source else {
            return None;
        };
        let word = |look: &Value, pointer: &str| Some(look.pointer(pointer)?.as_str()?.to_owned());
        looks
            .as_array()?
            .iter()
            .position(|look| match word(look, field!(LookDef, body)) {
                Some(of) => of == *body,
                None => {
                    word(look, field!(LookDef, based_on)).is_some_and(|of| shared.contains(&of))
                }
            })
    }

    /// The column of what this one counts in, among `columns`, where that is one of its own.
    pub(super) fn unit_beside<'c>(
        &self,
        columns: &'c [SpreadsheetColumn],
    ) -> Option<&'c SpreadsheetColumn> {
        let ColumnSource::Amount(counted) = &self.source else {
            return None;
        };
        columns.iter().find(|column| match &column.source {
            ColumnSource::Unit(of) => Arc::ptr_eq(of, counted),
            _ => false,
        })
    }

    /// Whether a cell of the column holds what somebody looks like, or what is seen of something worn.
    pub(super) fn holds_look(&self) -> bool {
        matches!(self.cell, CellKind::Look | CellKind::Worn)
    }

    /// The field of the row the column's values stand in, where that is one.
    pub(super) fn field(&self) -> Option<Vec<String>> {
        match &self.source {
            ColumnSource::First(path) => Some(path.clone()),
            ColumnSource::WornBy { .. } => Some(vec![ItemDef::LOOKS.to_owned()]),
            ColumnSource::Amount(counted) | ColumnSource::Unit(counted) => {
                Some(counted.list().to_vec())
            }
            _ => None,
        }
    }

    /// What the cell of `row` says: nothing where the row has no such thing.
    pub(super) fn text(&self, project: &Project, root: &Value, row: &SpreadsheetRow) -> String {
        match &self.source {
            ColumnSource::File => row.key.clone(),
            ColumnSource::UsedBy => match row.used {
                0 => "nothing".to_owned(),
                count => words::counted(count, "place"),
            },
            ColumnSource::Formula(formula) => formula
                .worked(row)
                .map_or_else(String::new, |number| words::figure(two_places(number))),
            _ => self
                .get(row)
                .map_or_else(String::new, |value| self.said(project, root, &value)),
        }
    }

    /// What holds where a cell of a table of the rules holds nothing.
    pub(super) fn unsaid(&self, project: &Project, root: &Value) -> Option<String> {
        if !self.editable() {
            return None;
        }
        match schema::usual(&self.schema) {
            Some(usual) => Some(self.said(project, root, usual)),
            None if self.holds(root) == CellHolds::YesOrNo => {
                Some(self.said(project, root, &Value::Bool(false)))
            }
            None => schema::blank_words(root, &self.schema).map(str::to_owned),
        }
    }

    /// The colours the cell of `row` holds.
    pub(super) fn colors(&self, root: &Value, row: &SpreadsheetRow) -> Vec<Color32> {
        let held = schema::non_null(root, &self.schema);
        let read = |value: &Value| {
            let [r, g, b] = Rgb::deserialize(value).ok()?.0;
            Some(Color32::from_rgb(r, g, b))
        };
        let Some(value) = self.get(row) else {
            return Vec::new();
        };
        if SchemaMark::Color.is_on(held) {
            return read(&value).into_iter().collect();
        }
        let parts = schema::properties(held);
        let colors = parts.iter().map(|(name, field)| {
            let colored = SchemaMark::Color.is_on(schema::non_null(root, field));
            colored.then(|| read(value.get(name.as_str())?)).flatten()
        });
        colors.collect::<Option<Vec<_>>>().unwrap_or_default()
    }

    /// `value` as a cell of the column says it.
    pub(super) fn said(&self, project: &Project, root: &Value, value: &Value) -> String {
        match &self.source {
            ColumnSource::Amount(counted) if !value.is_number() => {
                return counted.said(project, root, &self.schema, value);
            }
            ColumnSource::Unit(_) => {
                let unit = AmountUnit::ALL.iter().find(|unit| value == unit.word());
                return unit.map_or_else(String::new, |unit| unit.title().to_owned());
            }
            _ => {}
        }
        match (self.cell, value) {
            (_, Value::Array(numbers)) if matches!(self.holds(root), CellHolds::Numbers { .. }) => {
                let numbers = numbers.iter().filter_map(Value::as_f64);
                let numbers: Vec<String> = numbers.map(words::figure).collect();
                numbers.join(", ")
            }
            (_, Value::Number(number)) => {
                let number = number.as_f64().unwrap_or_default();
                let seconds = SchemaMark::Unit.text_on(schema::non_null(root, &self.schema));
                seconds
                    .filter(|unit| *unit == "s")
                    .and_then(|_| crate::relative::long_time(number))
                    .unwrap_or_else(|| words::figure(number))
            }
            (_, Value::String(text)) if text.is_empty() => String::new(),
            (_, Value::Array(items)) if items.is_empty() => String::new(),
            (CellKind::Look, value) => cells::said_look(project, value).unwrap_or_default(),
            (CellKind::Worn, value) => cells::said_worn(project, value).unwrap_or_default(),
            (CellKind::Pairs, value) => cells::said_pairs(project, value).unwrap_or_default(),
            (_, value) => {
                let schema = match &self.source {
                    ColumnSource::HeldOrWorn => {
                        let of = held_or_worn(root, value);
                        let said = forms::worded_in(project, root, of, value);
                        return said
                            .map(|said| words::capitalised(&said))
                            .unwrap_or_default();
                    }
                    _ => &self.schema,
                };
                if let Some(name) = named_by(project, root, schema, value) {
                    return name;
                }
                forms::worded_in(project, root, schema, value).unwrap_or_else(|| {
                    let shape = schema::non_null(root, schema);
                    forms::sentence_in(project, root, shape, value)
                })
            }
        }
    }

    pub fn number(&self, row: &SpreadsheetRow) -> Option<f64> {
        match &self.source {
            ColumnSource::Formula(formula) => formula.worked(row),
            ColumnSource::UsedBy => Some(row.used as f64),
            _ => self.get(row)?.as_f64(),
        }
    }

    /// Whether a cell of the column is written into its row, rather than read off it.
    pub fn editable(&self) -> bool {
        !matches!(
            self.source,
            ColumnSource::File | ColumnSource::UsedBy | ColumnSource::Formula(_)
        )
    }

    pub(super) fn holds(&self, root: &Value) -> CellHolds {
        match self.source {
            ColumnSource::HeldOrWorn | ColumnSource::Unit(_) => return CellHolds::Named,
            ColumnSource::Amount(_) => return CellHolds::Formula,
            _ => {}
        }
        if !matches!(self.cell, CellKind::Form) {
            return CellHolds::Shaped;
        }
        let held = schema::non_null(root, &self.schema);
        if schema::table_of(held).is_some() || schema::row_or_word(root, held).is_some() {
            return CellHolds::Named;
        }
        if schema::stacks_of(root, held).is_some() {
            return CellHolds::Stacks;
        }
        match schema::kind(root, held) {
            SchemaKind::Choice(shapes) => ranked(root, &shapes)
                .map_or(CellHolds::Shaped, |whole| CellHolds::Numbers { whole }),
            _ if !plain(held) => CellHolds::Shaped,
            SchemaKind::Integer => CellHolds::Number { whole: true },
            SchemaKind::Number => CellHolds::Number { whole: false },
            SchemaKind::Boolean => CellHolds::YesOrNo,
            SchemaKind::Enum(_) => CellHolds::Named,
            SchemaKind::Text => CellHolds::Text,
            _ => CellHolds::Shaped,
        }
    }

    /// Where a value of the column stands in its row, by its place there.
    pub(super) fn place_in(&self, row: &SpreadsheetRow) -> String {
        let path = match &self.source {
            ColumnSource::First(path) => path.join("/"),
            ColumnSource::HeldOrWorn => field!(EquipmentCategoryDef, held)[1..].to_owned(),
            ColumnSource::WornBy { .. } => {
                let looks = row.value.get(ItemDef::LOOKS);
                let held = looks.and_then(Value::as_array).map_or(0, Vec::len);
                let at = looks.and_then(|looks| self.look_in(looks)).unwrap_or(held);
                format!("{}/{at}", ItemDef::LOOKS)
            }
            ColumnSource::Amount(counted) | ColumnSource::Unit(counted) => {
                match counted.place(&row.value) {
                    Some(place) => place[1..].to_owned(),
                    None => counted.list().join("/"),
                }
            }
            _ => String::new(),
        };
        format!("{}/{path}", row.pointer)
    }

    /// How wide the column stands, before its designer says otherwise.
    pub(super) fn width(&self, root: &Value) -> f32 {
        let held = schema::non_null(root, &self.schema);
        let words = match schema::kind(root, held) {
            SchemaKind::Enum(words) => words,
            _ => Vec::new(),
        };
        let words = words.iter().map(|word| schema::called(root, held, word));
        let longest = words.map(|word| word.chars().count()).max();
        let longest = longest.unwrap_or_default().max(self.title.chars().count());
        let titled = longest as f32 * 7.4 + 30.0;
        let least = match (&self.source, self.numeric) {
            (ColumnSource::File, _) => 320.0,
            (_, true) => 84.0,
            _ => match self.cell {
                CellKind::Tune(_) => 90.0,
                CellKind::Form | CellKind::Look => 132.0,
                CellKind::Pairs => 220.0,
                CellKind::Worn => 320.0,
            },
        };
        titled.clamp(least, 320.0)
    }
}

/// Whether a value with the mark `schema` has, if any, is typed as it is.
fn plain(schema: &Value) -> bool {
    matches!(
        schema::marker(schema),
        None | Some(
            SchemaMark::Unit
                | SchemaMark::Count
                | SchemaMark::Name
                | SchemaMark::Words
                | SchemaMark::Line
        )
    ) && !SchemaMark::TimeOfDay.is_on(schema)
        && !SchemaMark::DayTimes.is_on(schema)
}

/// Whether the numbers `shapes` hold are whole, where they are one number or one for each rank.
fn ranked(root: &Value, shapes: &[&Value]) -> Option<bool> {
    let [one, each] = shapes else {
        return None;
    };
    let whole = match schema::kind(root, one) {
        SchemaKind::Integer => true,
        SchemaKind::Number => false,
        _ => return None,
    };
    match schema::kind(root, each) {
        SchemaKind::Array(items) => matches!(
            schema::kind(root, items),
            SchemaKind::Integer | SchemaKind::Number
        )
        .then_some(whole),
        _ => None,
    }
}

/// The field of the two a category states `value` in.
pub(super) fn held_or_worn<'r>(root: &'r Value, value: &Value) -> &'r Value {
    let held = schema::property(root, &field!(EquipmentCategoryDef, held)[1..]);
    if schema::fits(root, schema::non_null(root, held), value) {
        held
    } else {
        schema::property(root, &field!(EquipmentCategoryDef, slot)[1..])
    }
}

pub(super) fn dig<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(value, |value, step| value.get(step))
}

/// The name of the one thing `value`, a group of fields, can't be without.
fn named_by(project: &Project, root: &Value, schema: &Value, value: &Value) -> Option<String> {
    let shape = schema::non_null(root, schema);
    let required = schema::required(shape);
    let named = schema::properties(shape).into_iter().find(|(name, field)| {
        let table = schema::table_of(schema::non_null(root, field));
        table.is_some() && required.contains(&name.as_str())
    });
    let (name, _) = named?;
    Some(forms::name_of_thing(
        project,
        value.get(name.as_str())?.as_str()?,
    ))
}

/// What a table works out itself (a sum, an average, a formula of its own), to two places: none
/// of it is a number of a file.
pub(super) fn two_places(number: f64) -> f64 {
    (number * 100.0).round() / 100.0
}

/// Every column the table of `table` can show, in the order its page has them.
pub(super) fn columns_of(
    project: &Project,
    (sheet, rows): (&SheetRows, &[SpreadsheetRow]),
    table: &str,
) -> Vec<SpreadsheetColumn> {
    let mut columns = Vec::new();
    let shapes = project.shapes;
    let Some(shape) = shapes.table(table) else {
        return columns;
    };
    let root = &shape.shape;
    let things: Vec<&Value> = rows.iter().map(|row| &*row.value).collect();
    fields(
        root,
        root,
        &mut Vec::new(),
        &mut Vec::new(),
        if rules::lists(table) { 1 } else { DEEPEST },
        &mut |path, within, schema| {
            columns.push(field_column(root, table, path.to_vec(), within, schema));
            let counted = counted::rows_in_field(project, (root, table), (path, schema), &things);
            for row in counted {
                columns.extend(counted_columns(root, within, schema, row));
            }
        },
    );
    if table == EquipmentCategoryDef::TABLE {
        merge_worn(&mut columns);
    }
    if table == ItemDef::TABLE {
        part_worn_looks(project, root, &mut columns);
    }
    add_whole_look(root, table, &mut columns);
    columns.push(read_off(USED_BY, "Used by", ColumnSource::UsedBy));
    if *sheet == SheetRows::Files {
        columns.push(read_off(FILE, "File", ColumnSource::File));
    }
    columns
}

fn read_off(id: &str, title: &str, source: ColumnSource) -> SpreadsheetColumn {
    SpreadsheetColumn {
        id: id.to_owned(),
        title: title.to_owned(),
        about: None,
        source,
        schema: Value::Null,
        numeric: false,
        cell: CellKind::Form,
    }
}

/// The column of what `formula` works out.
pub(super) fn formula_column(formula: Formula) -> SpreadsheetColumn {
    SpreadsheetColumn {
        numeric: true,
        about: Some("Worked out from the row; never written to the game".to_owned()),
        ..read_off(
            &formula_id(&formula.text),
            &formula.text.clone(),
            ColumnSource::Formula(Arc::new(formula)),
        )
    }
}

pub(super) fn formula_id(text: &str) -> String {
    format!("={text}")
}

/// Puts whether a category's things are held and where they are worn in one column.
fn merge_worn(columns: &mut Vec<SpreadsheetColumn>) {
    let of = |field: &str| field[1..].to_owned();
    let slot = of(field!(EquipmentCategoryDef, slot));
    let held = of(field!(EquipmentCategoryDef, held));
    columns.retain(|column| column.id != slot);
    if let Some(column) = columns.iter_mut().find(|column| column.id == held) {
        column.title = "Held or worn".to_owned();
        column.about =
            Some("Whether its things are held, or where on the body they are worn".into());
        column.source = ColumnSource::HeldOrWorn;
    }
}

/// Puts what each body that wears things shows of an item in a column of its own.
fn part_worn_looks(project: &Project, root: &Value, columns: &mut Vec<SpreadsheetColumn>) {
    let Some(at) = columns
        .iter()
        .position(|column| column.id == ItemDef::LOOKS)
    else {
        return;
    };
    let looks = columns.remove(at);
    let SchemaKind::Array(look) = schema::kind(root, schema::non_null(root, &looks.schema)) else {
        return;
    };
    let reader = project.reader();
    let of_body = |body: &str| -> BTreeSet<String> {
        let words = reader.paths_of::<LookRow>().iter();
        let of = words.filter(|word| {
            let shared = reader.id_of::<LookRow>(word);
            let shared = shared.and_then(|id| project.read_id(id));
            shared.and_then(|row| reader.path_of(row.look.body?)) == Some(body)
        });
        of.cloned().collect()
    };
    let worn = look_paste::wearers(project)
        .into_iter()
        .map(|body| SpreadsheetColumn {
            id: format!("{}/{body}", looks.id),
            title: format!("{} · {}", looks.title, forms::name_of_thing(project, &body)),
            about: Some("What the body shows of it, on whoever wears it".to_owned()),
            schema: look.clone(),
            numeric: false,
            cell: CellKind::Worn,
            source: ColumnSource::WornBy {
                shared: of_body(&body),
                body,
            },
        });
    columns.splice(at..at, worn);
}

/// Puts how the things of `table` look, where they do, in one column before those of its parts.
fn add_whole_look(root: &Value, table: &str, columns: &mut Vec<SpreadsheetColumn>) {
    let Some(name) = look_paste::look_field(table).map(|pointer| &pointer[1..]) else {
        return;
    };
    let first = format!("{name}.");
    let at = columns
        .iter()
        .position(|column| column.id.starts_with(&first));
    let schema = schema::property(root, name);
    let whole = field_column(root, table, vec![name.to_owned()], &[], schema);
    columns.insert(at.unwrap_or(columns.len()), whole);
}

fn field_column(
    root: &Value,
    table: &str,
    path: Vec<String>,
    within: &[String],
    schema: &Value,
) -> SpreadsheetColumn {
    let name = path.last().map_or("", String::as_str);
    let heading = counted::heading_of_field(root, table, schema);
    let title = heading.map_or_else(|| schema::label(name, schema), str::to_owned);
    let titles: Vec<String> = within.iter().cloned().chain([title]).collect();
    let held = schema::non_null(root, schema);
    SpreadsheetColumn {
        id: path.join("."),
        title: titles.join(" · "),
        about: schema::description(schema)
            .or_else(|| schema::description(held))
            .map(str::to_owned),
        cell: kind_of(table, &path),
        numeric: plain(held)
            && matches!(
                schema::kind(root, held),
                SchemaKind::Integer | SchemaKind::Number
            ),
        source: ColumnSource::First(path),
        schema: schema.clone(),
    }
}

/// The column of what `row` counts, in the list `field`, and that of its unit where it has one: what
/// is always counted in per cent says so in its title.
fn counted_columns(
    root: &Value,
    within: &[String],
    field: &Value,
    row: CountedRow,
) -> Vec<SpreadsheetColumn> {
    let titles: Vec<String> = within.iter().cloned().chain([row.title()]).collect();
    let mut title = titles.join(" · ");
    if row.counted_in() == Some(AmountUnit::PerCent) {
        title = format!("{title} · {}", AmountUnit::PerCent.title());
    }
    let schema = row.schema(root, field).clone();
    let row = Arc::new(row);
    let mut columns = vec![SpreadsheetColumn {
        numeric: true,
        schema,
        ..read_off(&row.id(), &title, ColumnSource::Amount(row.clone()))
    }];
    if row.has_unit() {
        columns.push(SpreadsheetColumn {
            about: Some("Whether it is counted in points or in per cent".to_owned()),
            ..read_off(
                &format!("{}/unit", row.id()),
                &format!("{title} · unit"),
                ColumnSource::Unit(row),
            )
        });
    }
    columns
}

fn kind_of(table: &str, path: &[String]) -> CellKind {
    let [name] = path else {
        return CellKind::Form;
    };
    if look_paste::look_field(table).is_some_and(|look| look[1..] == **name) {
        return CellKind::Look;
    }
    match table {
        SfxDef::TABLE => {
            crate::row_form::tune::sfx_tune_field(name).map_or(CellKind::Form, CellKind::Tune)
        }
        LookRow::TABLE if *name == field!(LookRow, look)[1..] => CellKind::Look,
        StanceRow::TABLE if *name == field!(StanceRow, made_of)[1..] => CellKind::Pairs,
        _ => CellKind::Form,
    }
}

/// Where a category says its things are worn, which one column shows with how they are held.
pub(super) const SLOT: &str = "slot";

const DEEPEST: usize = 3;

/// Told each field by its pointer's parts and the titles of the parts it is within.
type TellsField<'f> = dyn FnMut(&[String], &[String], &Value) + 'f;

/// Every field of what `schema` describes, those of a part of it by themselves down to `deepest`.
fn fields(
    root: &Value,
    schema: &Value,
    path: &mut Vec<String>,
    within: &mut Vec<String>,
    deepest: usize,
    found: &mut TellsField,
) {
    for (name, field) in schema::properties(schema::non_null(root, schema)) {
        let headed = [SchemaMark::Identity, SchemaMark::Base, SchemaMark::Word]
            .iter()
            .any(|mark| mark.is_on(field));
        if headed {
            continue;
        }
        path.push(name.clone());
        let held = schema::non_null(root, field);
        let part = forms::is_a_part(root, field) && path.len() < deepest;
        if part {
            within.push(schema::label(name, field));
            fields(root, held, path, within, deepest, found);
            within.pop();
        } else {
            found(path, within, field);
        }
        path.pop();
    }
}

/// The columns a table opens with: every one of a table of the rules, and of others the few that
/// most of `rows` have something in.
pub(super) fn first_columns(
    table: &str,
    columns: &[SpreadsheetColumn],
    rows: &[SpreadsheetRow],
) -> Vec<String> {
    let name = registry().name_field(table);
    let shown = columns.iter().filter(|column| {
        Some(column.id.as_str()) != name && !matches!(column.source, ColumnSource::File)
    });
    let shown = shown.filter(|column| column.id != PICTURE);
    if rules::lists(table) {
        return shown.map(|column| column.id.clone()).collect();
    }
    let told =
        shown.filter(|column| column.id != USED_BY && !SchemaMark::Asset.is_on(&column.schema));
    let told = told.filter(|column| {
        let counts = matches!(
            column.source,
            ColumnSource::Amount(_) | ColumnSource::Unit(_)
        );
        !counts && !matches!(column.cell, CellKind::Look | CellKind::Worn)
    });
    // A cell says of a list of parts only how many there are: any other column tells more.
    let of_parts = |column: &SpreadsheetColumn| {
        let mut held = rows.iter().filter_map(|row| column.get(row));
        held.any(|held| {
            let entries = held.as_array();
            entries.is_some_and(|entries| entries.iter().any(Value::is_object))
        })
    };
    let mut told: Vec<(usize, &SpreadsheetColumn)> = told.enumerate().collect();
    told.sort_by_cached_key(|(_, column)| {
        let stated = rows.iter().filter(|row| column.get(row).is_some()).count();
        (of_parts(column), Reverse(stated))
    });
    told.truncate(FIRST);
    told.sort_by_key(|(place, _)| *place);
    told.into_iter()
        .map(|(_, column)| column.id.clone())
        .collect()
}

/// The field of a kind the picture beside its name comes from.
const PICTURE: &str = "icon";
const FIRST: usize = 7;
