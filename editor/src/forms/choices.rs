//! A value that is one of several shapes: which of them, and that shape's own fields.

use engine::core::content::locate;
use serde_json::{Map, Value};
use ui::controls;
use ui::egui::{self, Ui};
use ui::field::{Choice, FieldRow, FieldState, kinds_width};

use super::cells::{self, Cell, CellRoom};
use super::values::{geometry, geometry_of, one_of, width_of};
use super::{FormChange, FormCx, Holding, object_without, value};
use crate::schema::{self, SchemaKind, SchemaVariant};

/// The shape of `value` picked among those `schema` lists.
pub(super) fn pick(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let schema = schema::non_null(cx.root, schema);
    match schema::kind(cx.root, schema) {
        SchemaKind::Union(variants) => variant(ui, cx, &variants, value, path),
        SchemaKind::Choice(among) => alternative(ui, cx, &among, value, path),
        _ => FormChange::default(),
    }
}

/// The shape of `value` picked among those `schema` lists, and the picked one's own fields beside
/// it where they are few, or else under it.
pub(super) fn pick_with_body(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let schema = schema::non_null(cx.root, schema);
    if !stand_beside(cx, schema, value) {
        let mut changed = pick(ui, cx, schema, value, path);
        changed |= body(ui, cx, schema, value, path);
        return changed;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let picked = pick(ui, cx, schema, value, path);
        if picked.is_some() {
            return picked;
        }
        match schema::kind(cx.root, schema) {
            SchemaKind::Union(variants) => {
                let Some(variant) = schema::variant_of(&variants, value) else {
                    return FormChange::default();
                };
                own_fields(ui, cx, Own::of(variant), value, path)
            }
            _ => body(ui, cx, schema, value, path),
        }
    })
    .inner
}

/// The most fields of a shape that stand beside what picks it.
const BESIDE: usize = 2;

/// Whether the fields the shape `value` has brings with it stand on the line of what picks it.
pub(super) fn stand_beside(cx: &FormCx, schema: &Value, value: &Value) -> bool {
    let schema = schema::non_null(cx.root, schema);
    match schema::kind(cx.root, schema) {
        SchemaKind::Union(variants) => match schema::variant_of(&variants, value) {
            Some(variant) => few_fields(cx.root, Own::of(variant)),
            None => true,
        },
        SchemaKind::Choice(among) => {
            let mut fit = (among.into_iter()).filter(|shape| schema::fits(cx.root, shape, value));
            fit.next().is_none_or(|shape| {
                if let Some((_, own)) = under_its_key(cx.root, shape) {
                    return few_fields(cx.root, own);
                }
                Holding::of(cx.root, shape) == Holding::Row
                    && schema::cells(cx.root, shape).is_none()
                    && !crate::does::holds_a_formula(cx.root, shape)
            })
        }
        _ => false,
    }
}

/// The fields a kind brings with it.
#[derive(Clone, Copy)]
struct Own<'a> {
    of: &'a Value,
    /// The field among them that says the kind.
    tag: Option<&'a str>,
    /// Whether the kind leaves unsaid what a field that stands alone is.
    names_one: bool,
}

impl<'a> Own<'a> {
    fn of(variant: &'a SchemaVariant) -> Own<'a> {
        Own {
            of: variant.schema,
            tag: Some(variant.field.as_str()),
            names_one: false,
        }
    }

    fn cells(self, root: &Value) -> Vec<Cell<'a>> {
        cells::cells_of(root, self.of, self.tag.as_slice())
    }
}

/// The key that holds all `shape` has, and the fields under it: the key is the name of the shape,
/// which what picks it says already.
fn under_its_key<'a>(root: &'a Value, shape: &'a Value) -> Option<(&'a str, Own<'a>)> {
    let (word, held) = schema::only_field(schema::resolve(root, shape))?;
    let held = schema::non_null(root, held);
    let own = Own {
        of: held,
        tag: None,
        names_one: true,
    };
    (Holding::of(root, held) == Holding::Part).then_some((word.as_str(), own))
}

fn few_fields(root: &Value, own: Own) -> bool {
    if geometry_of(own.of).is_some() {
        return true;
    }
    let cells = own.cells(root);
    let plain = |cell: &Cell| match cell {
        Cell::Field((_, field)) => {
            cells::is_plain(root, field) || schema::step_of(root, field).is_some()
        }
        Cell::Counted { .. } => true,
    };
    cells.len() <= BESIDE && cells.iter().all(plain)
}

