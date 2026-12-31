//! What the scenery stands for a sight, planned off the frame: the lights and the props acting
//! of their own accord a view could take in from anywhere its eye may stand,
//! so a view turning, tilting or zooming within its sight plans nothing anew, and one moving
//! across the ground plans anew only as it crosses into another cell of it. An eye that may stand any
//! way round the ground stands near everything at its distance from it, so a view whose eye keeps
//! its bearing says so, and is planned for that side alone.

use std::f64::consts::{PI, TAU};

use bevy::math::DVec3;
use bevy::platform::collections::HashSet;

use super::tree::SceneryNode;
use super::{AreaPart, distance_to};
use crate::core::ground::HeightReads;
use crate::core::math::{Pos, Rect, Size};
use crate::core::render::camera::{CameraFraming, Lens};
use crate::core::units::{Meters, Radians};
use crate::systems::area::{ActingProp, Area, StoodLight};

/// Where a view may look from, as the scenery stands for it: the ground it looks at, how far
/// around that ground the covers, props and lights stand, how far off its eye the covers have
/// thinned out to nothing, how far off the ground the far field's props still stand (or as far as
/// the ground goes), its lens, and everywhere around that ground its eye may stand. The scenery
/// stands for every view the sight allows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sight {
    pub at: Pos<Meters>,
    pub reach: Meters,
    pub covered: Meters,
    pub horizon: Option<Meters>,
    pub lens: Lens,
    pub eyes: Eyes,
}

/// Everywhere a view's eye may stand around the ground it looks at: from `nearest` to `farthest`
/// along the ground off it, at `bearings` round it, and from `lowest` to `highest` over it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eyes {
    pub nearest: Meters,
    pub farthest: Meters,
    pub lowest: Meters,
    pub highest: Meters,
    pub bearings: Bearings,
}

/// Which way round the ground it looks at an eye may stand, by the bearing from that ground to it
/// (from the x axis toward the y axis of the ground).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bearings {
    /// Any way round, as an orbiting camera may turn.
    Any,
    /// Along the arc turning from `from` to `to`.
    Within { from: Radians, to: Radians },
}

impl Eyes {
    /// Everywhere a camera framed by `framing` may stand orbiting a point `lift` over the ground it
    /// looks at: at any of its zooms and pitches, any way round.
    pub fn orbiting(framing: &CameraFraming, lift: Meters) -> Eyes {
        let (lowest, highest) = (
            f64::from(framing.lowest_pitch.radians().0),
            f64::from(framing.highest_pitch.radians().0),
        );
        let (close, wide) = (framing.zooms.close.0, framing.zooms.wide.0);
        Eyes {
            nearest: Meters(close * highest.cos()),
            farthest: Meters(wide * lowest.cos()),
            lowest: Meters(lift.0 + close * lowest.sin()),
            highest: Meters(lift.0 + wide * highest.sin()),
            bearings: Bearings::Any,
        }
    }

    /// The nearest any of them stands to the ground looked at.
    fn off(&self) -> Meters {
        Meters(self.nearest.0.hypot(self.lowest.0.max(0.0)))
    }

    /// An eye standing at `eye`, in the world's own metres, over the ground at `at`, `ground`
    /// metres high.
    pub fn standing(eye: DVec3, at: Pos<Meters>, ground: Meters) -> Eyes {
        let on_ground = Pos::new(eye.x, eye.z);
        let across = Meters(on_ground.distance_to(at));
        let over = Meters(eye.y - ground.0);
        let bearing = Radians((on_ground.y - at.y).atan2(on_ground.x - at.x) as f32);
        Eyes {
            nearest: across,
            farthest: across,
            lowest: over,
            highest: over,
            bearings: Bearings::Within {
                from: bearing,
                to: bearing,
            },
        }
    }
}

impl Bearings {
    /// The bearings taken out to whole steps of a turn, each step's arc no longer than a cell
    /// at `nearest` off the ground looked at, so every bearing within the same steps plans alike.
    fn widened(self, nearest: Meters) -> Bearings {
        let Bearings::Within { from, to } = self else {
            return Bearings::Any;
        };
        let steps = (TAU * nearest.0 / PLAN_CELL.0)
            .ceil()
            .max(LEAST_BEARING_STEPS) as u32;
        let step = TAU / steps.next_power_of_two() as f64;
        let from = (f64::from(from.0) / step).floor() * step;
        let to = ((f64::from(to.0) / step).floor() + 1.0) * step;
        if to - from >= TAU {
            return Bearings::Any;
        }
        Bearings::Within {
            from: Radians(from as f32),
            to: Radians(to as f32),
        }
    }

    /// The arc as its start and how far it turns, none when it goes all the way round.
    fn arc(self) -> Option<(f64, f64)> {
        match self {
            Bearings::Any => None,
            Bearings::Within { from, to } => Some((f64::from(from.0), f64::from(to.0 - from.0))),
        }
    }
}

