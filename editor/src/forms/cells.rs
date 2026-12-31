//! The plain fields of a thing side by side: in the row of a table, on the line of what says its kind
//! first, and beside the kind that brings them.

use engine::core::content::{SchemaMark, locate};
use serde_json::{Map, Value};
use ui::counted::BESIDE_THING;
use ui::egui::{self, Ui};
use ui::fitted::widest_within;
use ui::{controls, face, field};

use super::standing::{FieldOf, standing};
use super::{FormChange, FormCx, counted, error_line, name_in, values};
use crate::picker;
use crate::schema::{self, SchemaKind};

/// A field of an object, by its name.
type NamedField<'a> = (&'a str, &'a Value);

/// What one cell holds.
#[derive(Clone, Copy)]
pub(super) enum Cell<'a> {
    Field(NamedField<'a>),
    /// A thing with how many of it there are.
    Counted {
        thing: NamedField<'a>,
        count: NamedField<'a>,
    },
}

impl Cell<'_> {
    /// The field that names the cell.
    pub fn led_by(&self) -> NamedField<'_> {
        match self {
            Cell::Field(field) => *field,
            Cell::Counted { thing, .. } => *thing,
        }
    }
}

/// The cells of `object`, without its fields `besides`: a count stands with the thing it counts.
pub(super) fn cells_of<'a>(root: &Value, object: &'a Value, besides: &[&str]) -> Vec<Cell<'a>> {
    let mut fields = schema::properties(object);
    let apart = [SchemaMark::Identity, SchemaMark::Wire];
    fields.retain(|(name, field)| {
        !apart.iter().any(|mark| mark.is_on(field)) && !besides.contains(&name.as_str())
    });
    let mut cells = Vec::new();
    let mut fields = fields.into_iter().peekable();
    while let Some((name, field)) = fields.next() {
        let named = (name.as_str(), field);
        let counts = |(_, next): &(&String, &Value)| {
            schema::table_of(schema::non_null(root, field)).is_some() && is_count(next)
        };
        cells.push(match fields.next_if(counts) {
            Some((count, number)) => Cell::Counted {
                thing: named,
                count: (count.as_str(), number),
            },
            None => Cell::Field(named),
        });
    }
    cells
}

fn is_count(field: &Value) -> bool {
    SchemaMark::Count.is_on(field)
}

/// Whether the control of `field` takes one line of a cell.
pub(super) fn is_plain(root: &Value, field: &Value) -> bool {
    let schema = schema::non_null(root, field);
    let spreads = matches!(
        schema::marker(schema),
        Some(SchemaMark::Line | SchemaMark::Place | SchemaMark::DayTimes)
    );
    let several = matches!(
        schema::kind(root, schema),
        SchemaKind::Choice(_) | SchemaKind::Array(_)
    ) && !SchemaMark::Color.is_on(schema);
    let sky = SchemaMark::SkyCondition.is_on(schema);
    let runs_on = SchemaMark::Prose.is_on(field);
    let one = super::Holding::of(root, field) == super::Holding::Row;
    one && !spreads && !several && !sky && !runs_on
}

/// How wide the cells of a row are where they don't take the width of what they hold.
#[derive(Clone, Copy)]
pub(super) struct CellRoom {
    /// The most the name of a thing takes.
    name: f32,
    /// What a box that is typed in takes.
    text: f32,
}

impl CellRoom {
    /// The room `cells` share of `room` in every one of `rows`: the names take what they need first,
    /// and one is cut short only once there is no room for them all.
    pub fn shared(ui: &Ui, cx: &FormCx, cells: &[Cell], (room, rows): (f32, &[Value])) -> CellRoom {
        let mut left = room - CELL_GAP * cells.len() as f32;
        let mut names = Vec::new();
        let mut texts = 0.0;
        for cell in cells {
            match width_of(ui, cx.root, cell) {
                CellWidth::Fixed(width) => left -= width,
                CellWidth::Names { beside } => {
                    left -= beside;
                    names.push(longest_name(ui, cx, cell, rows));
                }
                CellWidth::Text => texts += 1.0,
            }
        }
        let name = widest_within(&names, left - texts * LEAST_TEXT).clamp(LEAST_NAME, MOST_NAME);
        let taken: f32 = names.iter().map(|whole| whole.min(name)).sum();
        let text = ((left - taken) / f32::max(texts, 1.0)).clamp(LEAST_TEXT, MOST_TEXT);
        CellRoom { name, text }
    }
}

