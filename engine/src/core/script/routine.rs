//! Behaviour several things share, with what it asks each of them.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer, MapAccess};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::behaviour::Script;
use super::formula::{Formula, Mixed, read_mixed};
use super::kinds::Opened;
use super::steps::WhileRow;
use super::vocabulary::Vocabulary;
use super::{PlaceValue, Variable, VariableType};
use crate::core::content::{ContentFile, ContentId, SchemaMark, called};

/// Attached to a thing, a routine gives it its script and its rows; run by a step, one of its
/// parts is done as part of another script.
#[derive(JsonSchema, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutineDef {
    /// What whoever uses it fills in, each under the name its triggers hand it on by.
    #[schemars(title = "Parameters")]
    #[schemars(transform = SchemaMark::Ready.with(true))]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub asks: BTreeMap<String, Ask>,
    /// What undoes itself as the state of whatever it is attached to ends.
    #[schemars(title = "While it lasts")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub while_active: Vec<WhileRow>,
    /// What whatever it is attached to does, and the parts of it that a step may run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<Script>,
}

impl ContentFile for RoutineDef {
    const TABLE: &'static str = "routine";
}

pub type RoutineId = ContentId<RoutineDef>;

/// One thing a routine asks whoever uses it.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Parameter")]
pub struct Ask {
    /// What it is filled with.
    #[schemars(title = "Type")]
    #[schemars(extend("default" = Takes::FLOAT.word()))]
    #[serde(default, skip_serializing_if = "Takes::is_float")]
    pub takes: Takes,
    /// What it is where whoever uses the routine says nothing.
    #[schemars(title = "Default")]
    #[schemars(transform = SchemaMark::Blank.with("No default"))]
    pub default: Option<Handed>,
}

/// What an input is filled with, by the word files say it with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Takes(&'static str);

/// What a word of `Takes` stands for.
#[derive(Clone, Copy, Debug)]
pub(super) struct Taken {
    pub(super) word: &'static str,
    pub(super) ty: VariableType,
    pub(super) table: Option<&'static str>,
}

/// The words for what no feature has to register.
pub(super) const TAKEN_BY_ALL: &[Taken] = &[
    taken(Takes::FLOAT.0, VariableType::Float),
    taken("integer", VariableType::Integer),
    taken("boolean", VariableType::Boolean),
    taken("text", VariableType::Text),
    taken("word", VariableType::Name),
    taken("place", VariableType::Place),
    taken("player_in_server", VariableType::GlobalPlayer),
    taken("player_in_area", VariableType::LocalPlayer),
    taken("sound", VariableType::Audio),
];

const fn taken(word: &'static str, ty: VariableType) -> Taken {
    Taken {
        word,
        ty,
        table: None,
    }
}

impl Takes {
    pub const FLOAT: Takes = Takes("float");

    fn is_float(&self) -> bool {
        *self == Takes::FLOAT
    }

    pub fn named(word: &str) -> Option<Takes> {
        Vocabulary::get()
            .taken()
            .find(|taken| taken.word == word)
            .map(|taken| Takes(taken.word))
    }

    /// The variable an input that takes this is, before anything fills it.
    pub fn variable(self) -> Variable {
        Variable {
            ty: self.ty(),
            table: self.table().map(str::to_owned),
            default: None,
        }
    }

    /// The word files say it with.
    pub fn word(self) -> &'static str {
        self.0
    }

    pub fn ty(self) -> VariableType {
        self.taken().ty
    }

    /// The kind of thing it picks, where it takes a thing.
    pub fn table(self) -> Option<&'static str> {
        self.taken().table
    }

    fn taken(self) -> Taken {
        Vocabulary::get()
            .taken()
            .find(|taken| taken.word == self.0)
            .copied()
            .expect("a word for what an input takes is a registered one")
    }
}

impl Default for Takes {
    fn default() -> Takes {
        Takes::FLOAT
    }
}

impl Serialize for Takes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0)
    }
}

impl<'de> Deserialize<'de> for Takes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Takes, D::Error> {
        let word = String::deserialize(deserializer)?;
        Takes::named(&word).ok_or_else(|| {
            let known: Vec<String> = Vocabulary::get()
                .taken()
                .map(|taken| format!("`{}`", taken.word))
                .collect();
            de::Error::custom(format!(
                "unknown variant `{word}`, expected one of {}",
                known.join(", ")
            ))
        })
    }
}

impl JsonSchema for Takes {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Takes")
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let words: Vec<&str> = Vocabulary::get().taken().map(|taken| taken.word).collect();
        let mut schema = json_schema!({ "type": "string", "enum": words });
        called(&[
            ("player_in_server", "player (in server)"),
            ("player_in_area", "player (in area)"),
        ])(&mut schema);
        schema
    }
}

/// What an input is filled with: a formula, the path of a thing being a text, or a place.
#[derive(Clone, Debug, PartialEq)]
pub enum Handed {
    Formula(Formula),
    Place(PlaceValue),
}

impl fmt::Debug for PlaceValue {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a place")
    }
}

impl Serialize for Handed {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Handed::Formula(formula) => formula.serialize(serializer),
            Handed::Place(place) => place.serialize(serializer),
        }
    }
}

impl<'de> Mixed<'de> for Handed {
    const EXPECTING: &'static str = "a formula or a place";
    const FIELDS: &'static [&'static str] = &["area", "x", "y", "storey"];

    fn from_object<A: MapAccess<'de>>(map: Opened<A>) -> Result<Handed, A::Error> {
        map.whole().map(Handed::Place)
    }
}

impl<'de> Deserialize<'de> for Handed {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Handed, D::Error> {
        read_mixed(deserializer)
    }
}

impl From<Formula> for Handed {
    fn from(formula: Formula) -> Handed {
        Handed::Formula(formula)
    }
}

impl JsonSchema for Handed {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Handed")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let formula = generator.subschema_for::<Formula>();
        let place = generator.subschema_for::<PlaceValue>();
        json_schema!({ "anyOf": [formula, place] })
    }
}
