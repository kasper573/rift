//! A piece of a body: skinned meshes bound to one skeleton's rig, those of each build it is cut for
//! and those every build without its own wears. A model is put together from parts, and so are the
//! looks that change it.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::material::BodyMaterialId;
use super::skeleton::{BodyRegion, BuildName, SkeletonId};
use crate::core::content::SchemaMark;
use crate::core::content::{ContentFile, ContentId};
use crate::core::content::{FileSize, ModelRef};

pub type ModelPartId = ContentId<ModelPartDef>;

/// Skinned meshes bound to the rig of `skeleton`, each a glTF file of the game folder: `meshes` for
/// every build, and those in `builds` for each build cut its own way. A build with neither does not
/// draw the part. Pieces that only ever go together, such as a pair of sleeves, are one part of
/// several meshes.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPartDef {
    /// The skeleton the meshes are made for.
    pub skeleton: SkeletonId,
    /// The meshes every build wears.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meshes: Vec<ModelRef>,
    /// Meshes cut for particular builds, worn instead.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub builds: BTreeMap<BuildName, Vec<ModelRef>>,
    /// The regions of its skeleton it takes: a part laid over it that covers any of them replaces
    /// it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub covers: Vec<BodyRegion>,
    /// The regions it leaves bare of every other part, as a hood leaves the hair.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub hides: Vec<BodyRegion>,
    /// What its meshes are painted with, made on its skeleton; without one they draw in their own
    /// material, untinted.
    #[schemars(transform = SchemaMark::Blank.with("its own, untinted"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<BodyMaterialId>,
}

// A part is downloaded by every client that sees a body wearing it.
pub const MAX_PART_BYTES: FileSize = FileSize::kib(4 * 1024);

impl ModelPartDef {
    /// The meshes a body of `build` wears: none when the part doesn't draw on it.
    pub fn meshes_for(&self, build: Option<&BuildName>) -> &[ModelRef] {
        build
            .and_then(|build| self.builds.get(build))
            .filter(|meshes| !meshes.is_empty())
            .unwrap_or(&self.meshes)
    }

    /// Whether a body of `build` draws the part.
    pub fn draws_on(&self, build: Option<&BuildName>) -> bool {
        !self.meshes_for(build).is_empty()
    }

    /// Every mesh of the part, with the build it is cut for, `None` for those every build wears.
    pub fn all_meshes(&self) -> impl Iterator<Item = (Option<&BuildName>, &ModelRef)> {
        self.meshes.iter().map(|mesh| (None, mesh)).chain(
            self.builds
                .iter()
                .flat_map(|(build, meshes)| meshes.iter().map(move |mesh| (Some(build), mesh))),
        )
    }
}

impl ContentFile for ModelPartDef {
    const TABLE: &'static str = "model_part";
    const SAVED: bool = true;
}
