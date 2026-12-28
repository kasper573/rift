//! What a thing does to health and mana, and what it asks of fights.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::value::StrDeserializer;
use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

use super::damage_type::{DamageTypeDef, DamageTypeId};
use super::effects::{Damage, DamageOf, DamageSource, Fully, Heal, HealBy};
use super::query::{Hostile, InCombat};
use crate::core::content::SchemaMark;
use crate::core::script::formula::asking_words;
use crate::core::script::steps::plain_steps;
use crate::core::script::{
    Arrow, Expr, Formula, Mixed, NumberFormula, Says, StepGroup, Vocabulary, WhoAllAnywhere,
    WordForm, WordSays, read_mixed,
};
use crate::systems::actor::steps::said;
use crate::systems::stat::Vital;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<DamageStep>(
            "damage",
            StepGroup::Fight,
            Says::new(
                "Damage",
                "A blow to someone's health, or a drain of their mana.",
                "*damage {who}*, <{type}, >by {amount}<, taking {takes}>",
            )
            .counted("amount", "damage"),
        )
        .step::<HealStep>(
            "heal",
            StepGroup::Fight,
            Says::new(
                "Heal",
                "Gives back health or mana.",
                "*heal {who}* {amount}< {restores}>",
            )
            .counted("amount", "heal"),
        )
        .word::<InCombatWord>(
            "in_combat",
            WordSays::new(WordForm::call(&[]), "Whether someone fights"),
        )
        .word::<HostileWord>(
            "hostile",
            WordSays::new(WordForm::call(&[]), "Whether someone is hostile"),
        );
}

/// What a blow is made of: a type, or none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlowType {
    Typed(DamageTypeId),
    None,
}

const NO_TYPE: &str = "none";

impl BlowType {
    fn named(self) -> Option<DamageTypeId> {
        match self {
            BlowType::Typed(kind) => Some(kind),
            BlowType::None => None,
        }
    }
}

impl Serialize for BlowType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            BlowType::Typed(kind) => kind.serialize(serializer),
            BlowType::None => serializer.serialize_str(NO_TYPE),
        }
    }
}

impl<'de> Deserialize<'de> for BlowType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<BlowType, D::Error> {
        let text = String::deserialize(deserializer)?;
        if text == NO_TYPE {
            return Ok(BlowType::None);
        }
        DamageTypeId::deserialize(StrDeserializer::new(&text)).map(BlowType::Typed)
    }
}

impl JsonSchema for BlowType {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("BlowType")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let kind = generator.subschema_for::<crate::core::content::ContentId<DamageTypeDef>>();
        json_schema!({ "anyOf": [{ "type": "string", "const": NO_TYPE }, kind] })
    }
}

plain_steps! {
    DamageStep {
        #[schemars(extend("default" = Vital::default()))]
        takes: Option<Vital>,
        #[schemars(transform = SchemaMark::Lacked.with("a type, or no type"))]
        r#type: Option<BlowType>,
        #[schemars(extend("default" = false))]
        by_weapon: Option<bool>,
        amount: NumberFormula,
        penetration: Option<NumberFormula>,
        to_shields: Option<NumberFormula>,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAllAnywhere,
    } => |step, cx| {
        let takes = step.takes.unwrap_or_default();
        let by_weapon = step.by_weapon.unwrap_or(false);
        let of = match step.r#type {
            None if takes == Vital::Health => {
                cx.lacks("the type of the damage, or `none`");
                None
            }
            None => None,
            Some(kind) if by_weapon => Some(DamageOf::Read(DamageSource::HeldWeapon {
                otherwise: kind.named(),
            })),
            Some(kind) => kind.named().map(DamageOf::Type),
        };
        Damage {
            who: cx.whom(&step.who),
            takes,
            of,
            by: cx.formula(&step.amount),
            penetration: cx.formula_if(&step.penetration),
            to_shields: cx.formula_if(&step.to_shields),
            next: Arrow::default(),
        }
    };
    HealStep {
        #[schemars(extend("default" = Vital::default()))]
        restores: Option<Vital>,
        amount: HealAmount,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAllAnywhere,
    } => |step, cx| Heal {
        who: cx.whom(&step.who),
        restores: step.restores.unwrap_or_default(),
        by: match &step.amount {
            HealAmount::Full => HealBy::Full(Fully::Full),
            HealAmount::Points(points) => HealBy::Amount(cx.formula(points)),
        },
        next: Arrow::default(),
    };
}

/// How much is healed: a number of points, or all that is lacking.
#[derive(Clone, PartialEq)]
pub enum HealAmount {
    Full,
    Points(NumberFormula),
}

const FULL: &str = "full";

impl From<Formula> for HealAmount {
    fn from(formula: Formula) -> HealAmount {
        HealAmount::Points(formula.into())
    }
}

impl<'de> Mixed<'de> for HealAmount {
    const EXPECTING: &'static str = "a formula, or `full`";

    fn from_text<E: de::Error>(text: &str) -> Result<HealAmount, E> {
        if text == FULL {
            Ok(HealAmount::Full)
        } else {
            Err(E::unknown_variant(text, &[FULL]))
        }
    }
}

impl<'de> Deserialize<'de> for HealAmount {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<HealAmount, D::Error> {
        read_mixed(deserializer)
    }
}

impl Serialize for HealAmount {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            HealAmount::Full => serializer.serialize_str(FULL),
            HealAmount::Points(points) => points.serialize(serializer),
        }
    }
}

impl JsonSchema for HealAmount {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("HealAmount")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let points = generator.subschema_for::<NumberFormula>();
        json_schema!({ "anyOf": [{ "type": "string", "const": FULL }, points] })
    }
}

asking_words! {
    InCombatWord {} gives Boolean => |_word, _cx, of| Expr::query(InCombat { of });
    HostileWord {} gives Boolean => |_word, cx, of| Expr::query(Hostile { actor: said(of) });
}