/// The fewest steps of a turn an eye's bearing is planned for.
const LEAST_BEARING_STEPS: f64 = 16.0;

impl Sight {
    /// The sight the scenery plans for in place of this one: its ground taken to the middle of
    /// the cell it lies in, its reach and its eyes' distances along the ground to whole cells,
    /// their bearings to steps of a turn about a cell long, and their heights to half octaves, so
    /// that every view within the same steps plans alike. An eye no farther off its ground than
    /// that ground may lie off the cell's middle may stand any way round it.
    ///
    /// The plan stands everything as near as the nearest place an eye may stand, so where the
    /// ground could lie within those places they stay about a cell wide however far off the eye
    /// is: half an octave of a far eye's distance would stand the finest scenery over a band of
    /// ground hundreds of metres wide. What lies under the eye never lies within its heights,
    /// so those may widen with its height.
    pub(super) fn widened(self) -> Sight {
        let cell = PLAN_CELL.0;
        let middle = |at: f64| ((at / cell).floor() + 0.5) * cell;
        let nearest = Meters((self.eyes.nearest.0 / cell).floor() * cell);
        Sight {
            at: Pos::new(middle(self.at.x), middle(self.at.y)),
            reach: Meters((self.reach.0 / cell).ceil() * cell),
            covered: self.covered,
            horizon: self.horizon,
            lens: self.lens,
            eyes: Eyes {
                nearest,
                farthest: Meters((self.eyes.farthest.0 / cell).ceil() * cell),
                lowest: octaves_down(self.eyes.lowest),
                highest: octaves_up(self.eyes.highest),
                bearings: if self.eyes.nearest.0 <= OFF_MIDDLE {
                    Bearings::Any
                } else {
                    self.eyes.bearings.widened(nearest)
                },
            },
        }
    }

    /// The ground all that stands by itself for this sight lies on.
    pub(super) fn kept(&self) -> Rect<Meters> {
        let reach = self.reach.0 * KEEP_SHARE;
        Rect::new(self.at, Size::zero()).inflate(reach, reach)
    }

    /// Whether what stands by itself at `at` for this sight stands on.
    pub(super) fn keeps(&self, at: Pos<Meters>) -> bool {
        at.distance_to(self.at) < self.reach.0 * KEEP_SHARE
    }
}

/// How much of a view's ground a plan holds for: views looking at ground within the same cell of
/// this side plan alike.
const PLAN_CELL: Meters = Meters(16.0);

/// The farthest ground within a cell lies from its middle.
pub(super) const OFF_MIDDLE: f64 = PLAN_CELL.0 / std::f64::consts::SQRT_2;

/// How far past where its eyes may stand a plan stands things: a cell, so that what a view moves
/// onto stands before it reaches it, through the plan made for the next cell and the loads and
/// expansions it asks for.
pub(super) const AHEAD: f64 = PLAN_CELL.0;

/// A widened sight as the plan measures from it: where off the cell's middle any of its eyes may
/// stand along the ground and how high, with the ground looked at lying anywhere in the cell, as
/// high as the ground there may lie off the middle's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Seen {
    pub sight: Sight,
    /// How far around the cell's middle everything stands, whatever the eye's distance: out to
    /// the far side of the cell and a cell ahead, none for a sight that stands nothing whole.
    pub reach: Meters,
    /// How far off the sight the far field stands, where the sight has a horizon.
    pub horizon: Option<Meters>,
    /// How far an eye may stand along the ground off the ground looked at.
    across: (f64, f64),
    /// The arc of bearings it may stand at, none for any.
    arc: Option<(f64, f64)>,
    /// How high any eye may stand.
    heights: (f64, f64),
}

impl Seen {
    pub(super) fn of(sight: Sight, heights: HeightReads<'_>) -> Seen {
        let at = sight.at;
        let eyes = sight.eyes;
        let spacing = SceneryNode::spacing_seen(eyes.off());
        let height_at = |at: Pos<Meters>| heights.height_at_spacing(at, spacing);
        let middle = height_at(at).0;
        let half = PLAN_CELL.0 / 2.0;
        let steps = 4;
        let rise = (0..=steps)
            .flat_map(|row| (0..=steps).map(move |column| (column, row)))
            .map(|(column, row)| {
                let off = |step: i32| -half + PLAN_CELL.0 * step as f64 / steps as f64;
                let ground = height_at(Pos::new(at.x + off(column), at.y + off(row)));
                (ground.0 - middle).abs()
            })
            .fold(0.0, f64::max);
        Seen {
            sight,
            reach: if sight.reach.0 > 0.0 {
                Meters(sight.reach.0 + OFF_MIDDLE + AHEAD)
            } else {
                Meters(0.0)
            },
            horizon: sight.horizon,
            across: (eyes.nearest.0, eyes.farthest.0),
            arc: eyes.bearings.arc(),
            heights: (
                middle + eyes.lowest.0 - rise,
                middle + eyes.highest.0 + rise,
            ),
        }
    }

