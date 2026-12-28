use std::any::{Any, TypeId};
use std::borrow::Cow;
use std::fmt;

use schemars::{Schema, SchemaGenerator, json_schema};
use serde::de::value::MapAccessDeserializer;
use serde::de::{self, DeserializeOwned, DeserializeSeed, IntoDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::core::content::serial::json_of;

/// What writing a node as a kind gives, when the node is of that kind.
type Written = Option<Result<Value, serde_json::Error>>;

/// The kinds of one sort of script node (effects, queries, events) that features registered, each
/// by the tag it is written with.
pub(super) struct Kinds<T: ?Sized + 'static> {
    kinds: Vec<Kind<T>>,
}

struct Kind<T: ?Sized + 'static> {
    name: &'static str,
    id: TypeId,
    read: Box<dyn Fn(Value) -> Result<Box<T>, serde_json::Error> + Send + Sync>,
    read_in_place: Box<ReadInPlace<T>>,
    write: Box<dyn Fn(&T) -> Written + Send + Sync>,
    schema: fn(&mut SchemaGenerator) -> Schema,
}

/// Reads a node where it stands in its file, so that what refuses something in it can tell where.
type ReadInPlace<T> =
    dyn Fn(&mut dyn erased_serde::Deserializer) -> erased_serde::Result<Box<T>> + Send + Sync;

impl<T: ?Sized + 'static> Default for Kinds<T> {
    fn default() -> Kinds<T> {
        Kinds { kinds: Vec::new() }
    }
}

impl<T: ?Sized + 'static> Kinds<T> {
    pub(super) fn add<C>(
        &mut self,
        name: &'static str,
        wrap: fn(C) -> Box<T>,
        unwrap: for<'a> fn(&'a T) -> Option<&'a C>,
    ) where
        C: Serialize + DeserializeOwned + schemars::JsonSchema + 'static,
    {
        assert!(
            self.kinds.iter().all(|kind| kind.name != name),
            "two script nodes are called {name}"
        );
        self.kinds.push(Kind {
            name,
            id: TypeId::of::<C>(),
            read: Box::new(move |body| serde_json::from_value::<C>(body).map(wrap)),
            read_in_place: Box::new(move |body| erased_serde::deserialize::<C>(body).map(wrap)),
            write: Box::new(move |node| unwrap(node).map(json_of)),
            schema: C::json_schema,
        });
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.kinds.iter().map(|kind| kind.name)
    }

    pub(super) fn id_of(&self, name: &str) -> Option<TypeId> {
        self.kinds
            .iter()
            .find(|kind| kind.name == name)
            .map(|kind| kind.id)
    }

    pub(super) fn name_of(&self, id: TypeId) -> Option<&'static str> {
        self.kinds
            .iter()
            .find(|kind| kind.id == id)
            .map(|kind| kind.name)
    }

    /// What reads the body of the kind called `name` where it stands, when there is one.
    pub(super) fn body_of(&self, name: &str) -> Option<InPlace<'_, T>> {
        self.kinds
            .iter()
            .find(|kind| kind.name == name)
            .map(InPlace)
    }

    pub(super) fn read<E: serde::de::Error>(&self, tag: &str, body: Value) -> Result<Box<T>, E> {
        (self.named(tag)?.read)(body).map_err(E::custom)
    }

    pub(super) fn write<E: serde::ser::Error>(
        &self,
        node: &T,
    ) -> Result<(&'static str, Map<String, Value>), E> {
        match self.write_beside(node)? {
            (name, Value::Object(body)) => Ok((name, body)),
            (name, other) => Err(E::custom(format!(
                "{name} is written as {other}, not as an object"
            ))),
        }
    }

    /// The name of the kind `node` is of, and what it writes beside it.
    pub(super) fn write_beside<E: serde::ser::Error>(
        &self,
        node: &T,
    ) -> Result<(&'static str, Value), E> {
        self.kinds
            .iter()
            .find_map(|kind| Some((kind.name, (kind.write)(node)?)))
            .ok_or_else(|| E::custom("a script node of a kind nobody registered"))
            .and_then(|(name, written)| Ok((name, written.map_err(E::custom)?)))
    }

    /// The schema of every kind, each an object that also holds its tag under the field `tag`.
    pub(super) fn schema(&self, generator: &mut SchemaGenerator, tag: &'static str) -> Schema {
        let variants: Vec<Schema> = self
            .kinds
            .iter()
            .map(|kind| tagged((kind.schema)(generator), tag, kind.name))
            .collect();
        json_schema!({ "oneOf": variants })
    }

    fn named<E: de::Error>(&self, name: &str) -> Result<&Kind<T>, E> {
        self.kinds
            .iter()
            .find(|kind| kind.name == name)
            .ok_or_else(|| E::custom(self.unknown(name)))
    }

    /// The schema of each kind, an object that holds what it says under its name, and `beside` it
    /// what every kind may hold.
    pub(super) fn keyed_schemas(
        &self,
        generator: &mut SchemaGenerator,
        beside: &Map<String, Value>,
    ) -> Vec<Schema> {
        let keyed = |kind: &Kind<T>| {
            let mut properties = Map::new();
            let body = (kind.schema)(generator);
            properties.insert(kind.name.to_owned(), Value::from(body));
            properties.extend(beside.clone());
            json_schema!({
                "type": "object",
                "properties": properties,
                "required": [kind.name],
                "additionalProperties": false,
            })
        };
        self.kinds.iter().map(keyed).collect()
    }

    fn unknown(&self, tag: &str) -> String {
        unknown_name(tag, self.names())
    }
}

