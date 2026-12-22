//! A climb standing in an area by itself: steps up to a balcony, a ladder up a wall, a vine up a
//! cliff. It leads from where one stands at its foot to where one stands at its top, on another
//! storey or on the same, and is what it is to go up as its kind says.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::laid::{LaidBuilder, LaidOn, LaidProp, LaidWork, yaw_along};
use super::{ClimbId, ClimbLook, HIGHEST_STOREY};
use crate::core::content::{Content, RowCheck, serial};
use crate::core::ground::{ClimbEnd, ClimbLine};
use crate::core::math::Pos;
use crate::core::units::{Meters, Storey};
use crate::systems::area::prop::PropPlacement;
use crate::systems::movement::Bodies;
use crate::systems::movement::field::CELL;

/// The shortest and the longest a climb runs over the ground.
pub const SHORTEST_CLIMB: Meters = Meters(0.1);
pub const LONGEST_CLIMB: Meters = Meters(256.0);

/// A climb of a kind standing in an area: up from its `foot` to its `top`, from the storey its
/// foot stands on to the storey its top comes up on.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Climb {
    pub climb: ClimbId,
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub foot: Pos<Meters>,
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub top: Pos<Meters>,
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "Storey::is_ground")]
    pub from: Storey,
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "Storey::is_ground")]
    pub to: Storey,
}

/// A climb as an area lays it, a flight of a building or one standing by itself: the line a
/// body goes up it by, from where one stands at its foot to where one stands at its top, and
/// its kind.
#[derive(Clone, Debug, PartialEq)]
pub struct LaidClimb {
    pub line: ClimbLine,
    pub climb: ClimbId,
}

/// How far from the end of a climb's rise a body stands to take it: clear of what the climb
/// takes up, with room to turn onto it.
pub fn lead(content: &Content) -> Meters {
    let radius = Bodies::of(content).map_or(0.0, |bodies| bodies.radius.0);
    Meters(radius + 2.0 * CELL.0)
}

/// How far inside a room's line a body keeps its middle from a building's wall `thick` thick,
/// which stands within that line: clear of the wall's inner face by its radius.
pub fn clear_of_wall(content: &Content, thick: Meters) -> Meters {
    let radius = Bodies::of(content).map_or(0.0, |bodies| bodies.radius.0);
    Meters(thick.0 + radius)
}

impl Climb {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/top"),
            self.foot.distance_to(self.top),
            SHORTEST_CLIMB.0,
            LONGEST_CLIMB.0,
            "m over the ground from its foot",
        );
        cx.range(
            format!("{pointer}/to"),
            self.to.0,
            self.from.0,
            HIGHEST_STOREY.0,
            "storeys over the ground, no lower than its foot",
        );
    }

    /// The middle of its line.
    pub fn middle(&self) -> Pos<Meters> {
        self.foot.lerp(self.top, 0.5)
    }

    /// The climb as bodies go up it, each of its ends as high as `stood` tells what is stood
    /// on lies there on its storey.
    pub fn laid(
        &self,
        content: &Content,
        stood: impl Fn(Pos<Meters>, Storey) -> Meters,
    ) -> LaidClimb {
        let lead = lead(content);
        let run = self.foot.distance_to(self.top);
        let way = (self.top - self.foot) / run.max(f64::EPSILON);
        let end = |at: Pos<Meters>, storey: Storey| ClimbEnd {
            at,
            storey,
            height: stood(at, storey),
        };
        let def = self.climb.get(content);
        LaidClimb {
            line: ClimbLine {
                foot: end(self.foot - way * lead.0, self.from),
                top: end(self.top + way * lead.0, self.to),
                lead,
                half_width: Meters(def.width().0 / 2.0),
            },
            climb: self.climb,
        }
    }

    /// Builds what the climb looks like on `on`, going up as `laid` tells: its steps, or its
    /// pieces stood one over the other.
    pub fn lay(&self, on: &LaidOn, laid: &LaidClimb, work: &mut LaidWork) {
        let content = on.content;
        let (low, high) = (laid.line.foot.height.0, laid.line.top.height.0);
        match self.climb.get(content).look {
            ClimbLook::Steps {
                material,
                tile,
                going,
                width,
                ..
            } => {
                let mut builder = LaidBuilder::at(self.middle(), low);
                let run = self.foot.distance_to(self.top);
                builder.flight(
                    material,
                    (tile, width),
                    (self.foot, low),
                    (self.top, high),
                    ((run / going.0).round() as u32).max(1),
                );
                work.pieces.extend(builder.finish(content));
            }
            ClimbLook::Pieces { piece, every, .. } => {
                let rise = (high - low).max(0.0);
                let count = (rise / every.0).ceil().max(1.0) as usize;
                let yaw = yaw_along(self.top - self.foot);
                for index in 0..count {
                    let up = every.0 * index as f64;
                    let at = self
                        .foot
                        .lerp(self.top, (up / rise.max(f64::EPSILON)).min(1.0));
                    work.props.push(LaidProp::standing(PropPlacement {
                        prop: piece,
                        at,
                        yaw,
                        scale: 1.0,
                        rise: on.rise_to(at, low + up),
                    }));
                }
            }
        }
    }
}