/// How wide a cell is.
enum CellWidth {
    Fixed(f32),
    /// As wide as the names of things it holds, with `beside` them as much as this.
    Names {
        beside: f32,
    },
    Text,
}

/// How wide the longest name `cell` holds in any of `rows` stands whole, or what it says while it
/// holds none.
fn longest_name(ui: &Ui, cx: &FormCx, cell: &Cell, rows: &[Value]) -> f32 {
    let (name, field) = cell.led_by();
    let stacks = schema::stacks_of(cx.root, field);
    let counted = stacks.is_some() || matches!(cell, Cell::Counted { .. });
    let table = match &stacks {
        Some(shape) => Some(shape.table),
        None => schema::table_of(schema::non_null(cx.root, field)),
    };
    let held = rows.iter().filter_map(|row| row.get(name));
    let keys = held.flat_map(|held| match &stacks {
        Some(shape) => (held.as_array().into_iter().flatten())
            .filter_map(|entry| entry.get(shape.thing)?.as_str())
            .collect(),
        None => Vec::from_iter(held.as_str()),
    });
    let blank = schema::blank_words(cx.root, field).unwrap_or(field::CHOOSE);
    let gap = ui.spacing().item_spacing.x;
    keys.map(|key| name_in(cx.project, table.unwrap_or_default(), key))
        .map(|name| picker::thing_width(ui, &name, !counted, gap))
        .fold(picker::blank_width(ui, blank, gap), f32::max)
}

/// How wide the title of a column stands.
fn title_width(ui: &Ui, title: &str) -> f32 {
    let whole = Some(egui::TextWrapMode::Extend);
    let title = egui::WidgetText::from(face::small_faint(title));
    let galley = title.into_galley(ui, whole, f32::INFINITY, egui::TextStyle::Body);
    galley.size().x
}

fn width_of(ui: &Ui, root: &Value, cell: &Cell) -> CellWidth {
    let (name, field) = match cell {
        Cell::Field(field) => *field,
        Cell::Counted { .. } => {
            return CellWidth::Names {
                beside: ui::counted::COUNT + CELL_GAP,
            };
        }
    };
    if schema::step_of(root, field).is_some() {
        return CellWidth::Fixed(EACH_STEP);
    }
    let schema = schema::non_null(root, field);
    if schema::stacks_of(root, field).is_some() {
        return CellWidth::Names {
            beside: BESIDE_THING,
        };
    }
    if schema::table_of(schema).is_some() {
        return CellWidth::Names { beside: 0.0 };
    }
    if is_count(field) {
        return CellWidth::Fixed(ui::counted::COUNT);
    }
    match schema::kind(root, schema) {
        SchemaKind::Boolean => CellWidth::Fixed(title_width(ui, &schema::label(name, field))),
        SchemaKind::Enum(words) => {
            let called = words.iter().map(|word| schema::called(root, schema, word));
            let called: Vec<String> = called.collect();
            let titles = called.iter().map(String::as_str);
            CellWidth::Fixed(field::kinds_width(ui, titles))
        }
        SchemaKind::Integer | SchemaKind::Number => {
            let blank = schema::blank_words(root, field).map_or(0, |words| words.chars().count());
            let unit = SchemaMark::Unit.is_on(schema);
            let words = blank as f32 * 7.0 + if unit { 34.0 } else { 20.0 };
            let title = schema::label(name, field).chars().count() as f32 * 7.0;
            CellWidth::Fixed(words.max(title).clamp(NUMBERED, 150.0))
        }
        _ => CellWidth::Text,
    }
}

