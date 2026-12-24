//! A wall standing along a line drawn on an area: faces built over the ground it stands on, or
//! a model repeated along it, open wherever something passes through it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::laid::{
    LaidBuilder, LaidLine, LaidOn, LaidProp, LaidWork, SUNK, WallStation, stand_pieces,
    strip_outline, yaw_along,
};
use super::{WallCrest, WallId, WallLook};
use crate::core::content::{RowCheck, SchemaMark, serial};
use crate::core::math::Pos;
use crate::core::units::Meters;
use crate::systems::area::automatic::LeftOut;
use crate::systems::area::prop::PropPlacement;

/// How many points a wall's line has at the most.
pub const MAX_RUN_POINTS: usize = 512;

/// A wall of a kind standing along the line through `points`.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallRun {
    /// What it is called in the scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Name.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("called by its kind"))]
    pub name: Option<String>,
    /// The kind of wall it is.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub wall: WallId,
    /// The points its line runs through.
    #[schemars(with = "Vec<serial::PosRow>")]
    #[serde(
        serialize_with = "serial::points",
        deserialize_with = "serial::points_from"
    )]
    pub points: Vec<Pos<Meters>>,
    /// The pieces it works out by itself that were deleted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub left_out: Vec<LeftOut>,
}

/// A stretch of a wall's line left open, from so far along it to so far.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WallGap {
    pub from: f64,
    pub to: f64,
}

impl WallRun {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.count(
            format!("{pointer}/points"),
            self.points.len(),
            2,
            MAX_RUN_POINTS,
            "points",
        );
    }

    /// The middle of its line.
    pub fn middle(&self) -> Pos<Meters> {
        let line = LaidLine::of(&self.points);
        line.at(line.length() / 2.0).0
    }

    /// Builds the wall on `on`, open along each of `gaps` with its kind's gate standing there.
    pub fn lay(&self, on: &LaidOn, gaps: &[WallGap], work: &mut LaidWork) {
        let content = on.content;
        let def = self.wall.get(content);
        let line = LaidLine::of(&self.points);
        if line.length() <= 0.0 {
            return;
        }
        let level = match def.top {
            WallCrest::FollowsGround => None,
            WallCrest::Level => Some(on.ground(line.at(0.0).0)),
        };
        let half = def.thick.0 / 2.0;
        for (from, to) in standing(line.length(), gaps) {
            let stretch = line.stretch(from, to);
            match def.look(content) {
                WallLook::Faced(faced) => {
                    let pieces = ((to - from) / LONGEST_PIECE).ceil().max(1.0) as usize;
                    for piece in 0..pieces {
                        let ends = |at: usize| from + (to - from) * at as f64 / pieces as f64;
                        let (start, end) = (ends(piece), ends(piece + 1));
                        let stations: Vec<WallStation> = line
                            .measured(start, end)
                            .into_iter()
                            .map(|along| {
                                let at = line.at(along).0;
                                let ground = on.ground(at);
                                WallStation {
                                    at,
                                    foot: ground - SUNK,
                                    top: level.unwrap_or(ground) + def.height.0,
                                }
                            })
                            .collect();
                        let middle = line.at((start + end) / 2.0).0;
                        let mut builder = LaidBuilder::at(middle, on.ground(middle));
                        builder.wall(&faced, (-half, half), &stations);
                        work.pieces.extend(builder.finish(content));
                    }
                }
                WallLook::Pieces(pieces) => {
                    let stood = work.props.len();
                    stand_pieces(on, work, &pieces, &stretch, &|_| level);
                    for piece in &mut work.props[stood..] {
                        piece.worked_out = true;
                    }
                }
            }
            if def.stops.stops_feet() {
                work.blocks.push(strip_outline(&stretch, (-half, half)));
            }
        }
        if let Some(gate) = def.gate {
            for gap in gaps {
                let (at, way) = line.at((gap.from + gap.to) / 2.0);
                work.props.push(LaidProp::worked_out(PropPlacement {
                    prop: gate,
                    at,
                    yaw: yaw_along(way),
                    scale: 1.0,
                    rise: level.map_or(Meters(0.0), |level| on.rise_to(at, level)),
                }));
            }
        }
    }
}

/// The longest stretch of a faced wall built as one piece, so a long wall is drawn and left out
/// a stretch at a time as a view comes and goes along it.
const LONGEST_PIECE: f64 = 48.0;

/// The stretches of a line `length` long left standing by `gaps`, each from so far along it to
/// so far.
fn standing(length: f64, gaps: &[WallGap]) -> Vec<(f64, f64)> {
    let mut gaps: Vec<WallGap> = gaps.to_vec();
    gaps.sort_by(|a, b| a.from.total_cmp(&b.from));
    let mut standing = Vec::new();
    let mut from = 0.0;
    for gap in gaps {
        if gap.from - from > SHORTEST_STRETCH {
            standing.push((from, gap.from.min(length)));
        }
        from = f64::max(from, gap.to);
    }
    if length - from > SHORTEST_STRETCH {
        standing.push((from, length));
    }
    standing
}

/// Less wall than is worth standing between two gaps.
const SHORTEST_STRETCH: f64 = 0.05;
