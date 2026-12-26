//! What a thing does to health and mana, and what it asks of fights.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::value::StrDeserializer;
use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::damage_type::{DamageTypeDef, DamageTypeId};
use super::effects::{Damage, DamageOf, DamageSource, Fully, Heal, HealBy};
use super::query::{Hostile, InCombat};
use crate::core::content::SchemaMark;
use crate::core::script::formula::{asking_words, plain_words};
use crate::core::script::{
    After, Arrow, Expr, FallsOn, Formula, Lowering, Mixed, NumberFormula, StepDef, Vocabulary,
    WhoAllAnywhere, read_mixed,
};
use crate::systems::actor::steps::said;
use crate::systems::stat::Vital;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<DamageStep>("damage")
        .step::<HealStep>("heal")
        .word::<InCombatWord>("in_combat")
        .word::<HostileWord>("hostile")
        .word::<BlowWord>("blow")
        .word::<HarmWord>("harm")
        .word::<AbsorbedWord>("absorbed");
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

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DamageStep {
    pub takes: Option<Vital>,
    #[schemars(transform = SchemaMark::Lacked.with("a type, or no type"))]
    pub r#type: Option<BlowType>,
    pub by_weapon: Option<bool>,
    pub amount: NumberFormula,
    pub penetration: Option<NumberFormula>,
    pub to_shields: Option<NumberFormula>,
    pub who: Option<WhoAllAnywhere>,
}

impl StepDef for DamageStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Them)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let takes = self.takes.unwrap_or_default();
        let by_weapon = self.by_weapon.unwrap_or(false);
        let of = match self.r#type {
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
        let effect = Damage {
            who: cx.who(&self.who),
            takes,
            of,
            by: cx.formula(&self.amount),
            penetration: cx.formula_if(&self.penetration),
            to_shields: cx.formula_if(&self.to_shields),
            next: Arrow::default(),
        };
        cx.effect(effect, &after)
    }
}

/// How much is healed: a number of points, or all that is lacking.
#[derive(Clone)]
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

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealStep {
    pub restores: Option<Vital>,
    pub amount: HealAmount,
    pub who: Option<WhoAllAnywhere>,
}

impl StepDef for HealStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Them)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let effect = Heal {
            who: cx.who(&self.who),
            restores: self.restores.unwrap_or_default(),
            by: match &self.amount {
                HealAmount::Full => HealBy::Full(Fully::Full),
                HealAmount::Points(points) => HealBy::Amount(cx.formula(points)),
            },
            next: Arrow::default(),
        };
        cx.effect(effect, &after)
    }
}

/// What dealt a blow, or that it broke a shield.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BlowIs {
    Skill,
    Status,
    Shield,
}

const NO_BLOW: &str = "there is no blow here";

asking_words! {
    InCombatWord {} gives Boolean => |_word, _cx, of| Expr::query(InCombat { of });
    HostileWord {} gives Boolean => |_word, cx, of| Expr::query(Hostile { actor: said(of) });
}

plain_words! {
    BlowWord { is: BlowIs } gives Boolean told as ["by_skill", "by_status", "broke_shield"] => |word, cx| cx.told(
        match word.is {
            BlowIs::Skill => "by_skill",
            BlowIs::Status => "by_status",
            BlowIs::Shield => "broke_shield",
        },
        NO_BLOW,
    );
    HarmWord {} gives Number told as ["amount"] => |_word, cx| cx.told("amount", NO_BLOW);
    AbsorbedWord {} gives Number told as ["absorbed"] => |_word, cx| cx.told("absorbed", NO_BLOW);
}
