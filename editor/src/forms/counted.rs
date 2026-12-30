//! Things with how many of each: a count and the thing it counts side by side, and a list of them.

use engine::core::content::locate;
use serde_json::{Map, Value};
use ui::counted::{self, CountedPart};
use ui::draft::set_draft;
use ui::egui::{self, Ui};
use ui::field::{FieldRow, FieldState};
use ui::list_row::RowMarks;
use ui::words;

use super::lists::{fresh_item, noun_at};
use super::{FieldOf, FormChange, FormCx, cells, error_line, name_in, values};
use crate::does;
use crate::lists;
use crate::picker::{self, RowSource};
use crate::schema::{self, SchemaKind, StackShape};
use crate::shown::{self, ShownList, ShownListRow};

/// The fields `thing` and `count` of `held`, which stands at `path`. `empty` is what the box of the
/// thing says while there is none.
pub(super) fn pair(
    ui: &mut Ui,
    cx: &mut FormCx,
    (thing, count): ((&str, &Value), (&str, &Value)),
    needed: &[&str],
    held: &mut Map<String, Value>,
    (path, empty): (&str, Option<String>),
) -> FormChange {
    let mut changed = FormChange::default();
    counted::pair(ui, |ui, part| {
        if part == CountedPart::Thing {
            cx.says_while_empty(empty.clone());
        }
        changed |= half(ui, cx, (thing, count), needed, held, path, part);
        cx.says_while_empty(None);
    });
    changed
}

/// The field of `held`, which stands at `path`, that names a thing, on a row with its count before it.
pub(super) fn row(
    ui: &mut Ui,
    cx: &mut FormCx,
    (thing, count): (FieldOf, FieldOf),
    held: &mut Map<String, Value>,
    path: &str,
) -> FormChange {
    let needed: Vec<&str> = [thing, count]
        .into_iter()
        .filter(|field| field.required)
        .map(|field| field.name)
        .collect();
    let at = format!("{path}/{}", locate::escape(thing.name));
    let refused = cx.wrong_at(&at).map(str::to_owned);
    let mut changed = FormChange::default();
    FieldRow {
        label: &thing.label(),
        about: None,
        state: FieldState::Set { off: false },
        refused: refused.as_deref(),
        width: None,
        room: cx.room,
    }
    .show(ui, |ui| {
        let boxes = ((thing.name, thing.schema), (count.name, count.schema));
        changed = pair(ui, cx, boxes, &needed, held, (path, None));
    });
    let at = format!("{path}/{}", locate::escape(count.name));
    error_line(ui, cx, &at);
    changed
}

fn half(
    ui: &mut Ui,
    cx: &mut FormCx,
    (thing, count): ((&str, &Value), (&str, &Value)),
    needed: &[&str],
    held: &mut Map<String, Value>,
    path: &str,
    part: CountedPart,
) -> FormChange {
    let (name, field) = match part {
        CountedPart::Count => count,
        CountedPart::Thing => thing,
    };
    let at = format!("{path}/{}", locate::escape(name));
    let mut value = held.get(name).cloned().unwrap_or(Value::Null);
    let drawn = ui.scope(|ui| match part {
        CountedPart::Count => {
            let counts = held.contains_key(thing.0);
            count_box(ui, cx, field, &mut value, &at, counts)
        }
        CountedPart::Thing => thing_box(ui, cx, field, &mut value, &at),
    });
    let changed = drawn.inner;
    if changed.is_some() {
        super::put(held, name, value);
    }
    let required = needed.contains(&name);
    let rect = drawn.response.rect;
    cells::tell(ui, cx, (name, field), required, held, (&at, rect));
    changed
}

/// The box of a count, which shows how many there are where the file leaves that out. The one of a
/// thing just picked begins empty, to be typed in at once.
fn count_box(
    ui: &mut Ui,
    cx: &mut FormCx,
    field: &Value,
    value: &mut Value,
    path: &str,
    counts: bool,
) -> FormChange {
    let begins = cx.state.counts_next.take_if(|next| next == path).is_some();
    let usual = schema::usual(field).filter(|_| counts);
    let mut shown = match (&*value, usual) {
        (Value::Null, Some(usual)) => usual.clone(),
        (held, _) => held.clone(),
    };
    cx.says_while_empty(Some(counted::COUNT_HINT.to_owned()));
    let changed = if does::field::typed_here(cx.root, field) {
        does::field::count(ui, cx, (field, begins), &mut shown, path)
    } else {
        if begins {
            set_draft(ui, values::number_id(ui, path), "");
            cx.autofocus = true;
        }
        let number = schema::bounded(field, schema::non_null(cx.root, field)).into_owned();
        values::number(ui, cx, &number, &mut shown, path, true)
    };
    cx.says_while_empty(None);
    if !changed.is_some() || shown.is_null() && value.is_null() {
        return FormChange::default();
    }
    *value = shown;
    changed
}

fn thing_box(
    ui: &mut Ui,
    cx: &mut FormCx,
    field: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let Some((table, words)) = does::field::thing_or_word(cx.root, field) else {
        return FormChange::default();
    };
    if cx.takes_wait(path) {
        cx.autofocus = true;
    }
    does::field::thing(ui, cx, (field, table, &words), value, path)
}

