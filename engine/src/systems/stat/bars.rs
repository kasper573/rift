//! Vitals drawn as bars: the player's own under its skill slots, and those on the plates over
//! actors, coloured as the game sets them, by whether the player's character is the actor's
//! enemy.

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ui::vitals::{BarLook, Held, Shade, Ticks};

use super::{Vital, current, most};
use crate::core::content::RowCheck;
use crate::core::math::ColorGradient;
use crate::systems::shield;

/// How the game colours the bars of vitals.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VitalBarStyles {
    /// The player's own bars, under its skill slots and on its character's plate.
    pub own: VitalBarColors,
    /// The bars on the plates of those the player's character is an enemy of.
    pub enemies: VitalBarColors,
    /// The bars on the plates of everyone else.
    pub allies: VitalBarColors,
    /// How much health each mark along a plate's health bar stands for.
    pub health_per_mark: f32,
    /// Every how many marks one runs the bar's whole height.
    pub marks_per_bold: u32,
}

impl VitalBarStyles {
    pub fn check(&self, pointer: &str, check: &mut RowCheck) {
        check.at_least(
            format!("{pointer}/health_per_mark"),
            self.health_per_mark,
            f32::EPSILON,
            "health",
        );
    }

    /// The colours of the plate of one who stands as `relation` to the player's character.
    pub fn toward(&self, relation: PlateRelation) -> &VitalBarColors {
        match relation {
            PlateRelation::Own => &self.own,
            PlateRelation::Ally => &self.allies,
            PlateRelation::Enemy => &self.enemies,
        }
    }

    /// The marks along a plate's health bar.
    pub fn ticks(&self) -> Ticks {
        Ticks {
            every: self.health_per_mark,
            bold: self.marks_per_bold,
        }
    }
}

/// How the wearer of a plate stands to the player's character, which its bars are coloured by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlateRelation {
    /// The player's character itself.
    Own,
    Ally,
    Enemy,
}

/// The colours of one set of bars, each shaded from its top edge to its bottom one.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VitalBarColors {
    pub health: ColorGradient,
    /// The trail of the health a blow just took.
    pub health_lost: ColorGradient,
    pub shield: ColorGradient,
    /// The trail of the shield a blow just took, or that ran out.
    pub shield_lost: ColorGradient,
    pub mana: ColorGradient,
    /// The trail of the mana just spent.
    pub mana_lost: ColorGradient,
}

impl VitalBarColors {
    pub fn look(&self, vital: Vital) -> BarLook {
        let (fill, lost) = match vital {
            Vital::Health => (&self.health, &self.health_lost),
            Vital::Mana => (&self.mana, &self.mana_lost),
        };
        BarLook {
            fill: shade(fill),
            lost: shade(lost),
            shield: shade(&self.shield),
            shield_lost: shade(&self.shield_lost),
        }
    }
}

/// How much of `vital` `actor` holds, and of health the shield laid over it, as its bar shows.
pub fn held(world: &World, actor: Entity, vital: Vital) -> Held {
    Held {
        now: current(world, actor, vital).max(0.0),
        most: most(world, actor, vital),
        shield: match vital {
            Vital::Health => shield::widget::shown(world, actor),
            Vital::Mana => 0.0,
        },
    }
}

fn shade(gradient: &ColorGradient) -> Shade {
    Shade {
        top: gradient.from.into(),
        bottom: gradient.to.into(),
    }
}