const CELL_GAP: f32 = 6.0;
const NUMBERED: f32 = 62.0;
/// The numbers of a few steps, a comma between them.
const EACH_STEP: f32 = 130.0;
const LEAST_NAME: f32 = 96.0;
const MOST_NAME: f32 = 280.0;
const LEAST_TEXT: f32 = 70.0;
const MOST_TEXT: f32 = 200.0;

/// The titles of the columns of `cells`, as the first row of a table whose rows begin with a grip
/// where they are `ordered`.
pub(super) fn titles(ui: &mut Ui, cx: &FormCx, cells: &[Cell], ordered: bool) {
    if ordered {
        ui.label("");
    }
    for cell in cells {
        let (name, field) = cell.led_by();
        let title = ui.label(face::small_faint(schema::label(name, field)));
        if let Some(said) = super::explanation(cx.root, field) {
            title.on_hover_text(said);
        }
    }
    ui.end_row();
}

/// The `cells` of `entry`, an object `item` describes, each a widget of its own from here on.
pub(super) fn show(
    ui: &mut Ui,
    cx: &mut FormCx,
    (item, cells, room): (&Value, &[Cell], CellRoom),
    entry: &mut Value,
    path: &str,
) -> FormChange {
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    let mut changed = FormChange::default();
    let Some(held) = entry.as_object_mut() else {
        return changed;
    };
    let around = std::mem::replace(&mut cx.in_a_cell, true);
    let needed = schema::required(item);
    for cell in cells {
        let width = width_of(ui, cx.root, cell);
        let shown = ui.vertical(|ui| {
            match width {
                CellWidth::Fixed(width) => ui.set_width(width),
                CellWidth::Names { beside } => ui.set_max_width(room.name + beside),
                CellWidth::Text => ui.set_width(room.text),
            }
            ui.set_min_height(controls::CONTROL_HEIGHT);
            match cell {
                Cell::Counted { thing, count } => {
                    counted::pair(ui, cx, (*thing, *count), &needed, held, (path, None))
                }
                Cell::Field((name, field)) => {
                    one(ui, cx, (name, field), needed.contains(name), held, path)
                }
            }
        });
        changed |= shown.inner;
    }
    cx.in_a_cell = around;
    changed
}

/// The `cells` of `entry` as `show` draws them, on a line with no titles over it: where there are
/// several, each after its label but a count, which its thing tells, and what tells itself.
pub(super) fn labelled(
    ui: &mut Ui,
    cx: &mut FormCx,
    (item, cells, room): (&Value, &[Cell], CellRoom),
    entry: &mut Value,
    path: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    for cell in cells {
        if let Some(field) = is_labelled(cells, cell) {
            label(ui, cx, field);
        }
        let cell = std::slice::from_ref(cell);
        changed |= show(ui, cx, (item, cell, room), entry, path);
    }
    changed
}

fn is_labelled<'c>(cells: &[Cell<'c>], cell: &Cell<'c>) -> Option<NamedField<'c>> {
    match cell {
        Cell::Field(field) if cells.len() > 1 && !SchemaMark::Unnamed.is_on(field.1) => {
            Some(*field)
        }
        _ => None,
    }
}

pub(super) fn room_beside_labels(ui: &Ui, cells: &[Cell], room: f32) -> f32 {
    let gap = ui.spacing().item_spacing.x;
    let labels = cells.iter().filter_map(|cell| is_labelled(cells, cell));
    let widths = labels.map(|(name, field)| {
        CELL_GAP + title_width(ui, &schema::label(name, field).to_lowercase()) + gap
    });
    room - widths.sum::<f32>()
}

