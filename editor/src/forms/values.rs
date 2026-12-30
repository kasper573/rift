//! The control of one value, by what its type says it is.

use engine::core::audio::playback::SfxDef;
use engine::core::content::{AssetKind, ContentFile, GameText, SchemaMark};
use engine::core::vfx::VfxDef;
use engine::field;
use engine::systems::actor::skeleton::MoveName;
use engine::systems::area::sky::SkyCondition;
use engine::systems::area::{AreaDef, Place};
use engine::systems::attention::AttentionMark;
use engine::systems::dialogue::text::LineTakes;
use engine::systems::item::sounds::ItemSoundsDef;
use serde_json::{Map, Value};
use strum::VariantArray;
use ui::draft::{Typed, clear_draft, draft_of, typed};
use ui::egui::{self, Ui};
use ui::field::{self as control, Choice, FieldRoom};
use ui::glyph::{self, Mark};
use ui::input::{InputField, text_area};
use ui::{colour, controls, face, menu, theme, words};

use super::{
    CommittedText, FormAction, FormChange, FormCx, as_type, choices, counted, error_line, lists,
    name_in, object, several,
};
use crate::body_names::{self, MoveCoverage, NameKind};
use crate::keymap::EditorKey;
use crate::mentions;
use crate::project::Project;
use crate::relative::{is_relative, long_time, number_typed, time_typed};
use crate::schema::{self, SchemaKind};
use crate::{day, picker};

/// The control of `value` as its schema has it, with nothing a variable may fill in its place. A
/// condition of the sky stands over a strip of how much it holds through a day.
pub(super) fn plain(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    if !SchemaMark::SkyCondition.is_on(schema::non_null(cx.root, schema)) {
        return of_shape(ui, cx, schema, value, path);
    }
    ui.vertical(|ui| {
        let around = std::mem::replace(&mut cx.of_the_sky, true);
        let changed = of_shape(ui, cx, schema, value, path);
        cx.of_the_sky = around;
        if let Ok(when) = cx.project.reader().from_json::<SkyCondition>(value) {
            day::strip(ui, cx, &when);
        }
        changed
    })
    .inner
}

fn of_shape(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let field = schema;
    let schema = &*schema::bounded(field, schema::non_null(cx.root, field));
    if let Some(one) = schema::step_of(cx.root, field) {
        return at_each_step(ui, cx, &one, value, path);
    }
    if let Some(shape) = schema::all_counted_of(cx.root, field) {
        return counted::list(ui, cx, (field, &shape), value, path);
    }
    if let Some(shape) = schema::stack_of(cx.root, schema) {
        return counted::single(ui, cx, (schema, &shape), value, path);
    }
    if let Some(table) = schema::names_several(cx.root, field) {
        let table = table.to_owned();
        return lists::names_of_things(ui, cx, (field, &table), value, path);
    }
    if let Some(among) = schema::row_or_word(cx.root, schema) {
        let mut key = value.as_str().unwrap_or_default().to_owned();
        if picker::row_or_word(ui, cx, among, &mut key, path) {
            *value = Value::String(key);
            return FormChange::at(path);
        }
        return FormChange::default();
    }
    if let Some(changed) = super::parameters::shown(ui, cx, schema, value, path) {
        return changed;
    }
    if let Some(takes) = crate::does::taken_at(cx, path) {
        return crate::does::handed(ui, cx, &takes, schema, value, path);
    }
    if crate::does::field::takes(cx.root, schema) {
        return crate::does::field::any(ui, cx, field, value, path);
    }
    if SchemaMark::Line.is_on(schema) && (value.is_null() || value.is_string()) {
        let source = value.as_str().unwrap_or_default().to_owned();
        return match crate::does::line::line(ui, cx, path, &source, LineTakes::of(field)) {
            Some(typed) => {
                *value = Some(typed).filter(|typed| !typed.is_empty()).into();
                FormChange::at(path)
            }
            None => FormChange::default(),
        };
    }
    if value.is_null() && begins_with_a_press(cx.root, schema) {
        // Its type states nothing where it holds what it usually does, so a press that began it
        // there would leave nothing behind.
        if let Some(usual) = schema::usual(field)
            && !schema::takes_null(cx.root, field)
        {
            let mut held = usual.clone();
            let changed = plain(ui, cx, field, &mut held, path);
            if changed.is_some() {
                *value = held;
            }
            return changed;
        }
        let words = cx.said_while_empty().filter(|words| !words.is_empty());
        let words = words.unwrap_or_else(|| "none".to_owned());
        if control::unset(ui, &cx.name_at(path), &words, set_words(cx.root, schema)) {
            *value = schema::template(cx.root, field, cx.nearby());
            if value.is_null() {
                *value = schema::template(cx.root, schema, cx.nearby());
            }
            return FormChange::at(path);
        }
        return FormChange::default();
    }
    if let Some(kind) = geometry_of(schema) {
        return geometry(ui, cx, kind, value, path);
    }
    if SchemaMark::TimeOfDay.is_on(schema) {
        return as_type(ui, cx, value, path, |ui, cx, time| {
            day::pick_time(ui, cx, time, path)
        });
    }
    if SchemaMark::DayTimes.is_on(schema) {
        return as_type(ui, cx, value, path, |ui, cx, times| {
            day::times(ui, cx, times, path)
        });
    }
    if let Some(headings) = crate::does::heading_at(cx, path) {
        return heading(ui, cx, headings, value, path);
    }
    if let Some(marker) = schema::marker(schema) {
        if let Some(kind) = NameKind::of_mark(marker) {
            return named(ui, cx, kind, value, path);
        }
        match marker {
            SchemaMark::Table => return reference(ui, cx, schema, value, path),
            SchemaMark::Asset => return asset(ui, cx, schema, value, path),
            SchemaMark::AssetFolder => return letters(ui, cx, value, path),
            SchemaMark::Place => return place(ui, cx, value, path),
            SchemaMark::Color => return color(ui, cx, schema, value, path),
            SchemaMark::Role | SchemaMark::Attention => {
                return settings_word(ui, cx, marker, value, path);
            }
            _ => {}
        }
    }
    if let Some(cells) = schema::cells(cx.root, schema) {
        return together(ui, cx, &cells, value, path);
    }
    match schema::kind(cx.root, schema) {
        SchemaKind::Const(constant) => {
            if value != constant {
                *value = constant.clone();
            }
            ui.label(constant.as_str().unwrap_or_default());
            FormChange::default()
        }
        SchemaKind::Enum(_) => word(ui, cx, field, value, path),
        SchemaKind::Union(_) | SchemaKind::Choice(_) => {
            choices::pick_with_body(ui, cx, schema, value, path)
        }
        SchemaKind::Object => object(ui, cx, schema, value, path),
        SchemaKind::Array(items) => lists::items(ui, cx, schema, items, value, path),
        SchemaKind::Map(values) => {
            let keys = (schema::key_names(schema), schema::keyed_table(schema));
            lists::entries(ui, cx, values, keys, value, path)
        }
        SchemaKind::Text => text(ui, cx, value, path, TextBox::of(field)),
        SchemaKind::Integer => number(ui, cx, schema, value, path, true),
        SchemaKind::Number => number(ui, cx, schema, value, path, false),
        SchemaKind::Boolean => boolean(ui, cx, field, value, path),
        SchemaKind::Null | SchemaKind::Any => {
            control::refusal(ui, "Its kind doesn't say what this holds");
            FormChange::default()
        }
    }
}