    pub(super) fn at(&self) -> Pos<Meters> {
        self.sight.at
    }

    /// How far around the cell's middle what stands by itself stays standing.
    fn kept(&self) -> Meters {
        Meters(self.reach.0 * KEEP_SHARE)
    }

    /// How much nearer than its eyes may come the plan takes them to come to the nodes it
    /// splits: [`LEAD`](super::tree::LEAD), or a share of how far off the ground the eyes stand
    /// where that is more, since a view moves across the ground the faster the farther off it is.
    pub(super) fn lead(&self) -> Meters {
        let off = self.sight.eyes.off();
        Meters(super::tree::LEAD.0.max(off.0 * super::tree::LEAD_SHARE))
    }

    /// How far the ground looked at may move with this plan still standing all a view there
    /// asks for: within what it stands whole, or within its lead where it stands nothing whole.
    pub(super) fn holds_within(&self) -> Meters {
        if self.reach.0 > 0.0 {
            self.reach
        } else {
            self.lead()
        }
    }

    /// How far around the cell's middle a plan stands what the sight takes in within
    /// `distance`: out to the far side of the cell, and a cell ahead.
    pub(super) fn ahead_of(&self, distance: Meters) -> Meters {
        Meters(distance.0 + OFF_MIDDLE + AHEAD)
    }

    pub(super) fn lens(&self) -> Lens {
        self.sight.lens
    }

    /// The order what lies at `point` stands in: what lies ahead of the eyes, as they look at the
    /// ground, before what lies behind them, the nearer the eyes the sooner. Eyes any way round
    /// have nothing behind them.
    pub(super) fn order(&self, point: Pos<Meters>) -> (bool, f64) {
        let at = self.at();
        let Some((start, turn)) = self.arc else {
            return (false, point.distance_to(at));
        };
        let (sin, cos) = (start + turn / 2.0).sin_cos();
        let eye = Pos::new(at.x + cos * self.across.0, at.y + sin * self.across.0);
        let ahead = (eye.x - point.x) * cos + (eye.y - point.y) * sin;
        (ahead < 0.0, point.distance_to(eye))
    }

    /// The nearest any eye may come to ground over `bounds` lying from `lowest` to `highest`.
    pub(super) fn over(&self, bounds: Rect<Meters>, lowest: Meters, highest: Meters) -> f64 {
        let at = self.at();
        let farthest = (at.x - bounds.min().x)
            .abs()
            .max((bounds.max().x - at.x).abs())
            .hypot(
                (at.y - bounds.min().y)
                    .abs()
                    .max((bounds.max().y - at.y).abs()),
            );
        self.nearest(
            (distance_to(bounds, at), farthest),
            arc_of(bounds, at),
            (lowest.0, highest.0),
        )
    }

    /// How finely the view shows what lies `from_eye` off it.
    pub(super) fn detail(&self, from_eye: f64) -> Detail {
        Detail((2.0 * from_eye.max(NEAREST_GROUND.0).log2()).floor() as i32)
    }

    /// The nearest any eye may come to what lies from `across.0` to `across.1` along the ground
    /// off the cell's middle, at the bearings of `arc` (none for any) and from `heights.0` to
    /// `heights.1` high: along the ground, less as far as the ground looked at may lie off the
    /// middle.
    fn nearest(&self, across: (f64, f64), arc: Option<(f64, f64)>, heights: (f64, f64)) -> f64 {
        let (low, high) = heights;
        let over = (low - self.heights.1).max(self.heights.0 - high).max(0.0);
        let turned = match (arc, self.arc) {
            (Some(arc), Some(eyes)) => apart(arc, eyes),
            _ => 0.0,
        };
        let along = (nearest_turned(across, self.across, turned) - OFF_MIDDLE).max(0.0);
        along.hypot(over).max(NEAREST_GROUND.0)
    }
}

/// The nearest a point from `a.0` to `a.1` off a middle comes to one from `b.0` to `b.1` off it, as
/// seen from there `turned` round from the first.
fn nearest_turned(a: (f64, f64), b: (f64, f64), turned: f64) -> f64 {
    let (sin, cos) = turned.sin_cos();
    // Both nearer the middle by the same share are nearer each other, so one of them is as near it
    // as it may come.
    let from = |(near, _): (f64, f64), other: (f64, f64)| {
        let ahead = (near * cos).clamp(other.0, other.1);
        (near * sin).hypot(near * cos - ahead)
    };
    from(a, b).min(from(b, a))
}

