//! How an effect's layers are laid over the default effect's: field by field, each over the layer
//! of its own type there. An effect that states no layers takes none.

use std::sync::LazyLock;

use schemars::Schema;
use serde_json::{Map, Value};

use super::VfxLayer;
use crate::core::content::serial::TypeTag;
use crate::core::content::{Laid, Layer};

const LAYERS: &str = "layers";

/// Lays each layer of `laid` over the layer of its type `default` holds.
pub(super) fn lay(default: &Map<String, Value>, laid: &mut Laid) {
    let list = format!("/{LAYERS}");
    if laid.from.of(&list) == Layer::Default {
        if laid.value.shift_remove(LAYERS).is_some() {
            laid.from.forget(&list);
        }
        return;
    }
    let layers = laid.value.get_mut(LAYERS).and_then(Value::as_array_mut);
    for (index, layer) in layers.into_iter().flatten().enumerate() {
        let Some(under) = of_its_type(default, layer) else {
            continue;
        };
        let Some(fields) = layer.as_object_mut() else {
            continue;
        };
        for (name, value) in under {
            if !fields.contains_key(name) {
                fields.insert(name.clone(), value.clone());
                let pointer = format!("{list}/{index}/{name}");
                laid.from.states(pointer, Layer::Default);
            }
        }
    }
}

/// Tells in `under` the layer of its type `default` holds for each layer of `laid`: the pointer of
/// every layer it holds one for.
pub(super) fn lie_under(
    default: &Map<String, Value>,
    laid: &Map<String, Value>,
    under: &mut Laid,
) -> Vec<String> {
    let layers = laid.get(LAYERS).and_then(Value::as_array);
    let alike: Vec<Option<&Map<String, Value>>> = layers
        .into_iter()
        .flatten()
        .map(|layer| of_its_type(default, layer))
        .collect();
    let list = format!("/{LAYERS}");
    let lines = alike.iter().enumerate();
    let lines = lines
        .filter(|(_, alike)| alike.is_some())
        .map(|(index, _)| format!("{list}/{index}"))
        .collect();
    let held = alike
        .into_iter()
        .map(|alike| alike.map_or(Value::Null, |alike| Value::Object(alike.clone())));
    under.value.insert(LAYERS.to_owned(), held.collect());
    under.from.states(list, Layer::Default);
    lines
}

/// Takes out of the layers `own` is about to state each value the layer of its type in `default`
/// lays there, but for one `stated`, what the file states now, states in the same layer; and states
/// that a layer is without what that layer would lay.
pub(super) fn unlay(
    default: &Map<String, Value>,
    stated: &Map<String, Value>,
    own: &mut Map<String, Value>,
) {
    let was = stated.get(LAYERS).and_then(Value::as_array);
    let layers = own.get_mut(LAYERS).and_then(Value::as_array_mut);
    let Some(layers) = layers else {
        return;
    };
    // Which layer was which can only be told while there are as many of them.
    let was = was.filter(|was| was.len() == layers.len());
    for (index, layer) in layers.iter_mut().enumerate() {
        let Some(under) = of_its_type(default, layer) else {
            continue;
        };
        let tag = TypeTag::of_json(layer);
        let before = was
            .and_then(|was| was.get(index))
            .filter(|before| TypeTag::of_json(before) == tag)
            .and_then(Value::as_object);
        let Some(fields) = layer.as_object_mut() else {
            continue;
        };
        for (name, value) in under.iter().filter(|(name, _)| *name != TYPE) {
            match fields.get(name) {
                None => {
                    let nothing = tag.as_deref().and_then(|tag| neutral(tag, name));
                    if nothing.as_ref() != Some(value) {
                        fields.insert(name.clone(), nothing.unwrap_or_default());
                    }
                }
                Some(held) => {
                    let stated = before.is_some_and(|before| before.contains_key(name));
                    if !stated && same(held, value) {
                        fields.shift_remove(name);
                    }
                }
            }
        }
    }
}

const TYPE: &str = "type";

/// The fields of the layer of `layer`'s type that `default` holds, its type among them.
fn of_its_type<'d>(
    default: &'d Map<String, Value>,
    layer: &Value,
) -> Option<&'d Map<String, Value>> {
    let tag = TypeTag::of_json(layer)?;
    let layers = default.get(LAYERS)?.as_array()?;
    let found = layers
        .iter()
        .find(|layer| TypeTag::of_json(layer).as_ref() == Some(&tag))?;
    found.as_object()
}

/// What a layer of the type `tag` reads `name` as where it is left out, `null` for nothing.
fn neutral(tag: &str, name: &str) -> Option<Value> {
    static LAYER: LazyLock<Schema> = LazyLock::new(|| {
        crate::core::content::load::shape_settings()
            .into_generator()
            .into_root_schema_for::<VfxLayer>()
    });
    usual_in(&LAYER, tag, name)
}

fn usual_in(layer: &Schema, tag: &str, name: &str) -> Option<Value> {
    let types = layer.get("oneOf")?.as_array()?;
    let of_type = types.iter().find(|shape| {
        shape
            .pointer("/properties/type/const")
            .and_then(Value::as_str)
            == Some(tag)
    })?;
    of_type
        .pointer(&format!("/properties/{name}/default"))
        .cloned()
}

/// Whether two values read as the same, however each writes its numbers: a layer's come from an
/// f32 and a file's from its text.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            let read = |number: &serde_json::Number| number.as_f64().map(|number| number as f32);
            read(a) == read(b)
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, a)| b.get(key).is_some_and(|b| same(a, b)))
        }
        _ => a == b,
    }
}
