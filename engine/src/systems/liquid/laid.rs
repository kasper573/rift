//! Liquid an area's scene lays on its ground, beside what the area's tiles hold: a body drawn
//! with one point, and a patch of the tiles' liquid kept dry.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{RowCheck, serial};
use crate::core::ground::BODY_REACH;
use crate::core::math::Pos;
use crate::core::units::Meters;
use crate::systems::liquid::LiquidId;

/// Liquid a scene lays on its area's ground.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "as", rename_all = "snake_case", deny_unknown_fields)]
pub enum LiquidLaid {
    /// A body of `liquid` filling the hollow round `at` up to `level`: it lies wherever the
    /// ground lies lower and is joined to the point by ground that does, so its shore is
    /// wherever the ground rises over the level. It spreads no farther than `within` of the
    /// point, and the hollow must hold it within that.
    Body {
        liquid: LiquidId,
        #[schemars(with = "serial::PosRow")]
        #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
        at: Pos<Meters>,
        level: Meters,
        within: Meters,
    },
    /// A patch kept dry: none of the liquid the area's tiles hold lies inside `outline`.
    Dry {
        #[schemars(with = "Vec<serial::PosRow>")]
        #[serde(
            serialize_with = "serial::points",
            deserialize_with = "serial::points_from"
        )]
        outline: Vec<Pos<Meters>>,
    },
}

impl LiquidLaid {
    /// The middle of what it lays.
    pub fn anchor(&self) -> Pos<Meters> {
        match self {
            LiquidLaid::Body { at, .. } => *at,
            LiquidLaid::Dry { outline } => {
                let count = outline.len().max(1) as f64;
                let sum = outline
                    .iter()
                    .fold((0.0, 0.0), |sum, at| (sum.0 + at.x, sum.1 + at.y));
                Pos::new(sum.0 / count, sum.1 / count)
            }
        }
    }

    /// Every point that places it on the ground.
    pub fn points_mut(&mut self) -> Vec<&mut Pos<Meters>> {
        match self {
            LiquidLaid::Body { at, .. } => vec![at],
            LiquidLaid::Dry { outline } => outline.iter_mut().collect(),
        }
    }

    pub fn points(&self) -> Vec<Pos<Meters>> {
        match self {
            LiquidLaid::Body { at, .. } => vec![*at],
            LiquidLaid::Dry { outline } => outline.clone(),
        }
    }

    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        match self {
            LiquidLaid::Body { within, .. } => cx.range(
                format!("{pointer}/within"),
                within.0,
                1.0,
                BODY_REACH.0,
                "meters",
            ),
            LiquidLaid::Dry { outline } => {
                cx.at_least(format!("{pointer}/outline"), outline.len(), 3, "corners");
            }
        }
    }
}