/// The one thing with its count that `value` is, or none of it yet.
pub(super) fn single(
    ui: &mut Ui,
    cx: &mut FormCx,
    (object, shape): (&Value, &StackShape),
    value: &mut Value,
    path: &str,
) -> FormChange {
    let mut held = value.as_object().cloned().unwrap_or_default();
    let empty = cx.said_while_empty();
    let changed = pair(ui, cx, shape.fields(object), &[], &mut held, (path, empty));
    if changed.is_some() {
        *value = Value::Object(held);
    }
    changed
}

/// The things `value` lists, each with its count and a cross, and what adds one more, which asks
/// for the thing first.
pub(super) fn list(
    ui: &mut Ui,
    cx: &mut FormCx,
    (list_of, shape): (&Value, &StackShape),
    value: &mut Value,
    path: &str,
) -> FormChange {
    let SchemaKind::Array(item_of) = schema::kind(cx.root, schema::non_null(cx.root, list_of))
    else {
        return FormChange::default();
    };
    let item = schema::resolve(cx.root, item_of);
    let needed = schema::required(item);
    let mut held = value.as_array().cloned().unwrap_or_default();
    let mut changed = FormChange::default();
    let names: Vec<String> = held
        .iter()
        .map(|entry| {
            let key = entry.get(shape.thing).and_then(Value::as_str);
            let word = |key: &str| {
                let mut words = shape.words.iter();
                let (_, called) = words.find(|(word, _)| word == key)?;
                Some(called.clone())
            };
            let named =
                key.map(|key| word(key).unwrap_or_else(|| name_in(cx.project, shape.table, key)));
            named.unwrap_or_else(|| noun_at(path))
        })
        .collect();
    let one = lists::one_of_kind(shape.table);
    let adds = format!("Add {} {one}", words::article(&one));
    let in_a_cell = cx.in_a_cell;
    let shown = counted::list(ui, &adds, &names, |ui, index, part| {
        let Some(entry) = held[index].as_object_mut() else {
            return;
        };
        let at = format!("{path}/{index}");
        let boxes = shape.fields(item);
        changed |= half(ui, cx, boxes, &needed, entry, &at, part);
    });
    if !in_a_cell {
        wrong(ui, cx, shape, Some(value), path);
    }
    tell(ui, cx, path, &names, &shown);
    super::adds::add_refused(ui, cx, &shown.adder, path);
    if let Some(index) = shown.removed {
        held.remove(index);
        cx.rows_changed();
        changed = FormChange::at(path);
    }
    let added = format!("{path}/{}", held.len());
    let source = RowSource::table(shape.table, &added)
        .or_words(shape.words.clone())
        .asking();
    let begins = std::mem::take(&mut cx.autofocus) && held.is_empty();
    let asked = shown.adder.clicked() || begins;
    let picked = picker::asked_of(ui, cx, &shown.adder, &source, &added, asked);
    if let Some(picked) = picked {
        let mut fresh = fresh_item(cx, item_of, &held, path);
        if let Some(fresh) = fresh.as_object_mut() {
            fresh.insert(shape.thing.to_owned(), Value::String(picked.key));
            fresh.shift_remove(shape.count);
        }
        held.push(fresh);
        cx.state.adding_at(path, path);
        cx.state.counts_next = Some(format!("{added}/{}", locate::escape(shape.count)));
        cx.come_to(&added);
        changed = FormChange::at(path);
    }
    if changed.is_some() {
        *value = Value::Array(held);
    }
    changed
}

/// What is wrong with the things `value` lists at `path`.
pub(super) fn wrong(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &StackShape,
    value: Option<&Value>,
    path: &str,
) {
    let entries = value.and_then(Value::as_array).map_or(0, Vec::len);
    for index in 0..entries {
        let at = format!("{path}/{index}");
        error_line(ui, cx, &at);
        for field in [shape.count, shape.thing] {
            error_line(ui, cx, &format!("{at}/{}", locate::escape(field)));
        }
    }
}

fn tell(ui: &Ui, cx: &mut FormCx, path: &str, names: &[String], shown: &counted::CountedList) {
    for (index, (rect, _)) in shown.entries.iter().enumerate() {
        cx.drawn(ui, &format!("{path}/{index}"), *rect);
    }
    if !cx.is_told(ui) {
        return;
    }
    let in_sight = |rect: egui::Rect| rect.intersect(ui.clip_rect());
    let rows = shown.entries.iter().zip(names).enumerate();
    let rows = rows.map(|(index, ((rect, cross), name))| ShownListRow {
        pointer: format!("{path}/{index}"),
        said: name.clone(),
        rect: in_sight(*rect),
        open: None,
        marked: false,
        marks: RowMarks {
            remove: Some(*cross),
            ..RowMarks::default()
        },
    });
    let heading = path.rsplit('/').next().unwrap_or_default();
    shown::list(
        ui.ctx(),
        ShownList {
            pointer: path.to_owned(),
            heading: schema::title(super::several::without_shape(heading)),
            rows: rows.collect(),
            add: Some(shown.adder.rect).filter(|rect| ui.clip_rect().intersects(*rect)),
        },
    );
}
