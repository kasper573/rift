//! Model presets: whole looks with names of their own, which a class starts a character in and a
//! test character or an NPC may wear.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::appearance::{self, Appearance};
use super::model::{self, ActorModel};
use crate::core::content::{Content, ContentFile, ContentId, Loading, Nearby, RowCheck};

pub type ModelPresetId = ContentId<ModelPresetDef>;

/// A whole look, kept apart so every file that wants it can name it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ModelPresetDef(pub Appearance);

impl ContentFile for ModelPresetDef {
    const TABLE: &'static str = "model_preset";
    const SAVED: bool = true;

    fn fresh(near: &Nearby) -> Result<ModelPresetDef, String> {
        Ok(ModelPresetDef(Appearance::of(near.file()?)))
    }
}

/// Every preset's parts and colours fit its model, and every part has a mesh.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, def) in loading.rows::<ModelPresetDef>(&content) {
        let mut check = RowCheck::default();
        if ActorModel::loaded(&content, def.0.model).is_some() {
            appearance::check(&content, &def.0, "", &mut check);
            model::check_meshed(&content, &def.0.parts, "/parts", &mut check);
        }
        loading.row_errors(id, check);
    }
}

/// A look as a file states it: its own, or a model preset's.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LookSource {
    Preset(PresetLook),
    Own(Appearance),
}

/// A look that is a model preset's.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetLook {
    pub preset: ModelPresetId,
}

impl LookSource {
    /// The look it stands for.
    pub fn resolve<'c>(&'c self, content: &'c Content) -> &'c Appearance {
        match self {
            LookSource::Preset(look) => &look.preset.get(content).0,
            LookSource::Own(appearance) => appearance,
        }
    }
}

impl LookSource {
    /// The look it holds itself, when it names no preset.
    pub fn own(&self) -> Option<&Appearance> {
        match self {
            LookSource::Own(appearance) => Some(appearance),
            LookSource::Preset(_) => None,
        }
    }
}

impl From<Appearance> for LookSource {
    fn from(appearance: Appearance) -> LookSource {
        LookSource::Own(appearance)
    }
}
