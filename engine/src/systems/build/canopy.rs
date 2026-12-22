//! A roof laid by itself over a box of ground: over a yard its walls close, or a market stall on
//! the posts of its kind.

use std::sync::Arc;

use bevy::math::{DVec2, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::building::{BuiltKey, BuiltOf, BuiltPiece, BuiltShape, Lattice};
use super::laid::{LaidBuilder, LaidFault, LaidLine, LaidOn, LaidWork, SUNK};
use super::roof::{self, Roofing};
use super::{RoofDef, RoofId, WallCrest, WallRun};
use crate::core::content::{Content, ContentScope, RowCheck, serial, with_content};
use crate::core::math::{Offset, Pos, Rect};
use crate::core::render::world::gpu::arena::Housed;
use crate::core::units::{Degrees, Meters};

/// A roof laid by itself over the box from `at` to the corner `across` of its own half-metre
/// lattice, turned `yaw`. Its eaves rest on the walls that run under its edges, and on its
/// kind's posts along the edges no wall runs under.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roof {
    pub roof: RoofId,
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub at: Pos<Meters>,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub yaw: Degrees,
    pub across: Lattice,
    /// How high its eaves rest over what lies under its middle: as high as the walls under its
    /// edges, or its kind's posts, without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<Meters>,
    /// How many quarter turns its ridge is turned from running along its long side.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub turns: u8,
}

impl Roof {
    /// How far it reaches east and south of where it stands, before it is turned.
    pub fn size(&self) -> DVec2 {
        self.across.meters().abs()
    }

    /// A point of its own, east and south of its corner before it is turned, where it lies in
    /// the area.
    pub fn place(&self, local: DVec2) -> Pos<Meters> {
        self.at + self.yaw.rotate(Offset::new(local.x, local.y))
    }

    /// Its corners in the area, going round from where it stands.
    pub fn corners(&self) -> Vec<Pos<Meters>> {
        let size = self.size();
        [
            DVec2::ZERO,
            DVec2::new(size.x, 0.0),
            size,
            DVec2::new(0.0, size.y),
        ]
        .into_iter()
        .map(|corner| self.place(corner))
        .collect()
    }

    pub fn middle(&self) -> Pos<Meters> {
        self.place(self.size() / 2.0)
    }