/// The fields of `own` on one line.
fn own_fields(ui: &mut Ui, cx: &mut FormCx, own: Own, value: &mut Value, path: &str) -> FormChange {
    if let Some(kind) = geometry_of(own.of) {
        return ui
            .scope(|ui| {
                ui.set_max_width(ui.available_width().min(GEOMETRY));
                geometry(ui, cx, kind, value, path)
            })
            .inner;
    }
    let cells = own.cells(cx.root);
    if let [Cell::Field(only)] = cells[..]
        && own.names_one
    {
        cells::label(ui, cx, only);
    }
    let room = cells::room_beside_labels(ui, &cells, ui.available_width());
    let room = CellRoom::shared(ui, cx, &cells, (room, std::slice::from_ref(value)));
    let changed = cells::labelled(ui, cx, (own.of, &cells, room), value, path);
    cells::wrong(ui, cx, &cells, value, path);
    changed
}

/// How wide the box of a point or a rectangle stands beside the kind that brings it.
const GEOMETRY: f32 = 150.0;

/// The fields the shape `value` has brings with it.
pub(super) fn body(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let schema = schema::non_null(cx.root, schema);
    match schema::kind(cx.root, schema) {
        SchemaKind::Union(variants) => variant_body(ui, cx, &variants, value, path),
        SchemaKind::Choice(among) => {
            let picked = among
                .iter()
                .position(|among| schema::fits(cx.root, among, value));
            let Some(at) = picked else {
                return FormChange::default();
            };
            let picked = among[at];
            if schema::type_names(picked) == ["null"] || schema::is_one_value(picked) {
                return FormChange::default();
            }
            let path = format!("{path}~{at}");
            if let Some((word, own)) = under_its_key(cx.root, picked)
                && let Some(held) = value.get_mut(word)
            {
                let path = format!("{path}/{}", locate::escape(word));
                return if few_fields(cx.root, own) {
                    own_fields(ui, cx, own, held, &path)
                } else {
                    object_without(ui, cx, own.of, held, &path, &[])
                };
            }
            if Holding::of(cx.root, picked) != Holding::Row {
                return self::value(ui, cx, picked, value, &path);
            }
            let room = ui.available_width();
            let width = width_of(cx.root, picked).map_or(room, |width| width.min(room));
            let size = egui::vec2(width, controls::CONTROL_HEIGHT);
            let beside = egui::Layout::top_down(egui::Align::Min);
            ui.allocate_ui_with_layout(size, beside, |ui| self::value(ui, cx, picked, value, &path))
                .inner
        }
        _ => FormChange::default(),
    }
}

/// Whether any of the shapes `among` holds more than one control takes.
pub(super) fn larger(root: &Value, among: &[&Value]) -> bool {
    among
        .iter()
        .any(|schema| Holding::of(root, schema) != Holding::Row)
}

/// What the shape `value` has, of those `schema` offers, is called.
pub(super) fn called(cx: &FormCx, schema: &Value, value: &Value) -> Option<String> {
    match schema::kind(cx.root, schema) {
        SchemaKind::Union(variants) => {
            schema::variant_of(&variants, value).map(|variant| schema::title(&variant.tag))
        }
        SchemaKind::Choice(among) => (among.into_iter())
            .find(|schema| schema::fits(cx.root, schema, value))
            .map(schema::told_as),
        _ => None,
    }
}

/// Which of `variants` `value` is.
pub(super) fn variant(
    ui: &mut Ui,
    cx: &mut FormCx,
    variants: &[SchemaVariant],
    value: &mut Value,
    path: &str,
) -> FormChange {
    let current = schema::variant_of(variants, value).map(|variant| variant.tag.as_str());
    let picked = variants
        .iter()
        .position(|variant| Some(variant.tag.as_str()) == current);
    let titles: Vec<String> = variants
        .iter()
        .map(|variant| schema::title(&variant.tag))
        .collect();
    let choices: Vec<Choice> = titles
        .iter()
        .map(|title| Choice { title, about: None })
        .collect();
    let width = kinds_width(ui, titles.iter().map(String::as_str));
    let Some(index) = one_of(ui, cx, &choices, picked, path, width) else {
        return FormChange::default();
    };
    let variant = &variants[index];
    let mut fresh = schema::variant_template(cx.root, variant, cx.nearby());
    if let (Some(fresh), Some(old)) = (fresh.as_object_mut(), value.as_object()) {
        for (name, held) in old {
            if *name != variant.field && fresh.contains_key(name) {
                fresh.insert(name.clone(), held.clone());
            }
        }
    }
    *value = fresh;
    FormChange::at(path)
}

pub(super) fn variant_body(
    ui: &mut Ui,
    cx: &mut FormCx,
    variants: &[SchemaVariant],
    value: &mut Value,
    path: &str,
) -> FormChange {
    let Some(variant) = schema::variant_of(variants, value) else {
        return FormChange::default();
    };
    match geometry_of(variant.schema) {
        Some(kind) => geometry(ui, cx, kind, value, path),
        None => {
            let tag = variant.field.as_str();
            object_without(ui, cx, variant.schema, value, path, &[tag])
        }
    }
}