/// Whether what `schema` describes has one control, whatever its shape as JSON.
pub(super) fn one_control(schema: &Value) -> bool {
    let sky = SchemaMark::SkyCondition.is_on(schema);
    let times = SchemaMark::TimeOfDay.is_on(schema) || SchemaMark::DayTimes.is_on(schema);
    let steps = SchemaMark::Steps.is_on(schema);
    sky || times || steps || geometry_of(schema).is_some() || schema::marker(schema).is_some()
}

/// Whether the value of `field` is a formula there is none of until it is typed on its line: one
/// that may be absent and states neither what it starts as nor what it is otherwise, so whatever
/// it began as by itself could change what the thing does.
pub(super) fn waits_to_be_typed(root: &Value, field: &Value) -> bool {
    let said = SchemaMark::Start.is_on(field) || schema::usual(field).is_some();
    schema::is_optional(field) && !said && crate::does::holds_a_formula(root, field)
}

/// Whether the value `schema` describes is made by a press, there being nothing to type or pick
/// while it is empty.
fn begins_with_a_press(root: &Value, schema: &Value) -> bool {
    if let Some(marker) = schema::marker(schema)
        && (NameKind::of_mark(marker).is_some()
            || matches!(
                marker,
                SchemaMark::Table | SchemaMark::Asset | SchemaMark::AssetFolder
            ))
    {
        return false;
    }
    one_control(schema) && !plain_value(root, schema)
        || schema::cells(root, schema).is_some()
        || matches!(schema::kind(root, schema), SchemaKind::Const(_))
}

/// What a value that begins with a press is called among the choices to set it.
fn set_words(root: &Value, schema: &Value) -> &'static str {
    match schema::marker(schema) {
        Some(SchemaMark::Color) => "a colour",
        Some(SchemaMark::TimeOfDay) => "a time",
        Some(SchemaMark::DayTimes) => "at times",
        Some(SchemaMark::Place) => "a place",
        _ if schema::cells(root, schema).is_some() => "set",
        _ => "yes",
    }
}

fn plain_value(root: &Value, schema: &Value) -> bool {
    let unmarked = match schema::marker(schema) {
        None | Some(SchemaMark::Unit | SchemaMark::Count | SchemaMark::Name | SchemaMark::Word) => {
            true
        }
        Some(_) => false,
    };
    unmarked
        && matches!(
            schema::kind(root, schema),
            SchemaKind::Text | SchemaKind::Integer | SchemaKind::Number | SchemaKind::Boolean
        )
}

/// The few values of a list that holds the same ones every time, side by side.
fn together(
    ui: &mut Ui,
    cx: &mut FormCx,
    cells: &[&Value],
    value: &mut Value,
    path: &str,
) -> FormChange {
    let mut held = value.as_array().cloned().unwrap_or_default();
    held.resize(cells.len(), Value::Null);
    let mut changed = FormChange::default();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let gaps = 6.0 * cells.len().saturating_sub(1) as f32;
        let room = ui.available_width() - gaps;
        let share = room / cells.len().max(1) as f32;
        let fixed: Vec<Option<f32>> = cells
            .iter()
            .map(|cell| width_of(cx.root, cell).map(|width| width.min(share)))
            .collect();
        let open = fixed.iter().filter(|width| width.is_none()).count().max(1);
        let rest = (room - fixed.iter().flatten().sum::<f32>()) / open as f32;
        for (index, (cell, held)) in cells.iter().zip(&mut held).enumerate() {
            let width = fixed[index].unwrap_or(rest);
            let size = egui::vec2(width, controls::CONTROL_HEIGHT);
            let layout = egui::Layout::top_down(egui::Align::Min);
            ui.allocate_ui_with_layout(size, layout, |ui| {
                ui.set_width(width);
                let around = cx.room;
                if width < super::PAGE_ROOM {
                    cx.room = FieldRoom::Narrow;
                }
                changed |= super::value(ui, cx, cell, held, &format!("{path}/{index}"));
                cx.room = around;
            });
        }
    });
    if changed.is_some() {
        *value = Value::Array(held);
    }
    for index in 0..cells.len() {
        error_line(ui, cx, &format!("{path}/{index}"));
    }
    changed
}

