//! What one thing says of its own over what it is made of: a placed thing's light over its prop's,
//! a part of a saved group's copy over the same part in the group's file. It holds what differs and
//! is read as its type only once it is laid.

use std::any::TypeId;
use std::borrow::Cow;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use super::ContentScope;
use super::SchemaMark;
use super::based::{Layer, Lays};
use super::id::{Leaf, scope_string, with_content, written_string};
use super::load::{ParseError, parse_value, shape_problem, type_schema};
use super::report::ContentProblem;

/// What is said over something else's.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// There is none, whatever lies under it.
    TakenOff,
    /// Each value that differs, `null` where one is taken off.
    Differs(Map<String, Value>),
}

impl Said {
    pub fn differs(&self) -> Option<&Map<String, Value>> {
        match self {
            Said::Differs(fields) => Some(fields),
            Said::TakenOff => None,
        }
    }

    /// Whether it says nothing at all.
    pub fn is_empty(&self) -> bool {
        self.differs().is_some_and(Map::is_empty)
    }
}

impl Serialize for Said {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut value = match self {
            Said::TakenOff => Value::Null,
            Said::Differs(fields) => Value::Object(fields.clone()),
        };
        each_string(&mut value, &mut |text| *text = written_string(text));
        value.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Said {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Said, D::Error> {
        let Some(fields) = Option::<Map<String, Value>>::deserialize(deserializer)? else {
            return Ok(Said::TakenOff);
        };
        let mut value = Value::Object(fields);
        each_string(&mut value, &mut |text| scope_string(text));
        match value {
            Value::Object(fields) => Ok(Said::Differs(fields)),
            _ => Ok(Said::TakenOff),
        }
    }
}

impl JsonSchema for Said {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Said")
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": ["object", "null"] })
    }

    fn inline_schema() -> bool {
        true
    }
}

/// What is said over the `T` of what a thing is made of.
pub struct Over<T> {
    pub said: Said,
    marker: PhantomData<fn() -> T>,
}

/// What is wrong with something said once it is laid, and where in it.
#[derive(Clone, Debug, PartialEq)]
pub struct OverError {
    pub pointer: String,
    pub problem: Box<ContentProblem>,
}

impl<T: Serialize + DeserializeOwned + JsonSchema + 'static> Over<T> {
    pub fn new(said: Said) -> Over<T> {
        Over {
            said,
            marker: PhantomData,
        }
    }

    /// `value` said whole.
    pub fn whole(scope: &ContentScope, value: &T) -> Over<T> {
        Over::new(Said::Differs(fields_of(scope, value)))
    }

    /// The `T` of a thing that says `own` over `under`, called `name` where it lacks something:
    /// none where it takes it off or neither has one.
    pub fn laid(
        scope: &ContentScope,
        own: Option<&Over<T>>,
        under: Option<&T>,
        name: &str,
    ) -> Result<Option<T>, OverError>
    where
        T: Clone,
    {
        let said = match own.map(|own| &own.said) {
            None => return Ok(under.cloned()),
            Some(Said::TakenOff) => return Ok(None),
            Some(Said::Differs(said)) => said,
        };
        let below = under.map(|under| fields_of(scope, under));
        let lays = lays_of::<T>();
        let mut layers = vec![(Layer::Own, said)];
        if let Some(below) = &below {
            layers.insert(0, (Layer::Base, below));
        }
        let laid = lays.lay(layers).value;
        let lacks = lays.lacks(&laid, None);
        let lacking = lacks
            .iter()
            .find_map(|lack| Some((lack.pointer.clone(), lack.problem(name, false)?)));
        if let Some((pointer, problem)) = lacking {
            return Err(OverError {
                pointer,
                problem: Box::new(problem),
            });
        }
        read_in(scope, &Value::Object(laid)).map(Some)
    }
}