/// What the field `name` is called, on the line of its box, before it.
pub(super) fn label(ui: &mut Ui, cx: &FormCx, (name, field): NamedField) {
    ui.add_space(CELL_GAP);
    let label = face::small_faint(schema::label(name, field).to_lowercase());
    let label = controls::on_box_line(ui, |ui| ui.label(label)).inner;
    if let Some(said) = super::explanation(cx.root, field) {
        label.on_hover_text(said);
    }
}

/// The control of the field `name` of the row `held`, which has one line for it.
pub(super) fn one(
    ui: &mut Ui,
    cx: &mut FormCx,
    (name, field): NamedField,
    required: bool,
    held: &mut Map<String, Value>,
    path: &str,
) -> FormChange {
    let mut value = held.get(name).cloned().unwrap_or(Value::Null);
    let at = format!("{path}/{}", locate::escape(name));
    let blank = schema::blank_words(cx.root, field).map(str::to_owned);
    let usual = || super::worded(cx, field, schema::usual(field)?);
    cx.empty = blank.or_else(usual).or_else(|| {
        let chosen = required && values::opens_a_list(cx.root, field);
        Some(if chosen { field::CHOOSE } else { "" }.to_owned())
    });
    let drawn = ui.scope(|ui| in_a_cell(ui, cx, field, &mut value, &at));
    cx.empty = None;
    let changed = drawn.inner;
    if changed.is_some() {
        super::put(held, name, value);
    }
    tell(
        ui,
        cx,
        (name, field),
        required,
        held,
        (&at, drawn.response.rect),
    );
    changed
}

/// Tells of the field `name` of the row `held`, drawn in `rect`: ringed while the row waits for it.
pub(super) fn tell(
    ui: &Ui,
    cx: &mut FormCx,
    (name, schema): NamedField,
    required: bool,
    held: &Map<String, Value>,
    (at, rect): (&str, egui::Rect),
) {
    let of = FieldOf {
        name,
        schema,
        required,
    };
    let stands = standing(cx, of, held.get(name), at);
    let label = schema::label(name, schema);
    let value = held.get(name);
    let waited =
        (cx.laid.as_ref()).is_some_and(|laid| laid.needs.iter().any(|needed| needed == at));
    if (waited || required) && value.is_none_or(Value::is_null) {
        field::refuse(ui, rect);
    }
    let said = value.and_then(|value| super::worded(cx, schema, value));
    super::tell_shown(ui, cx, (&label, &stands, at), said, rect);
}

fn in_a_cell(
    ui: &mut Ui,
    cx: &mut FormCx,
    field: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let schema = schema::non_null(cx.root, field);
    if matches!(schema::kind(cx.root, schema), SchemaKind::Boolean) {
        let usual = schema::usual(field).and_then(Value::as_bool);
        let mut on = value.as_bool().or(usual).unwrap_or_default();
        if controls::tick(ui, &cx.name_at(path), &mut on).changed() {
            *value = Value::Bool(on);
            return FormChange::at(path);
        }
        return FormChange::default();
    }
    super::value(ui, cx, field, value, path)
}

/// What is wrong with the `cells` of `entry`, under all of them.
pub(super) fn wrong(ui: &mut Ui, cx: &mut FormCx, cells: &[Cell], entry: &Value, path: &str) {
    let fields = cells.iter().flat_map(|cell| match cell {
        Cell::Field(field) => vec![*field],
        Cell::Counted { thing, count } => vec![*count, *thing],
    });
    for (name, field) in fields {
        let at = format!("{path}/{}", locate::escape(name));
        error_line(ui, cx, &at);
        if let Some(shape) = schema::stacks_of(cx.root, field) {
            counted::wrong(ui, cx, &shape, entry.get(name), &at);
        }
    }
}

/// The room the cells of a table have between the grips and the marks of its rows.
pub(super) fn room_in_table(ui: &Ui, ordered: bool) -> f32 {
    let grip = if ordered { 24.0 } else { 0.0 };
    ui.available_width() - grip - MARKS
}

/// The room the marks at a row's end take, with the row's own edges.
const MARKS: f32 = 60.0;