/// How wide the box of a field is, whatever it holds, or as wide as there is room.
pub(super) fn width_of(root: &Value, field: &Value) -> Option<f32> {
    let schema = schema::non_null(root, field);
    match geometry_of(schema) {
        Some(FieldGeometry::Pos) => return Some(150.0),
        Some(FieldGeometry::Rect) => return Some(210.0),
        None => {}
    }
    if let Some(one) = schema::step_of(root, field) {
        return width_of(root, &one);
    }
    if schema::names_several(root, field).is_some() {
        return None;
    }
    if schema::row_or_word(root, schema).is_some() {
        return Some(REFERENCE);
    }
    if let Some(marker) = schema::marker(schema) {
        let named = NameKind::of_mark(marker).is_some();
        match marker {
            SchemaMark::Table | SchemaMark::Asset | SchemaMark::AssetFolder => {
                return Some(REFERENCE);
            }
            SchemaMark::Color => return Some(COLOUR),
            SchemaMark::Role | SchemaMark::Attention => return Some(CHOICE),
            _ if named || SchemaMark::TimeOfDay.is_on(schema) => return Some(CHOICE),
            _ => {}
        }
    }
    let blank = schema::blank_words(root, field).map_or(0, |words| words.chars().count());
    match schema::kind(root, schema) {
        SchemaKind::Integer | SchemaKind::Number => {
            Some((blank as f32 * 7.0 + 24.0).clamp(NUMBER, REFERENCE))
        }
        SchemaKind::Boolean if SchemaMark::Ticked.is_on(field) => None,
        SchemaKind::Boolean => Some(control::YES_OR_NO),
        SchemaKind::Enum(_) => Some(CHOICE),
        _ => None,
    }
}

/// Whether `field` holds one number.
pub(super) fn is_number(root: &Value, field: &Value) -> bool {
    let schema = schema::non_null(root, field);
    let times = SchemaMark::TimeOfDay.is_on(schema) || SchemaMark::DayTimes.is_on(schema);
    !times
        && plain_value(root, schema)
        && matches!(
            schema::kind(root, schema),
            SchemaKind::Integer | SchemaKind::Number
        )
}

/// How wide the box of `field` is while nothing is chosen in it.
pub(super) fn unchosen_width(root: &Value, field: &Value) -> Option<f32> {
    let schema = schema::non_null(root, field);
    match schema::kind(root, schema) {
        SchemaKind::Union(_) | SchemaKind::Choice(_) if !one_control(schema) => Some(CHOICE),
        _ => width_of(root, field),
    }
}

/// Whether the control of `field` has no box that could say anything besides its answers.
pub(super) fn is_yes_or_no(root: &Value, field: &Value) -> bool {
    let schema = schema::non_null(root, field);
    matches!(schema::kind(root, schema), SchemaKind::Boolean)
}

/// Whether a press of the control of `field` opens a list to choose from.
pub(super) fn opens_a_list(root: &Value, field: &Value) -> bool {
    let schema = schema::non_null(root, field);
    if schema::names_several(root, field).is_some() || crate::does::field::typed_here(root, schema)
    {
        return false;
    }
    if schema::row_or_word(root, schema).is_some() {
        return true;
    }
    let marked = schema::marker(schema).is_some_and(|marker| {
        NameKind::of_mark(marker).is_some()
            || matches!(
                marker,
                SchemaMark::Table
                    | SchemaMark::Asset
                    | SchemaMark::AssetFolder
                    | SchemaMark::Role
                    | SchemaMark::Attention
            )
    });
    let picked = matches!(
        schema::kind(root, schema),
        SchemaKind::Enum(_) | SchemaKind::Union(_) | SchemaKind::Choice(_)
    );
    marked || schema::stack_of(root, schema).is_some() || picked && !one_control(schema)
}

/// The room beside a field: three numbers side by side, an expression and a text of several lines
/// take all of its row, and in a narrow column so does what is chosen by its name, one or several,
/// and again an expression and a text of several lines.
pub(super) fn room_of(cx: &FormCx, field: &Value) -> FieldRoom {
    let schema = schema::non_null(cx.root, field);
    let is_expression = crate::does::field::typed_here(cx.root, schema);
    let runs_on = SchemaMark::Prose.is_on(field);
    let spreads = runs_on || schema::cells(cx.root, schema).is_some_and(|cells| cells.len() > 2);
    // What picks the kind of thing stands on the line of the thing.
    let picks_a_thing = matches!(schema::kind(cx.root, schema), SchemaKind::Choice(among)
        if among.iter().any(|kind| width_of(cx.root, kind) == Some(REFERENCE)));
    match cx.room {
        FieldRoom::Page if spreads || is_expression || picks_a_thing => FieldRoom::Spread,
        FieldRoom::Narrow if names_things(cx.root, field) || is_expression || runs_on => {
            FieldRoom::Named
        }
        room => room,
    }
}

/// Whether the box of `field` shows the names of things.
fn names_things(root: &Value, field: &Value) -> bool {
    schema::names_several(root, field).is_some() || width_of(root, field) == Some(REFERENCE)
}

const NUMBER: f32 = 104.0;
/// The unit of a time.
const SECONDS: &str = "s";
const CHOICE: f32 = 190.0;
const REFERENCE: f32 = 260.0;
const COLOUR: f32 = 128.0;

/// The last name of the place `path` points to, as words.
pub(super) fn name_at(path: &str) -> String {
    let last = path.rsplit('/').next().unwrap_or(path);
    schema::title(several::without_shape(last)).to_lowercase()
}

/// What a box of text takes.
#[derive(Clone, Copy, Default)]
struct TextBox {
    /// Whether it is of several lines.
    runs_on: bool,
    /// Whether its words may name the game's things.
    names_things: bool,
}

impl TextBox {
    fn of(field: &Value) -> TextBox {
        TextBox {
            runs_on: SchemaMark::Prose.is_on(field),
            names_things: SchemaMark::Refers.is_on(field),
        }
    }
}

