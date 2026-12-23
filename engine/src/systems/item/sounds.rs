use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::audio::playback::SfxId;
use crate::core::content::{ContentFile, ContentId, FileShape, SchemaMark};

pub type ItemSoundsId = ContentId<ItemSoundsDef>;

/// How things of one sort sound as they are handled: every item that sounds alike names one set.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemSoundsDef {
    /// Heard when one is picked up.
    #[schemars(title = "Picked up")]
    pub pick_up: SfxId,
    /// Heard when one is traded.
    #[schemars(title = "Traded")]
    pub trade: SfxId,
    /// Heard when one is dropped.
    #[schemars(title = "Dropped")]
    pub drop: SfxId,
    /// Heard when one is used.
    #[schemars(transform = SchemaMark::Blank.with("silent"))]
    #[serde(rename = "use", default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Used")]
    pub on_use: Option<SfxId>,
}

impl ContentFile for ItemSoundsDef {
    const TABLE: &'static str = "sounds";
    const ONE: &'static str = "sound_set";
    const SHAPE: FileShape = FileShape::Row;
}
