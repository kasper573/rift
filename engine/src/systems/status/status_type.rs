use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    ContentFile, ContentId, FileShape, GameText, ImageRef, NameForms, NamedContent, RowCheck,
    SchemaMark,
};

pub type StatusTypeId = ContentId<StatusTypeDef>;

/// A kind of status, by the name players are told: what a status's tooltip shows it as, what a cure,
/// a count or a ward can single out, and whether it harms who carries it.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusTypeDef {
    /// The type's name, as players see it.
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// The picture a status's card marks the kind with.
    #[schemars(transform = SchemaMark::Blank.with("no mark"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<ImageRef>,
    /// What players read about it.
    #[schemars(extend("default" = ""))]
    #[serde(default, skip_serializing_if = "GameText::is_empty")]
    #[schemars(transform = SchemaMark::Blank.with("no description"))]
    #[schemars(transform = SchemaMark::Prose.with(true))]
    pub description: GameText,
    /// Whether a status of the kind is harmful, unless the status says otherwise.
    pub harmful: bool,
}

impl ContentFile for StatusTypeDef {
    const TABLE: &'static str = "status_types";
    const ONE: &'static str = "status_kind";
    const SHAPE: FileShape = FileShape::Row;
    const SAVED: bool = true;

    fn check(&self, check: &mut RowCheck) {
        check.text("/name", &self.name, 1, 40);
        check.text("/description", &self.description, 0, 200);
    }
}

impl NamedContent for StatusTypeDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}
