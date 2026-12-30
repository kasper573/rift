//! The routines a thing shares with others: which, and what it fills in of what each asks for.

use engine::core::content::{ContentFile, locate};
use engine::core::script::{Ask, Behaviour, RoutineDef, RoutineUse, Takes, VariableType};
use engine::{field, field_name};
use serde_json::{Map, Value};
use ui::egui::{self, Ui};
use ui::list_row::RowMarks;
use ui::{controls, face};

use crate::forms::{self, AbsentPart, FieldOf, FormChange, FormCx};
use crate::names::in_words;
use crate::picker;
use crate::schema::{self, SchemaKind};
use crate::shown::{self, ShownList, ShownListRow};

const ROUTINES: &str = field_name!(Behaviour, routines);
const NAMES: &str = field_name!(RoutineUse, routine);
const WITH: &str = field_name!(RoutineUse, with);

/// How wide the box that names a routine is at most, so that what it asks for stands beside it.
const ROUTINE_WIDTH: f32 = 240.0;
/// How wide the box of an expression a routine asks for is at least, where it stands on a line with
/// others.
const LEAST_EXPRESSION: f32 = 240.0;

/// Has the row `used` share `routine` in place of the one it shares: what it is filled in with
/// stays where the new one asks for the same.
pub(super) fn share_instead(cx: &FormCx, used: &mut Value, routine: &str) {
    let Some(used) = used.as_object_mut() else {
        return;
    };
    let before = used.get(NAMES).and_then(Value::as_str).unwrap_or_default();
    let before = cx.project.read::<RoutineDef>(before).ok();
    let now = cx.project.read::<RoutineDef>(routine).ok();
    if let Some(filled) = used.get_mut(WITH).and_then(Value::as_object_mut) {
        filled.retain(|input, _| {
            let takes = |ask: Option<&Ask>| ask.map(|ask| ask.takes);
            let was = takes(before.as_ref().and_then(|before| before.asks.get(input)));
            was.is_some() && was == takes(now.as_ref().and_then(|now| now.asks.get(input)))
        });
        if filled.is_empty() {
            used.shift_remove(WITH);
        }
    }
    used.insert(NAMES.to_owned(), Value::String(routine.to_owned()));
}