/// The arc of bearings from `at` to the points of `bounds`, as its start and how far it turns:
/// none when `at` lies within them.
fn arc_of(bounds: Rect<Meters>, at: Pos<Meters>) -> Option<(f64, f64)> {
    if bounds.contains(at) {
        return None;
    }
    let middle = bounds.center();
    let toward = (middle.y - at.y).atan2(middle.x - at.x);
    let (least, most) = crate::core::geometry::corners(bounds)
        .into_iter()
        .map(|corner| wrapped((corner.y - at.y).atan2(corner.x - at.x) - toward + PI) - PI)
        .fold((0.0f64, 0.0f64), |(least, most), turn| {
            (least.min(turn), most.max(turn))
        });
    Some((toward + least, most - least))
}

/// The least angle between a bearing of the arc `a` and one of the arc `b`, each its start and
/// how far it turns.
fn apart(a: (f64, f64), b: (f64, f64)) -> f64 {
    if wrapped(b.0 - a.0) <= a.1 || wrapped(a.0 - b.0) <= b.1 {
        return 0.0;
    }
    wrapped(b.0 - (a.0 + a.1)).min(wrapped(a.0 - (b.0 + b.1)))
}

/// `angle` taken round into a single turn from nothing.
fn wrapped(angle: f64) -> f64 {
    angle.rem_euclid(TAU)
}

/// How finely the scenery shows what lies somewhere off the eye: as finely as what lies 2^(n/2)
/// metres off it, taken to the half octave nearer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Detail(i32);

impl Detail {
    /// How far off the eye what shows at this detail is taken to be.
    pub(super) fn distance(self) -> Meters {
        Meters((self.0 as f64 / 2.0).exp2())
    }
}

/// The nearest the ground is taken to come to the eye, so an eye on or below it still shows a
/// detail.
const NEAREST_GROUND: Meters = Meters(0.5);

/// What the scenery stands for a sight: where it is seen from, and the lights.
pub(super) struct Plan {
    pub seen: Seen,
    pub lights: NearPlan,
    /// Of the area's props that act of their own accord.
    pub acting: NearPlan,
}

/// The things of a kind the plan stands, nearest the view first, and those it keeps that stand
/// already.
pub(super) struct NearPlan {
    pub near: Vec<AreaPart>,
    pub kept: HashSet<AreaPart>,
}

/// How far past its reach the view keeps what stands, so pacing back and forth over the edge
/// stands nothing twice.
pub(super) const KEEP_SHARE: f64 = 1.25;

impl Plan {
    pub(super) fn of(area: &Area, sight: Sight, heights: HeightReads<'_>) -> Plan {
        let seen = Seen::of(sight, heights);
        let kept = seen.kept();
        let kept = Rect::new(seen.at(), Size::zero()).inflate(kept.0, kept.0);
        let lights = area.parts.near::<StoodLight>(kept).into_iter();
        let acting = area.parts.near::<ActingProp>(kept).into_iter();
        Plan {
            lights: NearPlan::of(&seen, lights.map(|(part, lit)| (part, lit.light.at))),
            acting: NearPlan::of(&seen, acting.map(|(part, acting)| (part, acting.0.at))),
            seen,
        }
    }
}

impl NearPlan {
    /// Those of `things`, each standing where it says, that `seen` stands and keeps.
    fn of(seen: &Seen, things: impl Iterator<Item = (AreaPart, Pos<Meters>)>) -> NearPlan {
        let mut kept: Vec<(AreaPart, f64)> = things
            .map(|(part, at)| (part, at.distance_to(seen.at())))
            .filter(|(_, apart)| *apart < seen.kept().0)
            .collect();
        kept.sort_by(|(_, a), (_, b)| a.total_cmp(b));
        let near = kept.iter().filter(|(_, apart)| *apart < seen.reach.0);
        NearPlan {
            near: near.map(|(part, _)| *part).collect(),
            kept: kept.iter().map(|(part, _)| *part).collect(),
        }
    }
}

/// `distance` taken down to the half octave below it, and to nothing from under the nearest
/// ground above nothing.
fn octaves_down(distance: Meters) -> Meters {
    if distance.0 < 0.0 {
        return Meters(-octaves_up(Meters(-distance.0)).0);
    }
    if distance.0 < NEAREST_GROUND.0 {
        return Meters(0.0);
    }
    Meters(((2.0 * distance.0.log2()).floor() / 2.0).exp2())
}

/// `distance` taken up to the half octave above it, and to the nearest ground from under it.
fn octaves_up(distance: Meters) -> Meters {
    if distance.0 < 0.0 {
        return Meters(-octaves_down(Meters(-distance.0)).0);
    }
    Meters(((2.0 * distance.0.max(NEAREST_GROUND.0).log2()).ceil() / 2.0).exp2())
}