/// What is said of the name `tag`, which is none of `names`.
pub(super) fn unknown_name(tag: &str, names: impl Iterator<Item = &'static str>) -> String {
    let names: Vec<String> = names.map(|name| format!("`{name}`")).collect();
    match names.as_slice() {
        [] => format!("unknown variant `{tag}`, there are no variants"),
        [one] => format!("unknown variant `{tag}`, expected {one}"),
        many => format!(
            "unknown variant `{tag}`, expected one of {}",
            many.join(", ")
        ),
    }
}

/// `schema`, the object of one kind, with the tag field `field` naming `name` placed first.
fn tagged(mut schema: Schema, field: &'static str, name: &'static str) -> Schema {
    let object = schema.ensure_object();
    let mut properties = Map::new();
    properties.insert(
        field.to_owned(),
        Value::from(json_schema!({ "type": "string", "const": name })),
    );
    if let Some(Value::Object(own)) = object.remove("properties") {
        properties.extend(own);
    }
    object.insert("properties".to_owned(), Value::Object(properties));
    let mut required = vec![Value::from(field)];
    if let Some(Value::Array(own)) = object.remove("required") {
        required.extend(own);
    }
    object.insert("required".to_owned(), Value::Array(required));
    schema
}

/// Reads an object whose one key names a registered kind and holds what it says.
pub(super) struct Keyed<'k, T: ?Sized + 'static> {
    pub(super) kinds: &'k Kinds<T>,
    pub(super) what: &'static str,
}

impl<'de, T: ?Sized + 'static> Visitor<'de> for Keyed<'_, T> {
    type Value = Box<T>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}, written as its name and what it says", self.what)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Box<T>, A::Error> {
        let name: String = map
            .next_key()?
            .ok_or_else(|| de::Error::custom(format!("{} names what it is", self.what)))?;
        let held = map.next_value_seed(InPlace(self.kinds.named(&name)?))?;
        match map.next_key::<String>()? {
            None => Ok(held),
            Some(second) => Err(de::Error::custom(format!(
                "{} has one name: this is `{name}` and `{second}`",
                self.what
            ))),
        }
    }
}

