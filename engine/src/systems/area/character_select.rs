//! The character select scene: an area seen on the client alone and never a world. An account's
//! characters wait in its slots, and one camera looks on from its overlook.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AreaDef, AreaId};
use crate::core::content::{Content, ContentProblem, Loading, RowCheck, SchemaMark, serial};
use crate::core::math::Pos;
use crate::core::units::{Degrees, Meters};
use crate::systems::GameSettings;
use crate::systems::actor::Pose;
use crate::systems::interface::slots;

/// Where a character of the account waits on the character select screen, and how the camera
/// closes in on it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterPlace {
    /// Where the character waits.
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub at: Pos<Meters>,
    /// Which way the character faces.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub facing: Degrees,
    /// How a character waits there while the camera is elsewhere.
    #[schemars(extend("default" = Pose::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub pose: Pose,
    /// The bearing round the character, from its facing, that the camera looks from as it
    /// closes in.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub view: Degrees,
}

/// Where the character select screen's camera looks from while no character is chosen, and the
/// slots an account's characters wait in.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Overlook {
    /// Where the camera looks from.
    #[schemars(with = "serial::PosRow")]
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub eye: Pos<Meters>,
    /// How high above the ground under it the eye is.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub eye_height: Meters,
    /// What the camera looks at.
    #[schemars(with = "serial::PosRow")]
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub target: Pos<Meters>,
    /// How high above the ground under it the camera looks.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub target_height: Meters,
    /// The camera's field of view, top to bottom.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a field of view"))]
    pub fov: Degrees,
    /// Where an account's characters wait: as many as an account may hold. A saved character
    /// holds the number of its slot, so their order is kept.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub slots: Vec<CharacterPlace>,
}

/// Which slot of the character select scene a character waits in: its index among the scene's
/// slots, in their order.
#[derive(
    JsonSchema, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct CharacterPlaceIndex(pub u32);

/// The game's character select area: none in a game whose settings didn't load.
pub fn area(content: &Content) -> Option<AreaId> {
    let settings = content.try_built::<GameSettings>()?;
    settings.interface.character_select_area
}

/// Whether `area` is the character select scene, which is never a world.
pub fn is_select(content: &Content, area: AreaId) -> bool {
    self::area(content) == Some(area)
}

/// The slots of the character select scene, in its order.
pub fn places(content: &Content) -> &[CharacterPlace] {
    overlook(content).map_or(&[], |overlook| &overlook.slots)
}

/// How many slots the character select scene has: how many characters an account may hold.
pub fn place_count(content: &Content) -> u32 {
    places(content).len() as u32
}

/// Where the character select scene's camera looks from while no character is chosen.
pub fn overlook(content: &Content) -> Option<&Overlook> {
    let area = area(content)?;
    let def = content.table::<AreaDef>().get(area)?;
    def.overlook.as_ref()
}

/// The area the game's interface names for it has a camera and a slot at the least, and no other
/// area has either.
pub(super) fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let Some(interface) = slots::try_of(&content) else {
        return;
    };
    let select = interface.character_select_area;
    for (id, def) in loading.rows::<AreaDef>(&content) {
        let mut check = RowCheck::default();
        match &def.overlook {
            None if Some(id) == select => check.problem(
                "/overlook",
                ContentProblem::new(
                    "no overlook",
                    "a character select area with no camera",
                    "Character select needs a camera.",
                ),
            ),
            Some(overlook) if Some(id) == select && overlook.slots.is_empty() => check.error(
                "/overlook/slots",
                "no character slot",
                "none",
                "Character select needs a slot: an account holds as many characters as there are \
                 slots.",
            ),
            Some(_) if Some(id) != select => check.error(
                "/overlook",
                "not the character select scene",
                "a camera for character select",
                "Only the area named under Game › Interface can be character select.",
            ),
            _ => {}
        }
        loading.row_errors(id, check);
    }
}
