//! What a thing does to shields.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::effects::{HoldShield, StripShield};
use crate::core::content::SchemaMark;
use crate::core::script::{
    Arrow, Entry, Lowering, NumberFormula, RowDef, Says, ScriptEffect, StepDef, StepGroup,
    Vocabulary, WhoAllAnywhere,
};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<StripShieldStep>(
            "strip_shield",
            StepGroup::Fight,
            Says::new(
                "Strip shield",
                "Takes a share or so many points of someone's shields.",
                "*strip shield* of *{who}*< by {share} of it>< by {points} points>",
            ),
        )
        .row::<ShieldRow>(
            "shield",
            Says::new(
                "Shield",
                "Takes blows before health.",
                "*shield* of {points} points<?stays , staying when spent>",
            )
            .counted("points", "shield<?stays , staying when spent>"),
        );
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StripShieldStep {
    #[schemars(transform = SchemaMark::Share.with(true))]
    pub share: Option<NumberFormula>,
    pub points: Option<NumberFormula>,
    #[schemars(transform = SchemaMark::Lacked.with("someone"))]
    pub who: WhoAllAnywhere,
}

impl StepDef for StripShieldStep {
    fn lower(&self, cx: &mut Lowering) -> Entry {
        let (by, share) = match (&self.share, &self.points) {
            (Some(share), None) => (share, true),
            (None, Some(points)) => (points, false),
            _ => {
                cx.fault("one of two", "a share or points");
                return Entry::Through(Arrow::default());
            }
        };
        let effect = StripShield {
            who: cx.whom(&self.who),
            by: cx.formula(by),
            share,
            next: Arrow::default(),
        };
        cx.effect(effect)
    }
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShieldRow {
    #[schemars(transform = SchemaMark::Lacked.with("an amount"))]
    pub points: NumberFormula,
    #[schemars(extend("default" = false))]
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