pub(super) struct InPlace<'k, T: ?Sized + 'static>(&'k Kind<T>);

impl<'de, T: ?Sized + 'static> DeserializeSeed<'de> for InPlace<'_, T> {
    type Value = Box<T>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Box<T>, D::Error> {
        let mut erased = <dyn erased_serde::Deserializer>::erase(deserializer);
        (self.0.read_in_place)(&mut erased).map_err(de::Error::custom)
    }
}

/// A map whose first key was read already, to tell what the map is.
pub struct Opened<A> {
    first: Option<String>,
    rest: A,
}

impl<'de, A: MapAccess<'de>> Opened<A> {
    /// Reads the first key of `map`.
    pub fn read(mut map: A) -> Result<Opened<A>, A::Error> {
        let first = map.next_key()?;
        Ok(Opened { first, rest: map })
    }

    pub fn first(&self) -> Option<&str> {
        self.first.as_deref()
    }

    /// The whole map as a `T`.
    pub fn whole<T: Deserialize<'de>>(self) -> Result<T, A::Error> {
        T::deserialize(MapAccessDeserializer::new(self))
    }
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for Opened<A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, A::Error> {
        match self.first.take() {
            Some(first) => seed.deserialize(first.into_deserializer()).map(Some),
            None => self.rest.next_key_seed(seed),
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, A::Error> {
        self.rest.next_value_seed(seed)
    }
}

impl<T: ?Sized + 'static> Kinds<T> {
    /// Reads an object that says what kind it is of under `tag`: where it stands when the tag
    /// comes first, as every file the engine writes has it.
    pub(super) fn read_tagged<'de, A: MapAccess<'de>>(
        &self,
        tag: &'static str,
        map: A,
    ) -> Result<Box<T>, A::Error> {
        let mut map = Opened::read(map)?;
        if map.first() == Some(tag) {
            map.first = None;
            let name: String = map.next_value_seed(std::marker::PhantomData)?;
            return InPlace(self.named(&name)?).deserialize(MapAccessDeserializer::new(map));
        }
        let mut body: Map<String, Value> = map.whole()?;
        match body.shift_remove(tag) {
            Some(Value::String(name)) => self.read(&name, Value::Object(body)),
            _ => Err(de::Error::missing_field(tag)),
        }
    }
}

/// How a tagged node reads and writes: its tag, and every other field beside it.
pub(super) trait Wire: Serialize + DeserializeOwned {
    /// The field the tag is written in.
    const TAG: &'static str;

    fn made(kind: &'static str, body: Map<String, Value>) -> Self;
    fn split(self) -> (String, Map<String, Value>);
}

#[derive(Serialize, Deserialize)]
pub(super) struct ByType {
    #[serde(rename = "type")]
    kind: String,
    #[serde(flatten)]
    body: Map<String, Value>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct ByEvent {
    #[serde(rename = "event")]
    kind: String,
    #[serde(flatten)]
    body: Map<String, Value>,
}

impl Wire for ByType {
    const TAG: &'static str = "type";

    fn made(kind: &'static str, body: Map<String, Value>) -> ByType {
        ByType {
            kind: kind.to_owned(),
            body,
        }
    }

    fn split(self) -> (String, Map<String, Value>) {
        (self.kind, self.body)
    }
}

impl Wire for ByEvent {
    const TAG: &'static str = "event";

    fn made(kind: &'static str, body: Map<String, Value>) -> ByEvent {
        ByEvent {
            kind: kind.to_owned(),
            body,
        }
    }

    fn split(self) -> (String, Map<String, Value>) {
        (self.kind, self.body)
    }
}

pub(super) fn schema_name(name: &'static str) -> Cow<'static, str> {
    Cow::Borrowed(name)
}

/// The schema of a vocabulary, written once among the definitions of the shape it is used in and
/// referred to from each use. A shape writes a subschema out where it is used, and a vocabulary
/// whose kinds hold one another would be written out anew at every use of every kind.
pub(super) fn defined_once(
    generator: &mut SchemaGenerator,
    name: &str,
    schema: impl FnOnce(&mut SchemaGenerator) -> Schema,
) -> Schema {
    let definitions = &generator.settings().definitions_path;
    let reference = format!("#{}/{name}", definitions.trim_end_matches('/'));
    if !generator.definitions().contains_key(name) {
        // Stands in while the definition is made, so a use of the vocabulary within itself
        // refers back to it.
        generator
            .definitions_mut()
            .insert(name.to_owned(), Value::Bool(true));
        let schema = schema(generator);
        generator
            .definitions_mut()
            .insert(name.to_owned(), schema.to_value());
    }
    Schema::new_ref(reference)
}

/// What a thing held as one of many kinds is told from another by: alike are two of one kind that hold
/// the same.
pub trait SaysAlike {
    fn says_as(&self, other: &dyn Any) -> bool;
}

impl<T: PartialEq + 'static> SaysAlike for T {
    fn says_as(&self, other: &dyn Any) -> bool {
        other.downcast_ref::<T>().is_some_and(|other| self == other)
    }
}

/// Declares a box that holds any registered kind of one sort of script node: it clones, reads and
/// writes as the kind it holds, and describes every registered kind in its schema.
macro_rules! registered_node {
    (
        $(#[$doc:meta])*
        $wrapper:ident of $def:ident, kinds $kinds:ident, tag $wire:ident
    ) => {
        $(#[$doc])*
        #[derive(Clone)]
        pub struct $wrapper(Box<dyn $def>);

        impl PartialEq for $wrapper {
            fn eq(&self, other: &$wrapper) -> bool {
                (*self.0).says_as(&*other.0)
            }
        }

        impl $wrapper {
            pub fn new<C: $def>(kind: C) -> $wrapper {
                $wrapper(Box::new(kind))
            }

            /// What the box holds, when it is a `C`.
            pub fn downcast_ref<C: $def>(&self) -> Option<&C> {
                let held: &dyn std::any::Any = &*self.0;
                held.downcast_ref()
            }

            pub fn downcast_mut<C: $def>(&mut self) -> Option<&mut C> {
                let held: &mut dyn std::any::Any = &mut *self.0;
                held.downcast_mut()
            }

            pub fn is<C: $def>(&self) -> bool {
                self.downcast_ref::<C>().is_some()
            }

            /// The tag the kind held is written with.
            pub fn name(&self) -> &'static str {
                let held: &dyn std::any::Any = &*self.0;
                super::vocabulary::Vocabulary::get()
                    .$kinds
                    .name_of(held.type_id())
                    .expect("a node is of a registered kind")
            }
        }

        impl std::ops::Deref for $wrapper {
            type Target = dyn $def;

            fn deref(&self) -> &(dyn $def + 'static) {
                &*self.0
            }
        }

        impl std::ops::DerefMut for $wrapper {
            fn deref_mut(&mut self) -> &mut (dyn $def + 'static) {
                &mut *self.0
            }
        }

        impl std::fmt::Debug for $wrapper {
            fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str(self.name())
            }
        }

        impl serde::Serialize for $wrapper {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let (kind, body) = super::vocabulary::Vocabulary::get().$kinds.write(&*self.0)?;
                serde::Serialize::serialize(
                    &<super::kinds::$wire as super::kinds::Wire>::made(kind, body),
                    serializer,
                )
            }
        }

        impl<'de> serde::Deserialize<'de> for $wrapper {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<$wrapper, D::Error> {
                let (kind, body) = <super::kinds::$wire as serde::Deserialize>::deserialize(deserializer)
                    .map(super::kinds::Wire::split)?;
                super::vocabulary::Vocabulary::get()
                    .$kinds
                    .read(&kind, serde_json::Value::Object(body))
                    .map($wrapper)
            }
        }

        impl schemars::JsonSchema for $wrapper {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                super::kinds::schema_name(stringify!($wrapper))
            }

            fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
                super::vocabulary::Vocabulary::get()
                    .$kinds
                    .schema(generator, <super::kinds::$wire as super::kinds::Wire>::TAG)
            }
        }
    };
}

