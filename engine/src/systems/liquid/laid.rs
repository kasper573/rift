//! Liquid an area's scene lays on its ground, beside what the area's tiles hold: a body drawn
//! with one point, a path drawn from where it rises to where it ends, and a patch of the tiles'
//! liquid kept dry.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{RowCheck, serial};
use crate::core::ground::{BODY_REACH, BedPoint, GROUNDWORK_REACH, Groundwork};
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
    /// A path of `liquid` from where it rises to where it ends, `width` across and `depth`
    /// deep. The ground is cut into its bed: lowered along the path so that the liquid's
    /// surface never rises on the way down, the banks coming back to the ground as it lay over
    /// `bank` metres either side. Over a rise the bed is cut deeper to keep falling, as deep
    /// as `deepest_cut` under the ground as it lay and no deeper. A path that ends in a body,
    /// or in liquid the area's tiles hold, runs down to that liquid's level.
    Path {
        liquid: LiquidId,
        #[schemars(with = "Vec<serial::PosRow>")]
        #[serde(
            serialize_with = "serial::points",
            deserialize_with = "serial::points_from"
        )]
        points: Vec<Pos<Meters>>,
        width: Meters,
        depth: Meters,
        bank: Meters,
        deepest_cut: Meters,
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
            LiquidLaid::Path { points, .. } | LiquidLaid::Dry { outline: points } => {
                let count = points.len().max(1) as f64;
                let sum = points
                    .iter()
                    .fold((0.0, 0.0), |sum, at| (sum.0 + at.x, sum.1 + at.y));
                Pos::new(sum.0 / count, sum.1 / count)
            }
        }
    }

    /// The bed a path cuts, running down to the liquid at `joins` where it ends in any: none
    /// for what is no path.
    pub fn bed(&self, joins: Option<Meters>) -> Option<Groundwork> {
        let LiquidLaid::Path {
            points,
            width,
            depth,
            bank,
            deepest_cut,
            ..
        } = self
        else {
            return None;
        };
        Some(Groundwork::Bed {
            path: points
                .iter()
                .map(|at| BedPoint {
                    at: *at,
                    width: *width,
                    depth: *depth,
                })
                .collect(),
            bank: *bank,
            deepest: *deepest_cut,
            joins,
        })
    }

    /// Every point that places it on the ground.
    pub fn points_mut(&mut self) -> Vec<&mut Pos<Meters>> {
        match self {
            LiquidLaid::Body { at, .. } => vec![at],
            LiquidLaid::Path { points, .. } | LiquidLaid::Dry { outline: points } => {
                points.iter_mut().collect()
            }
        }
    }

    pub fn points(&self) -> Vec<Pos<Meters>> {
        match self {
            LiquidLaid::Body { at, .. } => vec![*at],
            LiquidLaid::Path { points, .. } | LiquidLaid::Dry { outline: points } => points.clone(),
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
            LiquidLaid::Path {
                points,
                width,
                depth,
                bank,
                deepest_cut,
                ..
            } => {
                cx.at_least(format!("{pointer}/points"), points.len(), 2, "points");
                cx.range(format!("{pointer}/width"), width.0, 0.5, 64.0, "meters");
                cx.range(format!("{pointer}/depth"), depth.0, 0.05, 32.0, "meters");
                cx.range(
                    format!("{pointer}/bank"),
                    bank.0,
                    0.5,
                    GROUNDWORK_REACH.0,
                    "meters",
                );
                cx.range(
                    format!("{pointer}/deepest_cut"),
                    deepest_cut.0,
                    depth.0,
                    256.0,
                    "meters",
                );
            }
            LiquidLaid::Dry { outline } => {
                cx.at_least(format!("{pointer}/outline"), outline.len(), 3, "corners");
            }
        }
    }
}
