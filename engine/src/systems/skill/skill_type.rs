use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{ContentFile, ContentId, ImageRef, NamedContent, Nearby, RowCheck};

pub type SkillTypeId = ContentId<SkillTypeDef>;

/// A kind of skill, by the name players are told: what a skill's card shows it as, and what a
/// ban, a `cast` event or a might can single out.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillTypeDef {
    pub name: String,
    pub icon: ImageRef,
    #[schemars(extend("default" = ""))]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// Which skills are meant: all of them, those of any of some types, or all but those of some.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SkillSet {
    #[default]
    All,
    Of(Vec<SkillTypeId>),
    But(Vec<SkillTypeId>),
}

impl SkillSet {
    pub fn is_all(&self) -> bool {
        *self == SkillSet::All
    }

    /// Whether a skill of the types `types` is one of those meant.
    pub fn holds(&self, types: &[SkillTypeId]) -> bool {
        match self {
            SkillSet::All => true,
            SkillSet::Of(meant) => meant.iter().any(|kind| types.contains(kind)),
            SkillSet::But(spared) => !spared.iter().any(|kind| types.contains(kind)),
        }
    }
}

impl ContentFile for SkillTypeDef {
    const TABLE: &'static str = "skill_type";
    const SAVED: bool = true;

    fn fresh(near: &Nearby) -> Result<SkillTypeDef, String> {
        Ok(SkillTypeDef {
            name: near.name(),
            icon: near.image()?,
            description: String::new(),
        })
    }

    fn check(&self, check: &mut RowCheck) {
        check.text("/name", &self.name, 1, 40);
        check.text("/description", &self.description, 0, 200);
    }
}

impl NamedContent for SkillTypeDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}
