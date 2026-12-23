//! Ways over a ground: a network of paths that follows from a seed and the place alone, so the
//! made ground lays the same path on every machine and at any size of ground, and a stretch of
//! ground is asked about the few links near it alone.

use noise::{NoiseFn, Perlin};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::serial;
use crate::core::math::{Pos, Rect};
use crate::core::units::Meters;

/// A network of ways over a ground: junctions about `across` apart, each strayed from a lattice
/// of that spacing, joined to their neighbours by a `share` of the links there could be, each
/// way `width` wide and wandering up to `wander` from the straight line between its junctions,
/// all of it laid out from `seed`.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Ways {
    /// How far apart the paths' junctions lie.
    pub across: Meters,
    /// How wide each path is.
    pub width: Meters,
    /// How far a path may stray from a straight line between junctions.
    pub wander: Meters,
    /// How many of the possible links between junctions are walked, from 0 to 1.
    pub share: f32,
    /// Changes where the paths run.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_u64")]
    pub seed: u64,
}

/// The links of a network that may cross a stretch of ground, to ask place by place whether a
/// way lies there.
pub struct WaysNear {
    links: Vec<(Point, Point)>,
    drift: (Perlin, Perlin),
    half_width: f64,
    wander: f64,
}

type Point = (f64, f64);

/// How far from its lattice place a junction strays, as a share of the lattice's spacing.
const STRAY: f64 = 0.3;
/// How many times its reach a way's wandering takes to turn.
const TURN: f64 = 5.0;
/// The bends a way takes within its wandering: how many to a turn of it, and how far they
/// carry it as a share of its reach, so a way winds at a walker's scale and at a rider's.
const BEND_TURNS: f64 = 6.0;
const BENDS: f64 = 0.18;
const JUNCTION: u64 = 1;
const EAST: u64 = 2;
const SOUTH: u64 = 3;

impl Ways {
    /// The network's links that may lay a way within `ground`, or none where no way can: no
    /// link passes near, or its samples lie more than a way's width apart, `spacing`, and
    /// would show a way as scattered dots.
    pub fn near(&self, ground: Rect<Meters>, spacing: f64) -> Option<WaysNear> {
        if spacing > self.width.0 {
            return None;
        }
        let across = self.across.0;
        let reach = self.width.0 / 2.0 + self.wander.0;
        let (low_x, low_y) = (ground.min_x() - reach, ground.min_y() - reach);
        let (high_x, high_y) = (ground.max_x() + reach, ground.max_y() + reach);
        let cell = |at: f64| (at / across).floor() as i64;
        let mut links = Vec::new();
        for row in cell(low_y) - 1..=cell(high_y) {
            for column in cell(low_x) - 1..=cell(high_x) {
                let from = self.junction(column, row);
                for (salt, to) in [(EAST, (column + 1, row)), (SOUTH, (column, row + 1))] {
                    if self.drawn(salt, column, row) >= f64::from(self.share) {
                        continue;
                    }
                    let to = self.junction(to.0, to.1);
                    let outside = from.0.max(to.0) < low_x
                        || from.0.min(to.0) > high_x
                        || from.1.max(to.1) < low_y
                        || from.1.min(to.1) > high_y;
                    if !outside {
                        links.push((from, to));
                    }
                }
            }
        }
        if links.is_empty() {
            return None;
        }
        let seed = (self.seed ^ (self.seed >> 32)) as u32;
        Some(WaysNear {
            links,
            drift: (Perlin::new(seed), Perlin::new(seed.wrapping_add(1))),
            half_width: self.width.0 / 2.0,
            wander: self.wander.0,
        })
    }

    /// Where the junction of the lattice cell at `column` and `row` lies.
    fn junction(&self, column: i64, row: i64) -> Point {
        let stray = |salt: u64| 0.5 + (self.drawn(salt, column, row) * 2.0 - 1.0) * STRAY;
        (
            (column as f64 + stray(JUNCTION)) * self.across.0,
            (row as f64 + stray(JUNCTION + 16)) * self.across.0,
        )
    }

    /// A number from 0 to 1 that follows from the network's seed, `salt` and a lattice cell.
    fn drawn(&self, salt: u64, column: i64, row: i64) -> f64 {
        let mut mixed = self.seed ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        for part in [column as u64, row as u64] {
            mixed = (mixed ^ part).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            mixed ^= mixed >> 31;
            mixed = mixed.wrapping_mul(0x94D0_49BB_1331_11EB);
            mixed ^= mixed >> 29;
        }
        (mixed >> 11) as f64 / (1u64 << 53) as f64
    }
}

impl WaysNear {
    /// Whether a way lies at `at`: the place is carried off by a drift that turns slowly over
    /// the ground, and lies on a way where that lands within half a way's width of a link, so
    /// the straight links show as paths that wander.
    pub fn holds(&self, at: Pos<Meters>) -> bool {
        let reach = self.half_width + self.wander * (1.0 + BENDS);
        if !self.within((at.x, at.y), reach) {
            return false;
        }
        let turn = TURN * self.wander.max(1.0);
        let drift = |by: &Perlin| {
            by.get([at.x / turn, at.y / turn])
                + by.get([at.x / turn * BEND_TURNS, at.y / turn * BEND_TURNS]) * BENDS
        };
        let drifted = (
            at.x + drift(&self.drift.0) * self.wander,
            at.y + drift(&self.drift.1) * self.wander,
        );
        self.within(drifted, self.half_width)
    }

    fn within(&self, at: Point, reach: f64) -> bool {
        self.links.iter().any(|&(from, to)| {
            let along = (to.0 - from.0, to.1 - from.1);
            let off = (at.0 - from.0, at.1 - from.1);
            let length = along.0 * along.0 + along.1 * along.1;
            let share = if length > 0.0 {
                ((off.0 * along.0 + off.1 * along.1) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (x, y) = (off.0 - along.0 * share, off.1 - along.1 * share);
            x * x + y * y <= reach * reach
        })
    }
}
