use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{ContentFile, ContentId, ImageRef, NamedContent, Nearby, RowCheck};

pub type StatusTypeId = ContentId<StatusTypeDef>;

/// A kind of status, by the name players are told: what a status's tooltip shows it as, and what
/// a cure, a count or a ward can single out.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusTypeDef {
    pub name: String,
    pub icon: ImageRef,
    #[schemars(extend("default" = ""))]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

impl ContentFile for StatusTypeDef {
    const TABLE: &'static str = "status_type";
    const SAVED: bool = true;

    fn fresh(near: &Nearby) -> Result<StatusTypeDef, String> {
        Ok(StatusTypeDef {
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

impl NamedContent for StatusTypeDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}