/// `value` with each of `own` laid over it, the last over all before it. What takes something off
/// that is itself laid over something else stays said.
pub fn laid_over<T: Serialize + DeserializeOwned + JsonSchema + 'static>(
    scope: &ContentScope,
    value: &T,
    own: &[&Map<String, Value>],
) -> Result<T, OverError> {
    let lays = lays_of::<T>();
    let mut laid = fields_of(scope, value);
    for own in own {
        laid = lays
            .lay(vec![(Layer::Base, &laid), (Layer::Own, own)])
            .value;
    }
    read_in(scope, &Value::Object(laid))
}

/// `value` read as a `T` among the files of `scope`.
pub fn read_in<T: DeserializeOwned>(scope: &ContentScope, value: &Value) -> Result<T, OverError> {
    let (read, scope) = with_content(scope.clone(), || parse_value::<T>(value));
    let read = read.map_err(|error: ParseError| OverError {
        pointer: error.pointer.clone(),
        problem: Box::new(shape_problem(&error)),
    })?;
    match scope.leaves().iter().find_map(Leaf::reported) {
        Some(problem) => Err(OverError {
            pointer: String::new(),
            problem: Box::new(problem),
        }),
        None => Ok(read),
    }
}

/// The fields of `value` as a file among `scope`'s would hold them.
pub fn fields_of<T: Serialize>(scope: &ContentScope, value: &T) -> Map<String, Value> {
    let (written, _) = with_content(scope.clone(), || super::serial::json_of(value));
    match written {
        Ok(Value::Object(fields)) => fields,
        _ => Map::new(),
    }
}

/// How the fields of a `T` are laid, worked out once.
pub fn lays_of<T: JsonSchema + 'static>() -> Arc<Lays> {
    static KNOWN: LazyLock<Mutex<HashMap<TypeId, Arc<Lays>>>> = LazyLock::new(Mutex::default);
    let known = |lays: &HashMap<TypeId, Arc<Lays>>| lays.get(&TypeId::of::<T>()).cloned();
    let held = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(lays) = known(&held) {
        return lays;
    }
    drop(held);
    let lays = Arc::new(Lays::of(&type_schema::<T>()));
    let mut held = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    held.entry(TypeId::of::<T>()).or_insert(lays).clone()
}

impl<T> Clone for Over<T> {
    fn clone(&self) -> Over<T> {
        Over {
            said: self.said.clone(),
            marker: PhantomData,
        }
    }
}

impl<T> PartialEq for Over<T> {
    fn eq(&self, other: &Over<T>) -> bool {
        self.said == other.said
    }
}

impl<T> std::fmt::Debug for Over<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.said.fmt(f)
    }
}

impl<T> Serialize for Over<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.said.serialize(serializer)
    }
}

impl<'de, T> Deserialize<'de> for Over<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Over<T>, D::Error> {
        Ok(Over {
            said: Said::deserialize(deserializer)?,
            marker: PhantomData,
        })
    }
}

impl<T: JsonSchema> JsonSchema for Over<T> {
    fn schema_name() -> Cow<'static, str> {
        format!("Own{}", T::schema_name()).into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut schema = T::json_schema(generator);
        nothing_needed(&mut schema);
        SchemaMark::Over.set(&mut schema, true);
        schema
    }
}

/// Reads a field that is `null` as one said to be taken off, where an optional field alone would
/// read as one left out.
pub fn said<'de, T, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Over<T>>, D::Error> {
    Over::deserialize(deserializer).map(Some)
}

/// Takes out of `schema`, and of every group in it, what must be stated.
fn nothing_needed(schema: &mut Schema) {
    schema.remove("required");
    schema.remove(SchemaMark::EitherOf.key());
    let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) else {
        return;
    };
    for property in properties.values_mut() {
        if let Ok(property) = <&mut Schema>::try_from(property) {
            property.remove(SchemaMark::Essential.key());
            SchemaMark::Blank.set(property, "as its kind has it");
            if property.get("properties").is_some() {
                nothing_needed(property);
            }
        }
    }
}

fn each_string(value: &mut Value, each: &mut dyn FnMut(&mut String)) {
    match value {
        Value::String(text) => each(text),
        Value::Array(items) => items.iter_mut().for_each(|item| each_string(item, each)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|field| each_string(field, each)),
        _ => {}
    }
}