fn text(ui: &mut Ui, cx: &mut FormCx, value: &mut Value, path: &str, takes: TextBox) -> FormChange {
    let written = value.as_str().unwrap_or_default().to_owned();
    let project = cx.project;
    let held = if takes.names_things {
        mentions::shown(project, &written)
    } else {
        written.clone()
    };
    let hint = cx.said_while_empty().unwrap_or_default();
    let id = ui.id().with(path).with("text");
    let autofocus = std::mem::take(&mut cx.autofocus);
    let typed = boxed(ui, cx, id, &held, path, |ui, draft| {
        let box_id = id.with("box");
        let show = |ui: &mut Ui, draft: &mut String, holds: bool| {
            if takes.runs_on {
                return text_area(ui, box_id, draft, &hint, holds);
            }
            let field = InputField::new(draft).id(box_id).hint(&hint);
            let field = if holds { field.holds_focus() } else { field };
            field.show(ui)
        };
        let response = if takes.names_things {
            mentions::offering(ui, project, box_id, draft, show)
        } else {
            show(ui, draft, false)
        };
        if autofocus {
            response.request_focus();
        }
        response
    });
    let Some(typed) = typed else {
        return FormChange::default();
    };
    cx.state.accept(path);
    *value = Value::String(if takes.names_things {
        mentions::written(project, &typed, &written)
    } else {
        typed
    });
    FormChange::at(path)
}

/// Words players read edited as `text` edits them.
pub(crate) fn text_of(ui: &mut Ui, cx: &mut FormCx, text: &mut GameText, path: &str) -> FormChange {
    let mut json = Value::from(text.written());
    let takes = TextBox {
        names_things: true,
        ..TextBox::default()
    };
    let changed = self::text(ui, cx, &mut json, path, takes);
    error_line(ui, cx, path);
    if changed.is_some()
        && let Ok(typed) = cx.project.reader().from_json(&json)
    {
        *text = typed;
    }
    changed
}

/// A box typed into, which goes on showing what was refused until it is typed over or left with
/// the key that cancels: what was typed, once it was.
pub(crate) fn boxed(
    ui: &mut Ui,
    cx: &mut FormCx,
    id: egui::Id,
    held: &str,
    path: &str,
    show: impl FnOnce(&mut Ui, &mut String) -> egui::Response,
) -> Option<String> {
    kept_typed(ui, cx, id, held, path, |ui, draft, refused| {
        let boxed = ui.scope(|ui| show(ui, draft));
        if refused {
            control::refuse(ui, boxed.response.rect);
        }
        boxed.inner
    })
}

/// As [`boxed`], for a box that is told whether what it holds was refused and says so itself.
pub(crate) fn kept_typed(
    ui: &mut Ui,
    cx: &mut FormCx,
    id: egui::Id,
    held: &str,
    path: &str,
    show: impl FnOnce(&mut Ui, &mut String, bool) -> egui::Response,
) -> Option<String> {
    if let Some(gone) = cx.state.gone_from(path, held) {
        if draft_of(ui, id).is_some_and(|draft| draft == gone) {
            clear_draft(ui, id);
        }
        // What was wrong is told by more of the page than its box.
        ui.ctx().request_repaint();
    }
    let refused = cx.state.typed.get(path).map(|refused| refused.text.clone());
    let shown = refused.as_deref().unwrap_or(held);
    let mut drawn = None;
    let ended = typed(ui, id, shown, |ui, draft| {
        let response = show(ui, draft, refused.is_some());
        drawn = Some(response.clone());
        response
    });
    // The reason was about the text that was refused, not about what is typed in its place.
    if refused.is_some() && draft_of(ui, id).is_some_and(|draft| draft != shown) {
        cx.state.accept(path);
        ui.ctx().request_repaint();
    }
    if refused.is_some()
        && let Some(drawn) = drawn
        && cx.state.confirmed.take_if(|last| last == path).is_some()
    {
        drawn.request_focus();
    }
    match ended {
        Typed::Cancelled => {
            cx.state.accept(path);
            None
        }
        Typed::Committed(text) => {
            let confirmed = ui.input(|input| EditorKey::Confirm.pressed(input));
            cx.state.confirmed = confirmed.then(|| path.to_owned());
            cx.state.committed = Some(CommittedText {
                at: path.to_owned(),
                text: text.clone(),
                over: held.to_owned(),
            });
            Some(text)
        }
        Typed::Pending => None,
    }
}

/// What the draft of the number at `path` typed in `ui` is kept under.
pub(super) fn number_id(ui: &Ui, path: &str) -> egui::Id {
    ui.id().with(path).with("number")
}

