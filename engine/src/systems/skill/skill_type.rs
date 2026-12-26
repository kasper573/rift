use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    ContentFile, ContentId, FileShape, ImageRef, NamedContent, RowCheck, SchemaMark,
};

pub type SkillTypeId = ContentId<SkillTypeDef>;

/// A kind of skill, by the name players are told: what a skill's card shows it as, and what a
/// ban, an event of a skill's use or a damage bonus can single out.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillTypeDef {
    /// The kind's name, as players see it.
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub name: String,
    /// The picture that stands for it.
    pub icon: ImageRef,
    /// What players read about it.
    #[schemars(transform = SchemaMark::Blank.with("no description"))]
    #[schemars(extend("default" = ""))]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[schemars(transform = SchemaMark::Words.with(true))]
    #[schemars(transform = SchemaMark::Prose.with(true))]
    pub description: String,
}

/// Which skills are meant: all of them, those of any of some types, or all but those of some.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SkillSet {
    #[default]
    All,
    /// Skills of any of these types.
    Of(Vec<SkillTypeId>),
    /// Every skill except those of these types.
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
    const TABLE: &'static str = "skill_types";
    const ONE: &'static str = "skill_type";
    const SHAPE: FileShape = FileShape::Row;
    const SAVED: bool = true;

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