/// The row `value` of a list of rows, each a `row` that says what it is by its one key: which kind
/// it is, picked among those that can stand at `path`, and that kind's own fields. None for a row
/// of anything else.
pub(super) fn keyed(
    ui: &mut Ui,
    cx: &mut FormCx,
    row: &Value,
    value: &mut Value,
    path: &str,
) -> Option<FormChange> {
    let (word, _) = schema::keyed_row(cx.root, row, value)?;
    let kinds = schema::alternatives(schema::non_null(cx.root, row)).iter();
    let kinds = kinds.filter_map(|kind| schema::only_field(schema::resolve(cx.root, kind)));
    let kinds: Vec<(&String, &Value)> = kinds
        .filter(|(kind, _)| *kind == word || crate::does::can_last(cx, path, kind))
        .collect();
    let titles: Vec<String> = (kinds.iter())
        .map(|(kind, _)| match crate::does::lasting(kind) {
            Some(says) => says.name.to_owned(),
            None => schema::title(kind),
        })
        .collect();
    let choices: Vec<Choice> = titles
        .iter()
        .map(|title| Choice { title, about: None })
        .collect();
    let picked = kinds.iter().position(|(kind, _)| *kind == word);
    let (_, held) = kinds[picked?];
    let own = Own {
        of: schema::non_null(cx.root, held),
        tag: None,
        names_one: false,
    };
    let beside = !own.cells(cx.root).is_empty() && few_fields(cx.root, own);
    let at = format!("{path}/{}", locate::escape(word));
    let body = word.clone();
    let mut changed = FormChange::default();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let width = kinds_width(ui, titles.iter().map(String::as_str));
        if let Some(index) = one_of(ui, cx, &choices, picked, path, width) {
            let (kind, held) = kinds[index];
            let lasts = crate::does::lasting(kind).and_then(|_| crate::does::row::fresh(kind));
            *value = lasts.unwrap_or_else(|| {
                let begins = schema::template(cx.root, held, cx.nearby());
                Value::Object(Map::from_iter([(kind.clone(), begins)]))
            });
            changed = FormChange::at(path);
        } else if let Some(body) = value.get_mut(body.as_str()).filter(|_| beside) {
            changed = own_fields(ui, cx, own, body, &at);
        }
    });
    if !beside && let Some(body) = value.get_mut(body.as_str()) {
        ui.add_space(2.0);
        changed |= self::value(ui, cx, held, body, &at);
    }
    Some(changed)
}

/// The union flattened into an object of `schema`: which variant it is, on a row that swaps the
/// fields of the one before for those of the one picked, and the picked one's fields.
pub(super) fn flattened(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let variants = schema::flattened_variants(cx.root, schema);
    let Some(field) = variants.first().map(|variant| variant.field.clone()) else {
        return FormChange::default();
    };
    let mut whole = value.clone();
    let mut changed = FormChange::default();
    let mut own = FormChange::default();
    let current = schema::variant_of(&variants, value);
    let beside = current.map(Own::of).filter(|own| few_fields(cx.root, *own));
    let label = schema::title(&field);
    FieldRow {
        label: &label,
        about: None,
        state: FieldState::Set { off: false },
        refused: None,
        width: None,
        room: cx.room,
    }
    .show(ui, |ui| {
        let at = format!("{path}/{field}");
        ui.horizontal_wrapped(|ui| {
            changed = variant(ui, cx, &variants, &mut whole, &at);
            if let Some(beside) = beside.filter(|_| !changed.is_some()) {
                own = own_fields(ui, cx, beside, value, path);
            }
        });
    });
    if changed.is_some()
        && let Some(old) = schema::variant_of(&variants, value)
        && let Some(fields) = value.as_object_mut()
    {
        for (name, _) in schema::properties(old.schema) {
            fields.remove(name);
        }
    }
    if changed.is_some()
        && let Some(fields) = value.as_object_mut()
        && let Value::Object(fresh) = whole
    {
        fields.extend(fresh);
        changed = FormChange::at(path);
    }
    changed |= own;
    if beside.is_none()
        && let Some(variant) = schema::variant_of(&variants, value)
    {
        changed |= object_without(ui, cx, variant.schema, value, path, &[field.as_str()]);
    }
    changed
}

/// Which of the alternatives `among` that no tag tells apart `value` is.
fn alternative(
    ui: &mut Ui,
    cx: &mut FormCx,
    among: &[&Value],
    value: &mut Value,
    path: &str,
) -> FormChange {
    if among.len() < 2 {
        return FormChange::default();
    }
    let titles: Vec<String> = among.iter().map(|schema| schema::told_as(schema)).collect();
    let choices: Vec<Choice> = titles
        .iter()
        .map(|title| Choice { title, about: None })
        .collect();
    let picked = among
        .iter()
        .position(|schema| schema::fits(cx.root, schema, value));
    let width = kinds_width(ui, titles.iter().map(String::as_str));
    let Some(index) = one_of(ui, cx, &choices, picked, path, width) else {
        return FormChange::default();
    };
    *value = schema::template(cx.root, among[index], cx.nearby());
    FormChange::at(path)
}
