//! Vitals drawn as bars: the player's own under its skill slots, and those on the plates over
//! actors, coloured as the game sets them, by whether the player's character is the actor's
//! enemy.

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ui::vitals::{Band, BarLook, Held, Shade, Ticks};

use super::{Vital, current, most};
use crate::core::content::RowCheck;
use crate::core::math::{ColorGradient, Rgb};
use crate::systems::shield;

/// How the game colours the bars of vitals.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct VitalBarStyles {
    /// The player's own bars, under its skill slots and on its character's plate.
    pub own: VitalBarColors,
    /// The bars on the plates of those the player's character is an enemy of.
    pub enemies: VitalBarColors,
    /// The bars on the plates of everyone else.
    pub allies: VitalBarColors,
    /// How much health each mark along a plate's health bar stands for.
    pub health_per_mark: f32,
    /// Every how many marks one runs the bar's whole height, where the others reach halfway.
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
        for (set, colors) in [
            ("own", &self.own),
            ("enemies", &self.enemies),
            ("allies", &self.allies),
        ] {
            colors.check(&format!("{pointer}/{set}"), check);
        }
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
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct VitalBarColors {
    pub health: ColorGradient,
    pub mana: ColorGradient,
    /// The trail of what a bar just lost, health, shield or mana alike.
    pub lost: ColorGradient,
    /// The bands a shield passes through from its top edge to its bottom, in order.
    #[schemars(extend("minItems" = 2))]
    pub shield: Vec<ShieldBand>,
}

impl VitalBarColors {
    pub fn look(&self, vital: Vital) -> BarLook {
        let fill = match vital {
            Vital::Health => &self.health,
            Vital::Mana => &self.mana,
        };
        BarLook {
            fill: shade(fill),
            lost: shade(&self.lost),
            shield: self
                .shield
                .iter()
                .map(|band| Band {
                    at: band.at,
                    color: band.color.into(),
                })
                .collect(),
        }
    }

    /// The colour figures of a shield are lettered in: its top band's.
    pub fn shield_figures(&self) -> ui::egui::Color32 {
        self.shield
            .first()
            .map_or(ui::egui::Color32::WHITE, |band| band.color.into())
    }

    fn check(&self, pointer: &str, check: &mut RowCheck) {
        let pointer = format!("{pointer}/shield");
        check.count(&pointer, self.shield.len(), 2, usize::MAX, "bands");
        let mut after = 0.0;
        for (index, band) in self.shield.iter().enumerate() {
            check.range(
                format!("{pointer}/{index}/at"),
                band.at,
                after,
                1.0,
                "share",
            );
            after = band.at;
        }
    }
}

/// A colour a shield passes through, `at` its share of the way from its top edge to its bottom.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ShieldBand {
    /// Where the colour stands, from 0 at the top edge to 1 at the bottom.
    #[schemars(extend("minimum" = 0.0, "maximum" = 1.0))]
    pub at: f32,
    pub color: Rgb,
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
