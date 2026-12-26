//! What formulas come to: the formulas a field takes, by the kinds of value it does something
//! with, and what each word of a formula gives. Whoever writes a formula is offered by it, and told
//! by it that what they wrote can't stand where it does, before the game is loaded.

use std::borrow::Cow;
use std::ops::Deref;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

use super::formula::Formula;
use super::{RunnerKind, ValueType, VariableType};
use crate::core::content::{SchemaMark, serial};

/// What a field takes of a formula, as [`SchemaMark::ComesTo`] holds it. A formula of a field
/// without the mark may come to anything.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComesTo {
    /// The kinds of value it takes.
    pub types: Vec<ValueType>,
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub inputs: InputsTaken,
    /// Whether it is worked out for each of those a step moves, whom *each* names.
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub each: bool,
    /// The field beside it whose thing holds a value of the kind it takes, where that decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_by: Option<String>,
}

/// The inputs a field takes beside those filled with a value of one of its types.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputsTaken {
    #[default]
    NoMore,
    /// Those filled with a place.
    Places,
    /// Those that name a thing.
    Things,
    Any,
}

impl ComesTo {
    pub fn one_of(types: impl Into<Vec<ValueType>>) -> ComesTo {
        ComesTo {
            types: types.into(),
            ..ComesTo::default()
        }
    }

    /// A value of the kind the thing the field `beside` it names holds.
    pub fn held_by(beside: &str) -> ComesTo {
        ComesTo {
            held_by: Some(beside.to_owned()),
            ..ComesTo::default()
        }
    }

    /// What `schema`, a field's, takes of a formula, where it says.
    pub fn on(schema: &serde_json::Value) -> Option<ComesTo> {
        let mark = SchemaMark::ComesTo.on(schema)?;
        Some(ComesTo::deserialize(mark).expect("the mark holds what it is made of"))
    }

    /// Marks a field with it, as a derive's `transform`.
    pub fn mark(self) -> impl FnMut(&mut Schema) {
        SchemaMark::ComesTo.with(serde_json::to_value(self).expect("names and flags are written"))
    }
}

impl VariableType {
    /// What an input of the type can be filled with: a player by the name they play under too, or as
    /// whoever a formula finds.
    pub fn filled_with(self) -> ComesTo {
        match self {
            VariableType::LocalPlayer => ComesTo::one_of([ValueType::Actor, ValueType::Text]),
            VariableType::GlobalPlayer => {
                ComesTo::one_of([ValueType::Actor, ValueType::GlobalPlayer, ValueType::Text])
            }
            ty => ComesTo::one_of([ty.value_type()]),
        }
    }
}

/// What a word of formulas gives.
#[derive(Clone, Copy, Debug)]
pub enum Gives {
    Always(ValueType),
    /// A whole number where all it is worked out of is whole, any number otherwise.
    Worked,
    /// What the word it asks of someone gives.
    Asked,
    /// What was kept or filled in under the name it holds.
    Named,
    /// Whoever a heading is about: one, or all of those a skill was aimed at.
    Them,
    /// What the thing it names holds, one of these.
    Held(&'static [ValueType]),
    /// What the word its field holds stands for on an owner, where the owner has such a value.
    ByWord(fn(&str, RunnerKind) -> Option<ValueType>),
}

/// Declares formulas by what a field takes of them. Each reads and writes as the formula it holds.
macro_rules! formulas {
    ($($(#[$on:meta])* $name:ident: $takes:expr;)*) => {$(
        $(#[$on])*
        #[derive(Clone, Debug, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Formula);

        impl Deref for $name {
            type Target = Formula;

            fn deref(&self) -> &Formula {
                &self.0
            }
        }

        impl From<Formula> for $name {
            fn from(formula: Formula) -> $name {
                $name(formula)
            }
        }

        impl JsonSchema for $name {
            fn schema_name() -> Cow<'static, str> {
                Cow::Borrowed(stringify!($name))
            }

            fn inline_schema() -> bool {
                true
            }

            fn json_schema(generator: &mut SchemaGenerator) -> Schema {
                let mut schema = Formula::json_schema(generator);
                $takes.mark()(&mut schema);
                schema
            }
        }
    )*};
}

formulas! {
    /// A formula that comes to a number.
    NumberFormula: ComesTo::one_of([ValueType::Number]);
    /// A formula that comes to a whole number.
    WholeFormula: ComesTo::one_of([ValueType::Integer]);
    /// A formula that comes to a yes or a no.
    YesNoFormula: ComesTo::one_of([ValueType::Boolean]);
    /// A formula that names someone.
    Who: ComesTo::one_of([ValueType::Actor]);
    /// A formula that names someone, or several.
    WhoAll: ComesTo::one_of([ValueType::Actors]);
    /// A formula that names someone, who may be a player of another world.
    WhoAnywhere: ComesTo::one_of([ValueType::Actor, ValueType::GlobalPlayer]);
    /// A formula that names someone, who may be a player of another world, or several.
    WhoAllAnywhere: ComesTo::one_of([ValueType::Actors, ValueType::GlobalPlayer]);
    /// A formula that names someone, or a spot.
    WhoOrSpot: ComesTo::one_of([ValueType::Actor, ValueType::Point]);
    /// A formula that names a spot, or those who stand there.
    SpotFormula: ComesTo::one_of([ValueType::Actors, ValueType::Point]);
    /// A formula that names a spot, a stretch of ground, or those who stand there.
    GroundFormula: ComesTo::one_of([ValueType::Actors, ValueType::Point, ValueType::Area]);
    /// Where each of those a step moves is moved to.
    MovedToFormula: ComesTo {
        each: true,
        ..ComesTo::one_of([ValueType::Actors, ValueType::Point])
    };
    /// What each of those a step moves faces.
    MovedFacingFormula: ComesTo {
        each: true,
        ..ComesTo::one_of([ValueType::Actors, ValueType::Point, ValueType::Area])
    };
    /// The input a place is filled in by.
    PlaceInput: ComesTo {
        inputs: InputsTaken::Places,
        ..ComesTo::default()
    };
    /// A formula that names someone, or the input a place is filled in by.
    WhoOrPlaceInput: ComesTo {
        inputs: InputsTaken::Places,
        ..ComesTo::one_of([ValueType::Actor])
    };
    /// A formula that names someone, who may be a player of another world, or the input a place is
    /// filled in by.
    WhoAnywhereOrPlaceInput: ComesTo {
        inputs: InputsTaken::Places,
        ..ComesTo::one_of([ValueType::Actor, ValueType::GlobalPlayer])
    };
    /// A formula that names someone, or an input that may have been left empty.
    WhoOrInput: ComesTo {
        inputs: InputsTaken::Any,
        ..ComesTo::one_of([ValueType::Actor])
    };
    /// The input a thing is named by.
    ThingInput: ComesTo {
        inputs: InputsTaken::Things,
        ..ComesTo::default()
    };
}
