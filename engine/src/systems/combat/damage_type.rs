use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    ContentFile, ContentId, FileShape, ImageRef, NamedContent, RowCheck, SchemaMark, serial,
};

pub type DamageTypeId = ContentId<DamageTypeDef>;

/// A kind of damage, by the name players are told: what a blow is made of, and what a
/// resistance is against.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DamageTypeDef {
    /// The damage type's name, as players see it.
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub name: String,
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