pub(super) use registered_node;

/// Declares a box that holds any registered kind of one sort of thing a behaviour is made of.
macro_rules! registered_kind {
    (
        $(#[$doc:meta])*
        $wrapper:ident of $def:ident, kinds $kinds:ident
    ) => {
        $(#[$doc])*
        #[derive(Clone)]
        pub struct $wrapper(Box<dyn $def>);

        impl PartialEq for $wrapper {
            fn eq(&self, other: &$wrapper) -> bool {
                (*self.0).says_as(&*other.0)
            }
        }

        impl $wrapper {
            pub fn new<C: $def>(kind: C) -> $wrapper {
                $wrapper(Box::new(kind))
            }

            pub(super) fn of(held: Box<dyn $def>) -> $wrapper {
                $wrapper(held)
            }

            /// What it holds, when that is a `C`.
            pub fn downcast_ref<C: $def>(&self) -> Option<&C> {
                let held: &dyn std::any::Any = &*self.0;
                held.downcast_ref()
            }

            /// The word it is written with.
            pub fn name(&self) -> &'static str {
                let held: &dyn std::any::Any = &*self.0;
                super::vocabulary::Vocabulary::get()
                    .$kinds
                    .name_of(held.type_id())
                    .expect("what a behaviour is made of is of a registered kind")
            }

            /// The word it is written with, and what it says.
            pub(super) fn written<E: serde::ser::Error>(
                &self,
            ) -> Result<(&'static str, serde_json::Value), E> {
                super::vocabulary::Vocabulary::get().$kinds.write_beside(&*self.0)
            }
        }

        impl std::ops::Deref for $wrapper {
            type Target = dyn $def;

            fn deref(&self) -> &(dyn $def + 'static) {
                &*self.0
            }
        }

        impl std::fmt::Debug for $wrapper {
            fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str(self.name())
            }
        }
    };
}

pub(super) use registered_kind;

/// Declares a box that holds any registered kind of a row of a thing's behaviour, written as an
/// object whose one key names the kind.
macro_rules! registered_row {
    (
        $(#[$doc:meta])*
        $wrapper:ident of $def:ident, kinds $kinds:ident, called $what:literal
    ) => {
        super::kinds::registered_kind! {
            $(#[$doc])*
            $wrapper of $def, kinds $kinds
        }

        impl serde::Serialize for $wrapper {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                use serde::ser::SerializeMap;
                let (name, body) = self.written()?;
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry(name, &body)?;
                map.end()
            }
        }

        impl<'de> serde::Deserialize<'de> for $wrapper {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<$wrapper, D::Error> {
                deserializer
                    .deserialize_map(super::kinds::Keyed {
                        kinds: &super::vocabulary::Vocabulary::get().$kinds,
                        what: $what,
                    })
                    .map($wrapper::of)
            }
        }

        impl schemars::JsonSchema for $wrapper {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                super::kinds::schema_name(stringify!($wrapper))
            }

            fn inline_schema() -> bool {
                true
            }

            fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
                super::kinds::defined_once(generator, stringify!($wrapper), |generator| {
                    let kinds = super::vocabulary::Vocabulary::get()
                        .$kinds
                        .keyed_schemas(generator, &serde_json::Map::new());
                    schemars::json_schema!({ "oneOf": kinds })
                })
            }
        }
    };
}

