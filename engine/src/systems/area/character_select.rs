//! The character select scene: an area every game provides as a fixture, seen on the client alone
//! and never a world. An account's characters wait at its places, and one camera looks on from
//! its overlook.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::scene::{ModuleNode, SceneNode};
use super::{AreaDef, AreaId, AreaModule, Flattened, module_pointer, placed};
use crate::core::content::{Content, ContentFile, Fixture, Nearby, RowCheck, serial};
use crate::core::math::{Offset, Pos};
use crate::core::units::{Degrees, Meters};
use crate::systems::actor::Pose;

/// The areas every game provides at their place under `fixtures/`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::IntoStaticStr, strum::VariantArray)]
#[strum(serialize_all = "snake_case")]
pub enum AreaFixture {
    /// Where the account's characters wait to be chosen, made and deleted.
    CharacterSelect,
}

impl Fixture for AreaFixture {
    type Row = AreaDef;
    const FOLDER: Option<&'static str> = None;

    /// A fresh area holding a place in its middle and an overlook on it from the south.
    fn fresh(self, near: &Nearby) -> Result<AreaDef, String> {
        let mut area = AreaDef::fresh(near)?;
        let middle = area.size.bounds().center();
        let place = CharacterPlace {
            at: middle,
            facing: Degrees::default(),
            pose: Pose::Idle,
            view: Degrees::default(),
        };
        let overlook = Overlook {
            eye: middle + Offset::new(0.0, 5.0),
            eye_height: Meters(2.0),
            target: middle,
            target_height: Meters(1.0),
            fov: Degrees(40.0),
        };
        Arc::make_mut(&mut area.scene).extend(
            [
                AreaModule::CharacterPlace(place),
                AreaModule::Overlook(overlook),
            ]
            .map(|module| SceneNode::module(ModuleNode::new(module))),
        );
        Ok(area)
    }
}

/// Where a character of the account waits on the character select screen, and how the camera
/// closes in on it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterPlace {
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub at: Pos<Meters>,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub facing: Degrees,
    /// How a character waits there while the camera is elsewhere.
    #[schemars(extend("default" = Pose::default()))]
    #[serde(default, skip_serializing_if = "is_idle")]
    pub pose: Pose,
    /// The bearing round the character, from its facing, that the camera looks from as it
    /// closes in.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub view: Degrees,
}

/// Where the character select screen's camera looks from while no character is chosen.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overlook {
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub eye: Pos<Meters>,
    /// How high above the ground under it the eye is.
    pub eye_height: Meters,
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub target: Pos<Meters>,
    /// How high above the ground under it the camera looks.
    pub target_height: Meters,
    /// The camera's field of view, top to bottom.
    pub fov: Degrees,
}

/// Which place of the character select scene a character waits at: its index among the scene's
/// places, in the scene's order.
#[derive(
    JsonSchema, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct CharacterPlaceIndex(pub u32);

/// The game's character select area.
pub fn area(content: &Content) -> Option<AreaId> {
    content.by_path::<AreaDef>(&AreaFixture::CharacterSelect.path())
}

/// Whether `area` is the character select scene, which is never a world.
pub fn is_select(content: &Content, area: AreaId) -> bool {
    self::area(content) == Some(area)
}

/// The places of the character select scene, in its order.
pub fn places(content: &Content) -> Vec<&CharacterPlace> {
    self::area(content).map_or_else(Vec::new, |area| {
        placed(content, area)
            .iter()
            .filter_map(|placed| match &placed.module {
                AreaModule::CharacterPlace(place) => Some(place),
                _ => None,
            })
            .collect()
    })
}

/// How many places the character select scene has: how many characters an account may hold.
pub fn place_count(content: &Content) -> u32 {
    places(content).len() as u32
}

/// Where the character select scene's camera looks from while no character is chosen.
pub fn overlook(content: &Content) -> Option<&Overlook> {
    let area = self::area(content)?;
    placed(content, area)
        .iter()
        .find_map(|placed| match &placed.module {
            AreaModule::Overlook(overlook) => Some(overlook),
            _ => None,
        })
}

/// Holds the modules of `area` to the scene's rules: its places and its overlook belong to the
/// character select scene alone, which has a place at the least and one overlook.
pub(super) fn check_modules(
    content: &Content,
    area: AreaId,
    modules: &[Flattened],
    check: &mut RowCheck,
) {
    let select = is_select(content, area);
    let mut overlooks = 0;
    let mut places = 0;
    for placed in modules {
        let kind = match &placed.module {
            AreaModule::CharacterPlace(_) => {
                places += 1;
                "a character place"
            }
            AreaModule::Overlook(_) => {
                overlooks += 1;
                if select && overlooks > 1 {
                    check.error(
                        module_pointer(placed, ""),
                        "second overlook",
                        "another overlook in the character select scene",
                        "one overlook, where the camera looks from",
                    );
                }
                "an overlook"
            }
            _ => continue,
        };
        if !select {
            check.error(
                module_pointer(placed, ""),
                "not the character select scene",
                format!("{kind} in an area that isn't the character select scene"),
                format!(
                    "character places and the overlook only in {}",
                    AreaFixture::CharacterSelect.path()
                ),
            );
        }
    }
    if select {
        if places == 0 {
            check.error(
                "",
                "no character place",
                "a character select scene with no place for a character",
                "a character place at the least: an account holds as many characters as it has",
            );
        }
        if overlooks == 0 {
            check.error(
                "",
                "no overlook",
                "a character select scene with no overlook",
                "an overlook, where the camera looks from while no character is chosen",
            );
        }
    }
}

fn is_idle(pose: &Pose) -> bool {
    *pose == Pose::Idle
}
