use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    ContentFile, ContentId, ImageRef, NamedContent, Nearby, RowCheck, serial,
};

pub type DamageTypeId = ContentId<DamageTypeDef>;

/// A kind of damage, by the name players are told: what a blow is made of, and what a
/// resistance is against.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DamageTypeDef {
    pub name: String,
    pub icon: ImageRef,
    /// Whether the target's Armor lowers it.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub armor: bool,
}

impl ContentFile for DamageTypeDef {
    const TABLE: &'static str = "damage_type";
    const SAVED: bool = true;

    fn fresh(near: &Nearby) -> Result<DamageTypeDef, String> {
        Ok(DamageTypeDef {
            name: near.name(),
            icon: near.image()?,
            armor: false,
        })
    }

    fn check(&self, check: &mut RowCheck) {
        check.text("/name", &self.name, 1, 40);
    }
}

impl NamedContent for DamageTypeDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}