pub(super) use registered_row;

/// The one type a feature registered for a part of nodes that has a single shape: what a
/// dialogue line says, what a choice is labelled, where a place is.
pub(super) struct Slot<T: ?Sized + 'static> {
    kind: Option<SlotKind<T>>,
}

struct SlotKind<T: ?Sized + 'static> {
    read: Box<dyn Fn(Value) -> Result<Box<T>, serde_json::Error> + Send + Sync>,
    write: Box<dyn Fn(&T) -> Written + Send + Sync>,
    schema: fn(&mut SchemaGenerator) -> Schema,
}

impl<T: ?Sized + 'static> Default for Slot<T> {
    fn default() -> Slot<T> {
        Slot { kind: None }
    }
}

impl<T: ?Sized + 'static> Slot<T> {
    pub(super) fn fill<C>(
        &mut self,
        wrap: fn(C) -> Box<T>,
        unwrap: for<'a> fn(&'a T) -> Option<&'a C>,
    ) where
        C: Serialize + DeserializeOwned + schemars::JsonSchema + 'static,
    {
        assert!(self.kind.is_none(), "a script slot is filled once");
        self.kind = Some(SlotKind {
            read: Box::new(move |body| serde_json::from_value::<C>(body).map(wrap)),
            write: Box::new(move |held| unwrap(held).map(json_of)),
            schema: C::json_schema,
        });
    }

    fn filled(&self) -> &SlotKind<T> {
        self.kind
            .as_ref()
            .expect("every slot of the script vocabulary is filled")
    }

    pub(super) fn read<E: serde::de::Error>(&self, body: Value) -> Result<Box<T>, E> {
        (self.filled().read)(body).map_err(E::custom)
    }

    pub(super) fn write<E: serde::ser::Error>(&self, held: &T) -> Result<Value, E> {
        (self.filled().write)(held)
            .ok_or_else(|| E::custom("a slot holds the type registered for it"))?
            .map_err(E::custom)
    }

    pub(super) fn schema(&self, generator: &mut SchemaGenerator) -> Schema {
        (self.filled().schema)(generator)
    }
}

/// Declares a box that holds the one type registered in a slot: it clones, reads and writes as
/// that type.
macro_rules! registered_slot {
    (
        $(#[$doc:meta])*
        $wrapper:ident of $def:ident, slot $slot:ident
    ) => {
        $(#[$doc])*
        #[derive(Clone)]
        pub struct $wrapper(Box<dyn $def>);

        impl PartialEq for $wrapper {
            fn eq(&self, other: &$wrapper) -> bool {
                (*self.0).says_as(&*other.0)
            }
        }

        impl $wrapper {
            pub fn new<C: $def>(held: C) -> $wrapper {
                $wrapper(Box::new(held))
            }

            pub fn downcast_ref<C: $def>(&self) -> Option<&C> {
                let held: &dyn std::any::Any = &*self.0;
                held.downcast_ref()
            }

            pub fn downcast_mut<C: $def>(&mut self) -> Option<&mut C> {
                let held: &mut dyn std::any::Any = &mut *self.0;
                held.downcast_mut()
            }
        }

        impl std::ops::Deref for $wrapper {
            type Target = dyn $def;

            fn deref(&self) -> &(dyn $def + 'static) {
                &*self.0
            }
        }

        impl serde::Serialize for $wrapper {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                super::vocabulary::Vocabulary::get()
                    .$slot
                    .write(&*self.0)?
                    .serialize(serializer)
            }
        }

        impl<'de> serde::Deserialize<'de> for $wrapper {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<$wrapper, D::Error> {
                let body = serde_json::Value::deserialize(deserializer)?;
                super::vocabulary::Vocabulary::get()
                    .$slot
                    .read(body)
                    .map($wrapper)
            }
        }

        impl schemars::JsonSchema for $wrapper {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                super::kinds::schema_name(stringify!($wrapper))
            }

            fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
                super::vocabulary::Vocabulary::get().$slot.schema(generator)
            }
        }
    };
}

pub(super) use registered_slot;
