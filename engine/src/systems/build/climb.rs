//! Steps standing in an area by themselves, a way with no ground of its own: a stair up to a
//! wall-walk, a ladder up a cliff, a rope to a tree house. They lead from where one stands at their
//! foot to where one stands at their top, on another storey or on the same.

use serde::Serialize;

use super::laid::{LaidBuilder, LaidOn, LaidProp, LaidWork, yaw_along};
use super::look::StepsLook;
use super::{Climbed, StepsOf};
use crate::core::content::{Content, serial};
use crate::core::ground::{ClimbEnd, ClimbLine};
use crate::core::math::{Offset, Pos};
use crate::core::units::{Degrees, Meters, Storey};
use crate::systems::area::prop::PropPlacement;
use crate::systems::movement::Bodies;
use crate::systems::movement::field::CELL;

/// The shortest and the longest steps run over the ground.
pub const SHORTEST_CLIMB: Meters = Meters(0.1);
pub const LONGEST_CLIMB: Meters = Meters(256.0);

/// Steps standing in an area: up from their `foot` to their `top`, from the storey the foot
/// stands on to the storey the top comes up on, `width` across.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Climb {
    pub steps: StepsOf,
    pub width: Meters,
    #[serde(serialize_with = "serial::pos")]
    pub foot: Pos<Meters>,
    #[serde(serialize_with = "serial::pos")]
    pub top: Pos<Meters>,
    pub from: Storey,
    pub to: Storey,
}

/// A climb as an area lays it, a flight of a building or one standing by itself: the line a
/// body goes up it by, from where one stands at its foot to where one stands at its top, how it is
/// climbed where it isn't walked, and how high a step of it is where it has steps.
#[derive(Clone, Debug, PartialEq)]
pub struct LaidClimb {
    pub line: ClimbLine,
    pub climbed: Option<Climbed>,
    pub rise: Option<Meters>,
}

/// How far from the end of a climb's rise a body stands to take it: clear of what the climb
/// takes up, with room to turn onto it.
pub fn lead(content: &Content) -> Meters {
    lead_of(radius_of(content))
}

/// [`lead`] for a body of `radius`.
pub(super) fn lead_of(radius: Meters) -> Meters {
    Meters(radius.0 + 2.0 * CELL.0)
}

/// How wide the bodies of `content`'s game are, nothing where it tells none.
pub(super) fn radius_of(content: &Content) -> Meters {
    Bodies::of(content).map_or(Meters(0.0), |bodies| bodies.radius)
}

/// How far inside a room's line a body keeps its middle from a building's wall `thick` thick,
/// which stands within that line: clear of the wall's inner face by its radius.
pub fn clear_of_wall(content: &Content, thick: Meters) -> Meters {
    Meters(thick.0 + radius_of(content).0)
}

/// Each length of a prop stood one over the other every `every` up a rise of `rise`: how far up
/// it starts, and the share of the way from the climb's foot to its top it stands at.
pub(super) fn lengths(rise: f64, every: Meters) -> impl Iterator<Item = (f64, f64)> {
    let count = (rise.max(0.0) / every.0).ceil().max(1.0) as usize;
    (0..count).map(move |index| {
        let up = every.0 * index as f64;
        (up, (up / rise.max(f64::EPSILON)).min(1.0))
    })
}

/// Which way a length of a ladder that leads up along `way` is turned: across the way, its
/// front to whoever comes up it.
pub(super) fn yaw_up(way: Offset<Meters>) -> Degrees {
    yaw_along(Offset::new(-way.y, way.x))
}

impl Climb {
    /// The middle of its line.
    pub fn middle(&self) -> Pos<Meters> {
        self.foot.lerp(self.top, 0.5)
    }

    /// The climb going up, its foot the end that `stood` tells lies lower of two on one storey.
    pub fn rising(self, stood: impl Fn(Pos<Meters>, Storey) -> Meters) -> Climb {
        if self.from != self.to || stood(self.foot, self.from).0 <= stood(self.top, self.to).0 {
            return self;
        }
        Climb {
            foot: self.top,
            top: self.foot,
            ..self
        }
    }

    /// The climb as `bodies` go up it, each of its ends as high as `stood` tells what is stood
    /// on lies there on its storey.
    pub fn laid(
        &self,
        content: &Content,
        bodies: Bodies,
        stood: impl Fn(Pos<Meters>, Storey) -> Meters,
    ) -> LaidClimb {
        let lead = lead_of(bodies.radius);
        let run = self.foot.distance_to(self.top);
        let way = (self.top - self.foot) / run.max(f64::EPSILON);
        let end = |at: Pos<Meters>, storey: Storey| ClimbEnd {
            at,
            storey,
            height: stood(at, storey),
        };
        LaidClimb {
            line: ClimbLine {
                foot: end(self.foot - way * lead.0, self.from),
                top: end(self.top + way * lead.0, self.to),
                lead,
                half_width: Meters(self.width.0 / 2.0),
            },
            climbed: self.steps.climbed.clone(),
            rise: self.steps.look(content).and_then(StepsLook::rise),
        }
    }

    /// Builds what the climb looks like on `on`, going up as `laid` tells: its steps, or its
    /// lengths stood one over the other.
    pub fn lay(&self, on: &LaidOn, laid: &LaidClimb, work: &mut LaidWork) {
        let content = on.content;
        let (low, high) = (laid.line.foot.height.0, laid.line.top.height.0);
        match self.steps.look(content) {
            Some(StepsLook::Built {
                material,
                tile,
                going,
                ..
            }) => {
                let mut builder = LaidBuilder::at(self.middle(), low);
                let run = self.foot.distance_to(self.top);
                builder.flight(
                    material,
                    (tile, self.width),
                    (self.foot, low),
                    (self.top, high),
                    ((run / going.0).round() as u32).max(1),
                );
                work.pieces.extend(builder.finish(content));
            }
            Some(StepsLook::Lengths { piece, every }) => {
                let yaw = yaw_up(self.top - self.foot);
                for (up, share) in lengths(high - low, every) {
                    let at = self.foot.lerp(self.top, share);
                    work.props.push(LaidProp::standing(PropPlacement {
                        prop: piece,
                        at,
                        yaw,
                        scale: 1.0,
                        rise: on.rise_to(at, low + up),
                    }));
                }
            }
            None => {}
        }
    }
}
