use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    ContentFile, ContentId, FileShape, GameText, ImageRef, NameForms, NamedContent, RowCheck,
    SchemaMark, serial,
};

pub type DamageTypeId = ContentId<DamageTypeDef>;

/// A kind of damage, by the name players are told: what a blow is made of, and what a
/// resistance is against.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DamageTypeDef {
    /// The damage type's name, as players see it.
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// The picture that stands for it.
    pub icon: ImageRef,
    /// Whether the target's Armor lowers it.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    #[schemars(title = "Lowered by armour")]
    pub armor: bool,
}

impl ContentFile for DamageTypeDef {
    const TABLE: &'static str = "damage_types";
    const ONE: &'static str = "damage_type";
    const SHAPE: FileShape = FileShape::Row;
    const SAVED: bool = true;

    fn check(&self, check: &mut RowCheck) {
        check.text("/name", &self.name, 1, 40);
    }
}

impl NamedContent for DamageTypeDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}
