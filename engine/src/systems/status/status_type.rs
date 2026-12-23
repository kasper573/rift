use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{ContentFile, ContentId, ImageRef, NamedContent, RowCheck, SchemaMark};

pub type StatusTypeId = ContentId<StatusTypeDef>;

/// A kind of status, by the name players are told: what a status's tooltip shows it as, and what
/// a cure, a count or a ward can single out.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusTypeDef {
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub name: String,
    pub icon: ImageRef,
    #[schemars(extend("default" = ""))]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub description: String,
}

impl ContentFile for StatusTypeDef {
    const TABLE: &'static str = "status_type";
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
