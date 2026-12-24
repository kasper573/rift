//! The fields of what a scene places where something else lies under them: a thing's light over its
//! prop's, a building's roof over its kind's, a part of a copy over the same part of its saved
//! group. What lies under shows in grey, and only what differs is written.

use std::any::TypeId;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use engine::core::content::SchemaMark;
use engine::core::content::based::Lays;
use schemars::{JsonSchema, Schema};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use ui::egui::Ui;

use crate::forms::{self, Beneath, FormAction, FormCx, LaidFields};
use crate::schema;

use super::words;

/// A field that says what differs from something that may lie under it, by its name, with the shape
/// of the whole of it.
pub(super) type Whole = (&'static str, &'static Value);

/// The fields of a thing in a scene, without those `hidden`, over what lies `beneath` it, the lowest
/// first: `own` is what it says itself, and is told anew where it changed. The fields of `alone`
/// have nothing under them, so each asks for all of what it is.
pub(super) fn fields_over<T: JsonSchema + 'static>(
    ui: &mut Ui,
    cx: &mut FormCx,
    own: &Map<String, Value>,
    (beneath, alone): (&[Beneath], &[Whole]),
    path: &str,
    hidden: &[&str],
) -> Option<Map<String, Value>> {
    let Some(shape) = schema::at_hand::<T>(&cx.project.work) else {
        ui.ctx().request_repaint();
        return None;
    };
    let shape = alone_in::<T>(shape, alone);
    let lays = shown_lays::<T>(shape, alone)?;
    let (laid, lower, fields) = LaidFields::over(&lays, own, beneath, path);
    let mut value = Value::Object(laid);
    let before = value.clone();
    let root = std::mem::replace(&mut cx.root, shape);
    let around = cx.laid.replace(Arc::new(fields));
    let asked = cx.actions.len();
    let changed = forms::object_without(ui, cx, shape, &mut value, path, hidden);
    cx.laid = around;
    cx.root = root;
    let back = cx.actions[asked..].iter().position(|action| {
        matches!(action, FormAction::BackToInherited { pointer } if pointer.starts_with(path))
    });
    if let Some(FormAction::BackToInherited { pointer }) =
        back.map(|back| cx.actions.remove(asked + back))
    {
        return Some(lays.without(own, &lower.value, &pointer[path.len()..]));
    }
    let (Value::Object(before), Value::Object(after)) = (&before, &value) else {
        return None;
    };
    (changed.is_some()).then(|| lays.own_after(own, &lower, Some(before), after))
}

/// The fields of `typed`, as [`fields_over`] draws them: whether it changed.
pub(super) fn typed_over<T: JsonSchema + Serialize + DeserializeOwned + 'static>(
    ui: &mut Ui,
    cx: &mut FormCx,
    typed: &mut T,
    under: (&[Beneath], &[Whole]),
    path: &str,
    hidden: &[&str],
) -> bool {
    let reader = cx.project.reader();
    let Ok(Value::Object(own)) = reader.to_json(typed) else {
        return false;
    };
    let Some(own) = fields_over::<T>(ui, cx, &own, under, path, hidden) else {
        return false;
    };
    match reader.from_json(&Value::Object(own)) {
        Ok(read) => {
            *typed = read;
            true
        }
        Err(why) => {
            cx.state.errors.insert(path.to_owned(), why);
            false
        }
    }
}

/// What is made of a type's shape with some of its fields whole.
type OfShape<V> = LazyLock<Mutex<HashMap<(TypeId, Vec<&'static str>), V>>>;

fn key_of<T: 'static>(alone: &[Whole]) -> (TypeId, Vec<&'static str>) {
    let names = alone.iter().map(|(name, _)| *name).collect();
    (TypeId::of::<T>(), names)
}

/// `shape`, the shape of a `T`, with each field of `alone` in the shape of the whole of it.
fn alone_in<T: 'static>(shape: &'static Value, alone: &[Whole]) -> &'static Value {
    static KNOWN: OfShape<&'static Value> = LazyLock::new(Mutex::default);
    if alone.is_empty() {
        return shape;
    }
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    known.entry(key_of::<T>(alone)).or_insert_with(|| {
        let mut shape = shape.clone();
        for (name, whole) in alone {
            schema::put_whole(&mut shape, name, whole);
        }
        words::call(TypeId::of::<T>(), &mut shape);
        Box::leak(Box::new(shape))
    })
}

/// How the fields of a `T` are laid as a card shows them: what a thing takes off is gone from the
/// card, where laying keeps it said.
fn shown_lays<T: JsonSchema + 'static>(shape: &Value, alone: &[Whole]) -> Option<Arc<Lays>> {
    static KNOWN: OfShape<Arc<Lays>> = LazyLock::new(Mutex::default);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let key = key_of::<T>(alone);
    if let Some(lays) = known.get(&key) {
        return Some(lays.clone());
    }
    let mut shape = shape.clone();
    forget_over(&mut shape);
    let lays = Arc::new(Lays::of(&Schema::try_from(shape).ok()?));
    known.insert(key, lays.clone());
    Some(lays)
}

fn forget_over(schema: &mut Value) {
    match schema {
        Value::Object(held) => {
            held.remove(SchemaMark::Over.key());
            held.values_mut().for_each(forget_over);
        }
        Value::Array(items) => items.iter_mut().for_each(forget_over),
        _ => {}
    }
}