pub(super) fn number(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
    whole: bool,
) -> FormChange {
    let before = value.as_f64();
    let seconds = SchemaMark::Unit.text_on(schema) == Some(SECONDS);
    let long = before.filter(|_| seconds).and_then(long_time);
    // A long time says its own unit.
    let unit = SchemaMark::Unit.text_on(schema).filter(|_| long.is_none());
    let unit = unit.map(str::to_owned);
    let held = long.or_else(|| before.map(words::figure));
    let held = held.unwrap_or_default();
    let hint = cx.said_while_empty().unwrap_or_default();
    let id = number_id(ui, path);
    let autofocus = std::mem::take(&mut cx.autofocus);
    let typed = boxed(ui, cx, id, &held, path, |ui, draft| {
        let mut field = InputField::new(draft).hint(&hint);
        if let Some(unit) = &unit {
            field = field.unit(unit);
        }
        let response = field.show(ui);
        if autofocus {
            response.request_focus();
        }
        response
    });
    let Some(typed) = typed else {
        return FormChange::default();
    };
    // What stood there and was typed again is no edit, though it reads as one: a box that holds
    // -10 would take ten more off.
    if typed.trim() == held {
        cx.state.accept(path);
        return FormChange::default();
    }
    if typed.trim().is_empty() {
        cx.state.accept(path);
        *value = Value::Null;
        return FormChange::at(path);
    }
    let typed = match time_typed(&typed).filter(|_| seconds) {
        Some(seconds) => seconds.to_string(),
        None => typed,
    };
    if cx.several.is_some() && is_relative(&typed) {
        let worked = cx.work_on_each(path, &typed, None, (&schema::Bounds::of(schema), whole));
        return match worked {
            Ok(()) => {
                cx.state.accept(path);
                FormChange::at(path)
            }
            Err(reason) => {
                cx.state.refuse(path, typed, reason);
                ui.ctx().request_repaint();
                FormChange::default()
            }
        };
    }
    match number_typed(&typed, before, whole) {
        Some(number) => match schema::Bounds::of(schema).refuse(number) {
            None => {
                cx.state.accept(path);
                if before == Some(number) {
                    return FormChange::default();
                }
                *value = if whole {
                    Value::from(number as i64)
                } else {
                    Value::from(number)
                };
                return FormChange::at(path);
            }
            Some(reason) => cx.state.refuse(path, typed, reason),
        },
        None => {
            let wanted = if whole { "an integer" } else { "a float" };
            cx.state.refuse(path, typed, format!("must be {wanted}"));
        }
    }
    ui.ctx().request_repaint();
    FormChange::default()
}

/// The box of the number `schema` describes, as wide as a number's box in a row, for what draws
/// the rest of its field itself.
pub(crate) fn number_box(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let whole = matches!(schema::kind(cx.root, schema), SchemaKind::Integer);
    let boxed = ui.scope(|ui| {
        ui.set_max_width(NUMBER.min(ui.available_width()));
        number(ui, cx, schema, value, path, whole)
    });
    boxed.inner
}

/// A number told at every step: one box for all of them, or each in its order where they differ.
fn at_each_step(
    ui: &mut Ui,
    cx: &mut FormCx,
    one: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let whole = matches!(schema::kind(cx.root, one), SchemaKind::Integer);
    let Some(each) = value.as_array() else {
        return number(ui, cx, one, value, path, whole);
    };
    let each = each.iter().filter_map(Value::as_f64);
    let each: Vec<String> = each.map(words::figure).collect();
    let held = each.join(", ");
    let unit = SchemaMark::Unit.text_on(one).map(str::to_owned);
    let id = ui.id().with(path).with("each step");
    let typed = boxed(ui, cx, id, &held, path, |ui, draft| {
        let field = InputField::new(draft);
        match &unit {
            Some(unit) => field.unit(unit).show(ui),
            None => field.show(ui),
        }
    });
    let Some(typed) = typed else {
        return FormChange::default();
    };
    let read: Option<Vec<Value>> = typed
        .split(',')
        .map(|number| Some(Value::from(number_typed(number, None, whole)?)))
        .collect();
    let Some(read) = read else {
        cx.state.refuse(
            path,
            typed,
            "must be numbers, a comma between them".to_owned(),
        );
        return FormChange::default();
    };
    cx.state.accept(path);
    let told = match read.as_slice() {
        [all] => all.clone(),
        _ => Value::Array(read),
    };
    if told == *value {
        return FormChange::default();
    }
    *value = told;
    FormChange::at(path)
}

pub fn metres(value: f64) -> String {
    words::with_minus((value * 1000.0).round() / 1000.0)
}

/// A yes or no, showing its usual answer faintly while it has none of its own.
fn boolean(
    ui: &mut Ui,
    cx: &mut FormCx,
    field: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let stands = standing_in(ui, value, schema::usual(field));
    if let Some(says) = SchemaMark::Ticked.text_on(field) {
        let mut on = stands.and_then(Value::as_bool).unwrap_or_default();
        let tick = controls::check(ui, &mut on, says);
        if std::mem::take(&mut cx.autofocus) {
            tick.request_focus();
        }
        if !tick.changed() {
            return FormChange::default();
        }
        *value = on.then_some(true).into();
        return FormChange::at(path);
    }
    let stands = stands.and_then(Value::as_bool);
    let (response, pressed) = control::yes_or_no(ui, &cx.name_at(path), stands);
    if std::mem::take(&mut cx.autofocus) {
        response.request_focus();
    }
    match pressed {
        Some(pressed) => {
            *value = Value::Bool(pressed);
            FormChange::at(path)
        }
        None => FormChange::default(),
    }
}

/// What a choice shows picked: what `value` holds, or faintly the `usual` where it holds nothing.
fn standing_in<'v>(ui: &mut Ui, value: &'v Value, usual: Option<&'v Value>) -> Option<&'v Value> {
    if !value.is_null() {
        return Some(value);
    }
    let usual = usual?;
    ui.multiply_opacity(control::INHERITED);
    Some(usual)
}

/// One of the words `field` lists.
fn word(ui: &mut Ui, cx: &mut FormCx, field: &Value, value: &mut Value, path: &str) -> FormChange {
    let schema = schema::non_null(cx.root, field);
    let mut words = schema::words_of(cx.root, schema);
    words.retain(|word| {
        value.as_str() == Some(word.as_str()) || crate::does::can_stand(cx, path, word)
    });
    let titles: Vec<String> = words
        .iter()
        .map(|word| schema::called(cx.root, schema, word))
        .collect();
    let choices: Vec<Choice> = titles
        .iter()
        .map(|title| Choice { title, about: None })
        .collect();
    let stands = standing_in(ui, value, schema::usual(field)).and_then(Value::as_str);
    let picked = words.iter().position(|word| stands == Some(word));
    match one_of(ui, cx, &choices, picked, path, CHOICE) {
        Some(index) => {
            *value = Value::String(words[index].clone());
            FormChange::at(path)
        }
        None => FormChange::default(),
    }
}