    pub fn bounds(&self) -> Rect<Meters> {
        Rect::from_points(self.corners())
    }

    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        let Lattice(east, south) = self.across;
        for (field, steps) in [("/across/0", east), ("/across/1", south)] {
            cx.range(
                format!("{pointer}{field}"),
                steps,
                SMALLEST,
                LARGEST,
                "half metres across",
            );
        }
        cx.range(
            format!("{pointer}/turns"),
            self.turns,
            0,
            3,
            "quarter turns",
        );
        if let Some(height) = self.height {
            cx.range(
                format!("{pointer}/height"),
                height.0,
                0.5,
                64.0,
                "m over the ground",
            );
        }
    }

    /// Builds the roof on `on`, resting on the walls of `walls` that run under its edges and on
    /// its kind's posts along the others, and covers the ground under it.
    pub fn lay(&self, on: &LaidOn, walls: &[&WallRun], work: &mut LaidWork) {
        let content = on.content;
        let def = self.roof.get(content);
        let corners = self.corners();
        let side = |index: usize| (corners[index], corners[(index + 1) % corners.len()]);
        let walled: Vec<Option<f64>> = (0..corners.len())
            .map(|index| wall_top_along(on, walls, side(index)))
            .collect();
        let foot = on.under(self.middle());
        let unwalled = walled.iter().any(Option::is_none);
        if unwalled && def.posts.is_none() {
            work.faults.push(LaidFault {
                field: "/across",
                rule: "a roof stands on walls or on posts",
                found: "an edge no wall runs under, of a kind with no posts".to_owned(),
                expected: "walls under every edge, or a roof kind with posts".to_owned(),
            });
            return;
        }
        let rests = match (
            self.height,
            walled.iter().flatten().copied().reduce(f64::max),
        ) {
            (Some(height), _) => foot + height.0,
            (None, Some(top)) => top,
            (None, None) => foot + def.posts.map_or(0.0, |posts| posts.height.0),
        };
        if let Some(posts) = def.posts.filter(|_| unwalled) {
            let mut builder = LaidBuilder::at(self.middle(), foot);
            let inset = posts.thick.0 / 2.0;
            let inward = |way: Offset<Meters>| Offset::new(-way.y, way.x);
            let count = corners.len();
            for index in (0..count).filter(|index| walled[*index].is_none()) {
                let (from, to) = side(index);
                let line = LaidLine::of(&[from, to]);
                let steps = (line.length() / posts.every.0).ceil().max(1.0) as usize;
                // A corner's post is the next side's first, and none stands where a wall
                // holds the side before.
                let first = usize::from(walled[(index + count - 1) % count].is_some());
                for step in first..steps {
                    let (at, way) = line.at(line.length() * step as f64 / steps as f64);
                    let at = at + inward(way) * inset;
                    builder.post(
                        posts.material,
                        (posts.tile, posts.thick),
                        at,
                        (on.ground(at) - SUNK, rests),
                    );
                    work.blocks.push(square(at, inset));
                }
            }
            work.pieces.extend(builder.finish(content));
        }
        work.pieces.extend(self.piece(content, def, Meters(rests)));
        work.covers.push((corners, Meters(rests)));
    }

    /// The roof itself as it is built, resting `rests` high.
    fn piece(&self, content: &Content, def: &RoofDef, rests: Meters) -> Option<BuiltPiece> {
        let roofing = self.roofing(content, def);
        let size = self.size();
        let (under, over, out) = roof::alone_reach(&roofing, size);
        let (written, _) = with_content(ContentScope::of(content), || {
            let gable = def.gable.map(|gable| gable.get(content));
            serde_json::to_string(&(self.across, self.turns, def, gable)).unwrap_or_default()
        });
        Some(BuiltPiece {
            shape: Arc::new(BuiltShape {
                key: BuiltKey(*blake3::hash(written.as_bytes()).as_bytes()),
                of: BuiltOf::Roof(Arc::new(self.clone())),
                low: Vec3::new(-out as f32, -under as f32, -out as f32),
                high: Vec3::new((size.x + out) as f32, over as f32, (size.y + out) as f32),
            }),
            at: self.at,
            yaw: self.yaw,
            foot: rests,
            housed: Housed::NOWHERE,
        })
    }

    pub(super) fn roofing<'a>(&self, content: &'a Content, def: &'a RoofDef) -> Roofing<'a> {
        Roofing::alone(def, def.gable.map(|gable| gable.get(content)), self.turns)
    }
}

/// The least and the most half metres a roof laid by itself reaches each way.
const SMALLEST: i32 = 2;
const LARGEST: i32 = 128;

/// How far from a wall's line, past half its thickness, an edge of a roof still rests on it.
const RESTS_WITHIN: f64 = 0.5;

/// How high the top of the highest of `walls` that runs under the whole of the edge from one
/// end to the other lies, none where no wall does.
fn wall_top_along(
    on: &LaidOn,
    walls: &[&WallRun],
    (from, to): (Pos<Meters>, Pos<Meters>),
) -> Option<f64> {
    let middle = from + (to - from) * 0.5;
    walls
        .iter()
        .filter_map(|run| {
            let def = run.wall.get(on.content);
            let reach = def.thick.0 / 2.0 + RESTS_WITHIN;
            let under = |at: Pos<Meters>| off_line(&run.points, at) <= reach;
            if !(under(from) && under(middle) && under(to)) {
                return None;
            }
            let level = match def.top {
                WallCrest::FollowsGround => on.ground(middle),
                WallCrest::Level => on.ground(*run.points.first()?),
            };
            Some(level + def.height.0)
        })
        .reduce(f64::max)
}

/// How far `at` lies from the nearest point of the line through `points`.
fn off_line(points: &[Pos<Meters>], at: Pos<Meters>) -> f64 {
    points
        .windows(2)
        .map(|ends| {
            let (from, to) = (ends[0], ends[1]);
            let along = to - from;
            let length = along.square_length();
            let share = if length > 0.0 {
                ((at - from).dot(along) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (at - (from + along * share)).length()
        })
        .fold(f64::INFINITY, f64::min)
}

/// The square `half` either way of `at`.
fn square(at: Pos<Meters>, half: f64) -> Vec<Pos<Meters>> {
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .into_iter()
        .map(|(east, south)| at + Offset::new(east * half, south * half))
        .collect()
}