/// What the `routine` a thing shares at `at` asks for, each under its name with the box this
/// thing fills it in, in the row `used` holds.
pub(super) fn asked(
    ui: &mut Ui,
    cx: &mut FormCx,
    (used, at): (&mut Value, &str),
    routine: &str,
    filled: &Value,
) -> FormChange {
    let mut changed = FormChange::default();
    let Ok(asks) = cx.project.read::<RoutineDef>(routine) else {
        return changed;
    };
    for (input, ask) in &asks.asks {
        let label = egui::WidgetText::from(face::secondary(in_words(input)));
        let label = label.into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        let least = match ask.takes.table() {
            Some(_) => ROUTINE_WIDTH,
            None => LEAST_EXPRESSION,
        };
        let needs = label.size().x + ui.spacing().item_spacing.x + least;
        let begins_line = ui.cursor().left() <= ui.max_rect().left();
        if !begins_line && ui.available_size_before_wrap().x < needs {
            ui.end_row();
            ui.set_row_height(controls::CONTROL_HEIGHT);
        }
        ui.label(label);
        let input_at = format!("{at}/{WITH}/{}", locate::escape(input));
        let mut held = used
            .get(WITH)
            .and_then(|with| with.get(input.as_str()))
            .cloned()
            .unwrap_or(Value::Null);
        let edited = ui
            .scope(|ui| {
                let width = ui.available_size_before_wrap().x;
                ui.set_max_width(match ask.takes.table() {
                    Some(_) => ROUTINE_WIDTH.min(width),
                    None => width,
                });
                ui.vertical(|ui| {
                    let edited = handed(ui, cx, &ask.takes, filled, &mut held, &input_at);
                    forms::error_line(ui, cx, &input_at);
                    edited
                })
                .inner
            })
            .inner;
        if edited.is_some()
            && let Some(used) = used.as_object_mut()
        {
            let filled = used
                .entry(WITH.to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(filled) = filled.as_object_mut() {
                if held.is_null() {
                    filled.shift_remove(input.as_str());
                } else {
                    filled.insert(input.clone(), held);
                }
            }
            changed |= FormChange::at(&input_at);
        }
    }
    changed
}

/// The box of what an input that `takes` something is filled with, `filled` being the shape of
/// whatever may fill one.
pub(crate) fn handed(
    ui: &mut Ui,
    cx: &mut FormCx,
    takes: &Takes,
    filled: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    if let Some(table) = takes.table() {
        let mut key = value.as_str().unwrap_or_default().to_owned();
        if !picker::row(ui, cx, table, &mut key, path) {
            return FormChange::default();
        }
        *value = Some(key).filter(|key| !key.is_empty()).into();
        return FormChange::at(path);
    }
    let taken = Some(takes.ty().filled_with());
    match takes.ty() {
        VariableType::Place => {
            let around = std::mem::replace(&mut cx.decided, taken);
            let changed = super::field::any(ui, cx, filled, value, path);
            cx.decided = around;
            changed
        }
        _ => super::field::line(ui, cx, (None, taken, false), value, path),
    }
}

/// The shape of what fills an input of a routine, `routines` being that of the list of those a
/// thing shares.
pub(super) fn filled_of<'a>(root: &'a Value, routines: &'a Value) -> &'a Value {
    let row = schema::item_of(root, routines).unwrap_or(&Value::Null);
    let with = schema::property(schema::non_null(root, row), WITH);
    match schema::kind(root, schema::non_null(root, with)) {
        SchemaKind::Map(filled) => filled,
        _ => &Value::Null,
    }
}

/// A row of the routines a thing shares that names the one at `path`.
pub(super) fn sharing(path: &str) -> Value {
    Value::Object(Map::from_iter([(NAMES.to_owned(), path.into())]))
}

/// The routines the thing `value` at `path` of the page shares, under a title of their own while
/// it shares any: each one row, which it is with what this thing fills its inputs with. The row
/// `apart` stands elsewhere on the page.
pub(super) fn routines(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &Value,
    value: &mut Value,
    path: &str,
    apart: Option<usize>,
) -> FormChange {
    let listed = shared(value).len() - usize::from(apart.is_some());
    let Some(fields) = value.as_object_mut().filter(|_| listed > 0) else {
        return FormChange::default();
    };
    let filled = filled_of(cx.root, shape);
    let list_at = format!("{path}{}", field!(Behaviour, routines));
    let field = FieldOf {
        name: ROUTINES,
        schema: shape,
        required: false,
    };
    forms::own_card(ui, cx, (field, true), fields, &list_at, |ui, cx, held| {
        let mut rows = held.as_array().cloned().unwrap_or_default();
        let changed = shared_rows(ui, cx, (&mut rows, apart), filled, &list_at);
        if changed.is_some() {
            *held = Some(rows).filter(|rows| !rows.is_empty()).into();
        }
        changed
    })
}

fn shared_rows(
    ui: &mut Ui,
    cx: &mut FormCx,
    (rows, apart): (&mut Vec<Value>, Option<usize>),
    filled: &Value,
    list_at: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    let mut told = Vec::new();
    let mut gone = None;
    for (index, used) in rows.iter_mut().enumerate() {
        if apart == Some(index) {
            continue;
        }
        let at = format!("{list_at}/{index}");
        let named = used.get(NAMES).and_then(Value::as_str);
        let mut routine = named.unwrap_or_default().to_owned();
        let mut marks = RowMarks::default();
        let drawn = ui.horizontal_wrapped(|ui| {
            let names_at = format!("{at}/{NAMES}");
            let picked = ui
                .scope(|ui| {
                    ui.set_max_width(ROUTINE_WIDTH.min(ui.available_width()));
                    picker::row(ui, cx, RoutineDef::TABLE, &mut routine, &names_at)
                })
                .inner;
            if picked {
                share_instead(cx, used, &routine);
                changed |= FormChange::at(&names_at);
            }
            changed |= asked(ui, cx, (&mut *used, &at), &routine, filled);
            let remove = controls::remove(ui, "Take the routine off");
            marks.remove = Some(remove.rect);
            if remove.clicked() {
                gone = Some(index);
            }
        });
        cx.drawn(ui, &at, drawn.response.rect);
        told.push(ShownListRow {
            pointer: at.clone(),
            said: forms::name_of_thing(cx.project, &routine),
            rect: drawn.response.rect.intersect(ui.clip_rect()),
            open: None,
            marked: false,
            marks,
        });
    }
    if shown::probed(ui.ctx()) {
        shown::list(
            ui.ctx(),
            ShownList {
                pointer: list_at.to_owned(),
                heading: schema::title(ROUTINES),
                rows: told,
                add: None,
            },
        );
    }
    if let Some(gone) = gone {
        rows.remove(gone);
        changed |= FormChange::at(list_at);
    }
    changed
}

pub(super) fn one_more(value: &Value, path: &str) -> AbsentPart {
    let list = format!("{path}{}", field!(Behaviour, routines));
    let count = shared(value).len();
    AbsentPart::one_more("Routine", (list, count), (NAMES, RoutineDef::TABLE))
}

/// The rows of the routines the thing `value` shares.
pub(super) fn shared(value: &Value) -> Vec<Value> {
    let rows = value.get(ROUTINES).and_then(Value::as_array);
    rows.cloned().unwrap_or_default()
}

/// The routine each of those rows shares, by its file: no path for a row that names none yet.
pub(super) fn shared_by(value: &Value) -> Vec<String> {
    let rows = shared(value).into_iter();
    let named = rows.map(|used| used.get(NAMES).and_then(Value::as_str).map(str::to_owned));
    named.map(Option::unwrap_or_default).collect()
}

/// Has the thing `value` share the routines of `rows` and no others.
pub(super) fn share(value: &mut Value, rows: Vec<Value>) {
    let Some(fields) = value.as_object_mut() else {
        return;
    };
    if rows.is_empty() {
        fields.shift_remove(ROUTINES);
    } else {
        fields.insert(ROUTINES.to_owned(), Value::Array(rows));
    }
}