/// The choice of one of `choices` the engine fixes, in a dropdown `width` wide.
pub(super) fn one_of(
    ui: &mut Ui,
    cx: &mut FormCx,
    choices: &[Choice],
    picked: Option<usize>,
    path: &str,
    width: f32,
) -> Option<usize> {
    let name = cx.name_at(path);
    let shown = match picked {
        Some(picked) => egui::RichText::new(choices[picked].title),
        None => theme::muted(cx.chosen_words()),
    };
    let width = ui.available_width().min(width);
    let (response, pressed) = ui
        .push_id(path, |ui| {
            control::dropdown(ui, &name, shown, width, choices, picked)
        })
        .inner;
    if std::mem::take(&mut cx.autofocus) {
        response.request_focus();
    }
    pressed
}

/// A colour for `value`: its swatch, which opens a picker, and its channels as `#rrggbb`, typed
/// or pasted, with an alpha channel after them unless `schema` holds three only.
fn color(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let schema = schema::non_null(cx.root, schema);
    let (least, most) = schema::channels(schema);
    as_type(ui, cx, value, path, |ui, cx, held: &mut Vec<u8>| {
        let mut rgba = [0, 0, 0, u8::MAX];
        for (channel, held) in rgba.iter_mut().zip(held.iter()) {
            *channel = *held;
        }
        let changed = coloured(ui, cx, &mut rgba, most > 3, path);
        if changed.is_some() {
            let written = if rgba[3] == u8::MAX { least } else { most };
            *held = rgba[..written].to_vec();
        }
        changed
    })
}

fn coloured(
    ui: &mut Ui,
    cx: &mut FormCx,
    rgba: &mut [u8; 4],
    clear: bool,
    path: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    ui.horizontal(|ui| {
        let moved = if clear {
            colour::clear(ui, path, rgba)
        } else {
            let mut rgb = [rgba[0], rgba[1], rgba[2]];
            let moved = colour::solid(ui, path, &mut rgb);
            rgba[..3].copy_from_slice(&rgb);
            moved
        };
        if moved {
            changed = FormChange::at(path);
        }
        let held = colour::hex(*rgba);
        let id = ui.id().with(path).with("hex");
        let typed = boxed(ui, cx, id, &held, path, |ui, draft| {
            InputField::new(draft).show(ui)
        });
        let Some(typed) = typed else {
            return;
        };
        match colour::from_hex(&typed).filter(|read| clear || read[3] == u8::MAX) {
            Some(read) => {
                cx.state.accept(path);
                *rgba = read;
                changed = FormChange::at(path);
            }
            None => {
                let reason = "must be a colour, as #rrggbb".to_owned();
                cx.state.refuse(path, typed, reason);
            }
        }
    });
    changed
}

fn reference(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let table = schema::table_of(schema).unwrap_or_default().to_owned();
    let mut key = value.as_str().unwrap_or_default().to_owned();
    if reference_or_input(ui, cx, (&table, &[]), &mut key, path) {
        *value = Value::String(key);
        return FormChange::at(path);
    }
    FormChange::default()
}

/// The thing of `table` a value names by `key`, or one of the `inputs` that name one: whether
/// another was picked.
pub(crate) fn reference_or_input(
    ui: &mut Ui,
    cx: &mut FormCx,
    (table, inputs): (&str, &[&str]),
    key: &mut String,
    path: &str,
) -> bool {
    let sound = sound_of(cx, table, key);
    let mut changed = false;
    if cx.takes_wait(path) {
        cx.autofocus = true;
    }
    let plays_effect = table == VfxDef::TABLE && !key.is_empty();
    if sound.is_none() && !plays_effect {
        return picker::row_or_input(ui, cx, (table, inputs), key, path);
    }
    let said = format!("Play {}", name_in(cx.project, table, key));
    let play = |ui: &mut Ui, cx: &mut FormCx, key: &str| match &sound {
        Some(sound) => {
            let play = glyph::button(ui, Mark::Play, 22.0, theme::MUTED, &said);
            if play.clicked() {
                cx.actions.push(FormAction::Hear(sound.clone()));
            }
        }
        None => {
            let id = ui.id().with(("plays", path));
            cx.state.played.button(ui, id, key, &said);
        }
    };
    if cx.in_a_cell {
        ui.horizontal(|ui| {
            ui.scope(|ui| {
                ui.set_max_width(ui.available_width() - PLAYS);
                changed = picker::row_or_input(ui, cx, (table, inputs), key, path);
            });
            play(ui, cx, key);
        });
    } else {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            play(ui, cx, key);
            changed = picker::row_or_input(ui, cx, (table, inputs), key, path);
        });
    }
    changed
}

/// The room of the mark that plays what a box holds, beside it.
const PLAYS: f32 = 28.0;

/// The heading a thing is listed under, where `headings` says things of its kind hold theirs.
fn heading(
    ui: &mut Ui,
    cx: &mut FormCx,
    headings: (&'static str, &'static str),
    value: &mut Value,
    path: &str,
) -> FormChange {
    let mut held = value.as_str().unwrap_or_default().to_owned();
    let picked = ui.scope(|ui| {
        ui.set_max_width(REFERENCE.min(ui.available_width()));
        picker::heading(ui, cx, headings, &mut held, path)
    });
    if picked.inner {
        *value = Value::String(held);
        return FormChange::at(path);
    }
    FormChange::default()
}

/// The sound heard for the thing of `table` at `key`, where it is one or a set of them: of a set,
/// the one an item makes as it is picked up.
fn sound_of(cx: &FormCx, table: &str, key: &str) -> Option<String> {
    match table {
        _ if key.is_empty() => None,
        SfxDef::TABLE => Some(key.to_owned()),
        ItemSoundsDef::TABLE => {
            let set = cx.project.read::<ItemSoundsDef>(key).ok()?;
            cx.project.reader().path_of(set.pick_up).map(str::to_owned)
        }
        _ => None,
    }
}

