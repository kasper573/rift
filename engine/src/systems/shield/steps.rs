//! What a thing does to shields.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::effects::{HoldShield, StripShield};
use crate::core::content::SchemaMark;
use crate::core::script::{
    After, Arrow, FallsOn, Lowering, NumberFormula, RowDef, ScriptEffect, StepDef, Vocabulary,
    WhoAllAnywhere,
};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<StripShieldStep>("strip_shield")
        .row::<ShieldRow>("shield");
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StripShieldStep {
    #[schemars(transform = SchemaMark::Share.with(true))]
    pub share: Option<NumberFormula>,
    pub points: Option<NumberFormula>,
    pub who: Option<WhoAllAnywhere>,
}

impl StepDef for StripShieldStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Them)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let (by, share) = match (&self.share, &self.points) {
            (Some(share), None) => (share, true),
            (None, Some(points)) => (points, false),
            _ => {
                cx.fault("one of two", "a share or points");
                return after;
            }
        };
        let effect = StripShield {
            who: cx.who(&self.who),
            by: cx.formula(by),
            share,
            next: Arrow::default(),
        };
        cx.effect(effect, &after)
    }
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShieldRow {
    #[schemars(transform = SchemaMark::Lacked.with("an amount"))]
    pub points: NumberFormula,
    pub stays: Option<bool>,
}

impl RowDef for ShieldRow {
    fn lower(&self, cx: &mut Lowering) -> ScriptEffect {
        ScriptEffect::new(HoldShield {
            by: cx.formula(&self.points),
            stays: self.stays.unwrap_or(false),
            next: Arrow::default(),
        })
    }
}
