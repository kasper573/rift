//! A value that is one of several shapes: which of them, and that shape's own fields.

use serde_json::Value;
use ui::controls;
use ui::egui::{self, Ui};
use ui::field::{Choice, FieldRow, FieldState};
use ui::theme;

use super::holes::variable_chip;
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
    if let Some(name) = schema::variable_held(value) {
        return variable(ui, cx, schema, value, &name, path);
    }
    match schema::kind(cx.root, schema) {
        SchemaKind::Union(variants) => variant(ui, cx, &variants, value, path),
        SchemaKind::Choice(among) => alternative(ui, cx, &among, value, path),
        _ => FormChange::default(),
    }
}

/// The fields the shape `value` has brings with it.
pub(super) fn body(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let schema = schema::non_null(cx.root, schema);
    if schema::variable_held(value).is_some() {
        return FormChange::default();
    }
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
        .any(|schema| !schema::is_var_fill(schema) && Holding::of(root, schema) != Holding::Row)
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
        .zip(variants)
        .map(|(title, variant)| Choice {
            title,
            about: schema::description(variant.schema),
        })
        .collect();
    let Some(index) = one_of(ui, cx, &choices, picked, path) else {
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
        changed = variant(ui, cx, &variants, &mut whole, &at);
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
    if let Some(variant) = schema::variant_of(&variants, value) {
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
        .zip(among)
        .map(|(title, schema)| Choice {
            title,
            about: schema::description(schema),
        })
        .collect();
    let picked = among
        .iter()
        .position(|schema| schema::fits(cx.root, schema, value));
    let Some(index) = one_of(ui, cx, &choices, picked, path) else {
        return FormChange::default();
    };
    *value = schema::template(cx.root, among[index], cx.nearby());
    FormChange::at(path)
}

/// The variable `name` standing in place of a value of one of the shapes of `schema`.
fn variable(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    name: &str,
    path: &str,
) -> FormChange {
    let shapes: Vec<&Value> = match schema::kind(cx.root, schema) {
        SchemaKind::Union(variants) => variants.iter().map(|variant| variant.schema).collect(),
        SchemaKind::Choice(among) => among,
        _ => Vec::new(),
    };
    let fixed: Vec<&Value> = shapes
        .into_iter()
        .filter(|schema| !schema::is_var_fill(schema))
        .collect();
    let kinds: Vec<String> = fixed
        .iter()
        .map(|schema| schema::told_as(schema).to_lowercase())
        .collect();
    let mut changed = FormChange::default();
    ui.horizontal(|ui| {
        let chip = variable_chip(ui, name)
            .on_hover_text("Filled by whoever runs it: press for a fixed value");
        if chip.clicked()
            && let Some(first) = fixed.first()
        {
            *value = schema::template(cx.root, first, cx.nearby());
            changed = FormChange::at(path);
        }
        ui.label(theme::muted(format!("variable · {}", kinds.join(" or "))).size(12.5));
    });
    changed
}