fn asset(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let Some(kind) = SchemaMark::Asset
        .text_on(schema)
        .and_then(|kind| kind.parse::<AssetKind>().ok())
    else {
        return FormChange::default();
    };
    let mut file = value.as_str().unwrap_or_default().to_owned();
    if picker::asset_of(ui, cx, kind, &mut file, path) {
        *value = Value::String(file);
        return FormChange::at(path);
    }
    FormChange::default()
}

/// The folder of the clips of a set of letters.
fn letters(ui: &mut Ui, cx: &mut FormCx, value: &mut Value, path: &str) -> FormChange {
    let mut folder = value.as_str().unwrap_or_default().to_owned();
    if picker::letters_of(ui, cx, &mut folder, path) {
        *value = Value::String(folder);
        return FormChange::at(path);
    }
    FormChange::default()
}

/// A name a body knows, picked from those there are: a move some body plays, or a clip, a joint or a
/// piece of the body the form is about. A name that is none of them is shown as refused.
fn named(
    ui: &mut Ui,
    cx: &mut FormCx,
    kind: NameKind,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let row = cx.row_table.as_deref().zip(cx.row_key.as_deref());
    let Some(choices) = cx
        .content
        .as_ref()
        .and_then(|content| body_names::choices(content, kind, row, path))
    else {
        return text(ui, cx, value, path, TextBox::default());
    };
    let current = value.as_str().unwrap_or_default().to_owned();
    let chosen = choices.iter().find(|choice| choice.name == current);
    let playing = cx
        .content
        .as_ref()
        .filter(|_| kind == NameKind::Move && !current.is_empty())
        .map(|content| body_names::coverage(content, &MoveName::new(&current)));
    let played = playing.as_deref().is_some_and(|bodies| {
        let mut cells = bodies.iter().flat_map(|body| &body.cells);
        cells.any(|(_, _, own)| *own)
    });
    let mut picked = current.clone();
    let shown = if current.is_empty() {
        theme::muted(cx.chosen_words())
    } else if chosen.is_some() || played {
        egui::RichText::new(&current)
    } else {
        egui::RichText::new(&current).color(theme::DANGER)
    };
    let combo = controls::combo(ui.id().with(path).with("named"))
        .named(cx.name_at(path))
        .width(ui.available_width().min(CHOICE))
        .truncate()
        .stays_open()
        .selected_text(shown)
        .show_ui(ui, |ui| {
            let search = menu::search(ui, ui.id(), choices.len());
            let mut takes_first = search.entered;
            let found = search.found(choices.iter().map(|choice| &choice.name));
            for choice in found.into_iter().map(|place| &choices[place]) {
                let entry = ui
                    .selectable_label(choice.name == current, &choice.name)
                    .on_hover_text(&choice.note);
                if std::mem::take(&mut takes_first) || entry.clicked() {
                    picked.clone_from(&choice.name);
                    ui.close();
                }
            }
        });
    if std::mem::take(&mut cx.autofocus) {
        combo.response.request_focus();
    }
    match (chosen, &playing) {
        (_, Some(playing)) if played => bodies_playing(ui, cx, &current, playing, path),
        (Some(choice), _) if kind == NameKind::Gesture => {
            ui.label(face::small_faint(format!(
                "Played by {}. Other bodies stand still.",
                choice.note
            )));
        }
        (chosen, _) if !current.is_empty() && (chosen.is_none() || kind == NameKind::Move) => {
            let why = match kind {
                NameKind::Move | NameKind::Gesture | NameKind::Play => "No body plays this.",
                NameKind::Clip => "None of the body's files holds this clip.",
                NameKind::Joint => "The body has no such joint.",
                NameKind::Group => "The body has no such group of pieces.",
                NameKind::Piece => "The body has no such piece.",
                NameKind::Region => "None of the body's pieces covers this.",
                NameKind::Slot => "The body has no such slot.",
                NameKind::Tint => "The body has no such paint.",
                NameKind::LookOption => "Players can't choose this of the body.",
            };
            control::refusal(ui, why);
        }
        _ => {}
    }
    if picked != current {
        *value = Value::String(picked);
        return FormChange::at(path);
    }
    FormChange::default()
}

/// How many bodies play something of their own for the move `asked`, named in the field at
/// `path`, and unfolded what each of them plays for it, always and in each of its stances:
/// `coverage`.
fn bodies_playing(
    ui: &mut Ui,
    cx: &mut FormCx,
    asked: &str,
    coverage: &[MoveCoverage],
    path: &str,
) {
    let own = |body: &&MoveCoverage| body.cells.iter().any(|(_, _, own)| *own);
    let playing = coverage.iter().filter(own).count();
    ui.label(face::small_faint(format!(
        "{playing} of {} bodies play {asked}. The others play their attack.",
        coverage.len()
    )));
    let folds = format!("{}/each body", cx.folds_at(path));
    let open = cx.state.unfolded.contains(&folds);
    let said = "What each body plays";
    let line = controls::pressable(ui, |ui| {
        ui.horizontal(|ui| {
            let mark = if open {
                Mark::CaretDown
            } else {
                Mark::CaretRight
            };
            glyph::show(ui, mark, 11.0, theme::FAINT);
            ui.add(egui::Label::new(face::small_faint(said)).selectable(false));
        });
    });
    let line = line
        .response
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    line.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, said)
    });
    if line.clicked() {
        cx.state.turn(&folds, open);
    }
    if !open {
        return;
    }
    for body in coverage {
        ui.label(face::small(&body.body).strong());
        for (stance, clips, own) in &body.cells {
            let plays = format!("{stance} → {clips}");
            ui.label(if *own {
                face::small(&plays)
            } else {
                face::small_faint(&plays).italics()
            });
        }
    }
}

/// The words the settings name things by that a field of `marker` picks among, each with what it is
/// called: the roles an account may hold, or the marks put over heads.
pub(super) fn settings_words(
    project: &Project,
    marker: SchemaMark,
) -> Option<Vec<(String, String)>> {
    let settings = project.settings().ok()?;
    match marker {
        SchemaMark::Role => {
            let roles = settings.roles.iter();
            Some(
                roles
                    .map(|role| (role.word.0.clone(), role.name.clone()))
                    .collect(),
            )
        }
        SchemaMark::Attention => {
            let slots = AttentionMark::VARIANTS.iter().map(|&mark| {
                let word: &str = mark.into();
                (word.to_owned(), schema::title(word))
            });
            let own = settings.interface.own_marks.iter();
            let own = own.map(|(word, mark)| (word.clone(), mark.name.to_string()));
            Some(own.chain(slots).collect())
        }
        _ => None,
    }
}

/// One of the settings' own words, picked by what it is called.
fn settings_word(
    ui: &mut Ui,
    cx: &mut FormCx,
    marker: SchemaMark,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let words = settings_words(cx.project, marker).unwrap_or_default();
    let choices: Vec<Choice> = words
        .iter()
        .map(|(_, title)| Choice { title, about: None })
        .collect();
    let held = value.as_str().unwrap_or_default().to_owned();
    let picked = words.iter().position(|(word, _)| *word == held);
    let shown = match picked {
        Some(at) => egui::RichText::new(&words[at].1),
        None if held.is_empty() => theme::muted(cx.chosen_words()),
        None => egui::RichText::new(&held).color(theme::DANGER),
    };
    let width = ui.available_width().min(CHOICE);
    let (_, pressed) = ui
        .push_id(path, |ui| {
            control::dropdown(ui, &cx.name_at(path), shown, width, &choices, picked)
        })
        .inner;
    if picked.is_none() && !held.is_empty() {
        let refused = match marker {
            SchemaMark::Role => "no role of the game's settings",
            _ => "no mark of the game's settings",
        };
        control::refusal(ui, refused);
    }
    match pressed {
        Some(at) => {
            *value = Value::String(words[at].0.clone());
            FormChange::at(path)
        }
        None => FormChange::default(),
    }
}

/// A place of the world: its area, and where in it, typed or pointed at.
fn place(ui: &mut Ui, cx: &mut FormCx, value: &mut Value, path: &str) -> FormChange {
    let mut changed = FormChange::default();
    let within = field!(Place, area);
    let held = value.pointer(within).and_then(Value::as_str);
    let mut area = held.unwrap_or_default().to_owned();
    if picker::row(
        ui,
        cx,
        AreaDef::TABLE,
        &mut area,
        &format!("{path}{within}"),
    ) {
        let mut leads = value.clone();
        if let Some(held) = leads.pointer_mut(within) {
            *held = Value::String(area);
        }
        match cx.nearby().stands(&leads) {
            Some((place, area)) => {
                cx.seek_ground(path, area, place.at, None);
                cx.state.leads_to = Some(leads);
            }
            None => {
                *value = leads;
                changed = FormChange::at(path);
            }
        }
    }
    if let Some(found) = cx.ground_found(path)
        && let Some(leads) = cx.state.leads_to.take()
    {
        let nearby = cx.nearby();
        let stands = nearby.stands(&leads).zip(found);
        let stands = stands.map(|((place, _), at)| Place::ground(place.area, at));
        let written = stands.and_then(|place| nearby.written(place));
        *value = written.unwrap_or(leads);
        changed = FormChange::at(path);
    }
    changed |= geometry(ui, cx, FieldGeometry::Pos, value, path);
    if cx.several.is_none() && controls::button(ui, "Pick on the map").clicked() {
        cx.actions.push(FormAction::PickPlace {
            path: path.to_owned(),
            area: (value.pointer(within).and_then(Value::as_str)).map(str::to_owned),
        });
    }
    changed
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FieldGeometry {
    Pos,
    Rect,
}

pub(super) fn geometry_of(schema: &Value) -> Option<FieldGeometry> {
    if SchemaMark::Pos.is_on(schema) {
        Some(FieldGeometry::Pos)
    } else if SchemaMark::Rect.is_on(schema) {
        Some(FieldGeometry::Rect)
    } else {
        None
    }
}

/// The numbers of a point or a rectangle on the ground in one box, a comma between them.
pub(super) fn geometry(
    ui: &mut Ui,
    cx: &mut FormCx,
    kind: FieldGeometry,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let names: &[&str] = match kind {
        FieldGeometry::Pos => &["x", "y"],
        FieldGeometry::Rect => &["x", "y", "w", "h"],
    };
    let number = |name: &&str| value.get(*name).and_then(Value::as_f64).unwrap_or_default();
    let before: Vec<f64> = names.iter().map(number).collect();
    let shown: Vec<String> = before.iter().copied().map(words::figure).collect();
    let held = match shown.as_slice() {
        [x, y, w, h] => format!("{x}, {y} · {w} × {h}"),
        shown => shown.join(", "),
    };
    let id = ui.id().with(path).with("geometry");
    let typed = boxed(ui, cx, id, &held, path, |ui, draft| {
        InputField::new(draft).unit("m").show(ui)
    });
    let Some(typed) = typed else {
        return FormChange::default();
    };
    let numbers: Vec<f64> = typed
        .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .filter_map(|part| part.parse().ok())
        .collect();
    if numbers.len() != names.len() {
        let reason = format!("must be {} numbers, like {held}", names.len());
        cx.state.refuse(path, typed, reason);
        return FormChange::default();
    }
    cx.state.accept(path);
    if numbers == before {
        return FormChange::default();
    }
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    if let Some(fields) = value.as_object_mut() {
        for (name, number) in names.iter().zip(numbers) {
            fields.insert((*name).to_owned(), Value::from(number));
        }
    }
    FormChange::at(path)
}
