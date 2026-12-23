use std::f64::consts::PI;

use bevy::math::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::SchemaMark;
use crate::core::math::{Offset, Pos, Rect};
use crate::core::units::{Degrees, MeterPos, Meters, Radians};

const OUTLINE_STEPS: usize = 40;

/// A box on the ground turned about where it stands: from `low` to `high` in its own metres
/// east and south of `at`, turned by `yaw`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TurnedBox {
    pub at: Pos<Meters>,
    pub yaw: Radians,
    pub low: DVec2,
    pub high: DVec2,
}

impl TurnedBox {
    /// Whether `at` lies in the box.
    pub fn holds(&self, at: Pos<Meters>) -> bool {
        let (sin, cos) = f64::from(self.yaw.0).sin_cos();
        let off = at - self.at;
        let local = DVec2::new(off.x * cos + off.y * sin, off.y * cos - off.x * sin);
        local.cmpge(self.low).all() && local.cmple(self.high).all()
    }

    /// Whether all of `rect` lies in the box.
    pub fn holds_all(&self, rect: Rect<Meters>) -> bool {
        let (low, high) = (rect.min(), rect.max());
        [low, Pos::new(high.x, low.y), high, Pos::new(low.x, high.y)]
            .into_iter()
            .all(|corner| self.holds(corner))
    }
}

/// Whether `point` lies inside the closed `outline`: whether an odd number of its sides cross
/// the line across through it east of it.
pub fn inside_outline(outline: &[Pos<Meters>], point: Pos<Meters>) -> bool {
    sides_crossing(outline, point.y)
        .filter(|&cross| point.x < cross)
        .count()
        % 2
        == 1
}

/// Where the sides of the closed `outline` cross the line across at `y`.
pub fn sides_crossing(outline: &[Pos<Meters>], y: f64) -> impl Iterator<Item = f64> + '_ {
    let last = outline.last().copied();
    last.into_iter()
        .chain(outline.iter().copied())
        .zip(outline.iter().copied())
        .filter(move |(previous, current)| (current.y > y) != (previous.y > y))
        .map(move |(previous, current)| {
            (previous.x - current.x) * (y - current.y) / (previous.y - current.y) + current.x
        })
}

/// The corners of a rectangle, going round it.
pub fn corners(rect: Rect<Meters>) -> [Pos<Meters>; 4] {
    let (min, max) = (rect.min(), rect.max());
    [
        Pos::new(min.x, min.y),
        Pos::new(max.x, min.y),
        Pos::new(max.x, max.y),
        Pos::new(min.x, max.y),
    ]
}

/// The rectangle the closed `outline` goes round, where it is one that lies along the axes: four
/// corners, from any of them and either way round.
pub fn boxed(outline: &[Pos<Meters>]) -> Option<Rect<Meters>> {
    let [a, b, c, d] = outline else {
        return None;
    };
    let level = |a: &Pos<Meters>, b: &Pos<Meters>| a.y == b.y && a.x != b.x;
    let upright = |a: &Pos<Meters>, b: &Pos<Meters>| a.x == b.x && a.y != b.y;
    let across_first = level(a, b) && upright(b, c) && level(c, d) && upright(d, a);
    let down_first = upright(a, b) && level(b, c) && upright(c, d) && level(d, a);
    (across_first || down_first).then(|| Rect::from_points([*a, *c]))
}

/// An actor's body for hit tests: a capsule standing on its feet, `radius` wide around its
/// position and `height` tall.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Capsule {
    /// How wide the body is from its middle to its side.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub radius: Meters,
    /// How tall the body is.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub height: Meters,
}

/// A region in metres, laid down at a point and turned toward a heading: the circle and the
/// rectangle sit centred on the point, the cone's apex and the line's start are the point.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Shape {
    /// A circle.
    Circle {
        /// How far it reaches from its centre.
        #[schemars(extend("default" = 2.0))]
        radius: Meters,
    },
    /// A rectangle.
    Rect {
        /// How wide it is.
        #[schemars(extend("default" = 3.0))]
        width: Meters,
        /// How deep it is.
        #[schemars(extend("default" = 3.0))]
        height: Meters,
    },
    /// A cone opening away from its starting point.
    Cone {
        /// How wide the cone opens.
        #[schemars(extend("default" = 60.0))]
        angle: Degrees,
        /// How far it reaches.
        #[schemars(extend("default" = 3.0))]
        length: Meters,
    },
    /// A straight strip leading away from its starting point.
    Line {
        /// How far it reaches.
        #[schemars(extend("default" = 4.0))]
        length: Meters,
        /// How wide the strip is.
        #[schemars(extend("default" = 1.0))]
        width: Meters,
    },
}

impl Shape {
    pub fn grown(self, by: Meters) -> Shape {
        let grow = |metres: Meters| Meters((metres.0 + by.0).max(0.0));
        match self {
            Shape::Circle { radius } => Shape::Circle {
                radius: grow(radius),
            },
            Shape::Rect { width, height } => Shape::Rect {
                width: grow(width),
                height: grow(height),
            },
            Shape::Cone { angle, length } => Shape::Cone {
                angle,
                length: grow(length),
            },
            Shape::Line { length, width } => Shape::Line {
                length: grow(length),
                width,
            },
        }
    }

    /// The farthest a point of the shape lies from its anchor.
    /// How far ahead of where it is laid down its middle lies, in metres.
    fn to_middle(self) -> f64 {
        match self {
            Shape::Circle { .. } | Shape::Rect { .. } => 0.0,
            Shape::Cone { length, .. } | Shape::Line { length, .. } => length.0 / 2.0,
        }
    }

    pub fn reach(self) -> Meters {
        match self {
            Shape::Circle { radius } => radius,
            Shape::Rect { width, height } => {
                Meters((width.0 * width.0 + height.0 * height.0).sqrt() / 2.0)
            }
            Shape::Cone { length, .. } => length,
            Shape::Line { length, width } => {
                Meters((length.0 * length.0 + width.0 * width.0 / 4.0).sqrt())
            }
        }
    }

    pub fn describe(self) -> String {
        match self {
            Shape::Circle { radius } => format!("{} m around", radius.0),
            Shape::Rect { width, height } => format!("{} by {} m", width.0, height.0),
            Shape::Cone { angle, length } => {
                format!("a {}° cone, {} m long", angle.0, length.0)
            }
            Shape::Line { length, width } => {
                format!("a line {} m long, {} wide", length.0, width.0)
            }
        }
    }
}

/// A shape placed in the world. It travels the wire inside replicated components, and postcard
/// cannot read the internally tagged `Shape`, so it serializes through an externally tagged twin.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(from = "WirePlacedShape", into = "WirePlacedShape")]
pub struct PlacedShape {
    pub at: Pos<Meters>,
    pub facing: Radians,
    pub shape: Shape,
}

impl JsonSchema for PlacedShape {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        WirePlacedShape::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        WirePlacedShape::json_schema(generator)
    }
}

impl PlacedShape {
    /// `count` points spread evenly over the shape, the same every time: a sunflower spiral over
    /// the shape's reach, kept where it falls inside, gives the candidates; picks start at even
    /// strides through them and relax to the middle of the candidates nearest each, so they end up
    /// evenly apart and well inside whatever the shape is.
    pub fn spread(&self, count: u32) -> Vec<Pos<Meters>> {
        let reach = self.reach().0.max(0.1);
        let golden = PI * (3.0 - 5f64.sqrt());
        let inside: Vec<Pos<Meters>> = (0..SPREAD_CANDIDATES)
            .map(|index| {
                let radius = reach * ((index as f64 + 0.5) / SPREAD_CANDIDATES as f64).sqrt();
                let angle = index as f64 * golden;
                Pos::new(
                    self.at.x + radius * angle.cos(),
                    self.at.y + radius * angle.sin(),
                )
            })
            .filter(|point| self.contains(*point))
            .collect();
        if inside.is_empty() || count == 0 {
            return vec![self.at; count as usize];
        }
        let mut picks: Vec<usize> = (0..count)
            .map(|k| {
                let stride = (k as f64 + 0.5) * inside.len() as f64 / count as f64;
                (stride as usize).min(inside.len() - 1)
            })
            .collect();
        for _ in 0..SPREAD_ROUNDS {
            let mut sums = vec![(DVec2::ZERO, 0usize); picks.len()];
            for point in &inside {
                let owner = nearest_index(picks.iter().map(|pick| inside[*pick]), *point)
                    .expect("count is not zero, so there are picks");
                sums[owner].0 += DVec2::new(point.x, point.y);
                sums[owner].1 += 1;
            }
            for (pick, (sum, members)) in picks.iter_mut().zip(sums) {
                if members > 0 {
                    let mean = sum / members as f64;
                    *pick = nearest_index(inside.iter().copied(), Pos::new(mean.x, mean.y))
                        .expect("inside is not empty");
                }
            }
        }
        picks.into_iter().map(|pick| inside[pick]).collect()
    }

    /// A shape with its middle on `centre`, turned to `facing`: a cone's or a line's middle is
    /// halfway along its length.
    pub fn centred(shape: Shape, centre: Pos<Meters>, facing: Radians) -> PlacedShape {
        PlacedShape {
            at: centre - facing.heading() * shape.to_middle(),
            facing,
            shape,
        }
    }

    /// Where its middle lies: a circle's or a rectangle's centre, halfway along a cone or a line.
    pub fn middle(&self) -> Pos<Meters> {
        self.at + self.facing.heading() * self.shape.to_middle()
    }

    /// A shape reaching out from `start` toward `facing`: a circle round it, and a rectangle's
    /// back edge, a cone's tip or a line's start on it.
    pub fn from_start(shape: Shape, start: Pos<Meters>, facing: Radians) -> PlacedShape {
        let ahead = match shape {
            Shape::Rect { width, .. } => width.0 / 2.0,
            Shape::Circle { .. } | Shape::Cone { .. } | Shape::Line { .. } => 0.0,
        };
        PlacedShape {
            at: start + facing.heading() * ahead,
            facing,
            shape,
        }
    }

    pub fn contains(&self, point: Pos<Meters>) -> bool {
        let offset = point - self.at;
        match self.shape {
            Shape::Circle { radius } => offset.length() <= radius.0,
            Shape::Rect { width, height } => {
                let (along, across) = self.local(offset);
                along.abs() <= width.0 / 2.0 && across.abs() <= height.0 / 2.0
            }
            Shape::Cone { angle, length } => {
                let distance = offset.length();
                if distance > length.0 {
                    return false;
                }
                if distance == 0.0 {
                    return true;
                }
                let (along, across) = self.local(offset);
                let turned = across.atan2(along).abs();
                turned <= f64::from(angle.radians().0) / 2.0
            }
            Shape::Line { length, width } => {
                let (along, across) = self.local(offset);
                (0.0..=length.0).contains(&along) && across.abs() <= width.0 / 2.0
            }
        }
    }

    pub fn reach(&self) -> Meters {
        self.shape.reach()
    }

    /// The points around the shape's edge, enough for a drawn ring or a bounding box.
    pub fn outline(&self) -> Vec<Pos<Meters>> {
        let steps = OUTLINE_STEPS;
        let heading = self.facing.heading();
        let side = Offset::new(-heading.y, heading.x);
        let along = |a: f64, b: f64| self.at + heading * a + side * b;
        match self.shape {
            Shape::Circle { radius } => (0..steps)
                .map(|step| {
                    let angle = std::f64::consts::TAU * step as f64 / steps as f64;
                    self.at + Offset::new(angle.cos(), angle.sin()) * radius.0
                })
                .collect(),
            Shape::Rect { width, height } => {
                let (w, h) = (width.0 / 2.0, height.0 / 2.0);
                vec![along(-w, -h), along(w, -h), along(w, h), along(-w, h)]
            }
            Shape::Cone { angle, length } => {
                let sweep = f64::from(angle.radians().0);
                let half = sweep / 2.0;
                let arc = steps.max(2);
                std::iter::once(self.at)
                    .chain((0..=arc).map(|step| {
                        let turn = -half + sweep * step as f64 / arc as f64;
                        along(turn.cos() * length.0, turn.sin() * length.0)
                    }))
                    .collect()
            }
            Shape::Line { length, width } => {
                let w = width.0 / 2.0;
                vec![
                    along(0.0, -w),
                    along(length.0, -w),
                    along(length.0, w),
                    along(0.0, w),
                ]
            }
        }
    }

    fn local(&self, offset: Offset<Meters>) -> (f64, f64) {
        let heading = self.facing.heading();
        let along = offset.x * heading.x + offset.y * heading.y;
        let across = -offset.x * heading.y + offset.y * heading.x;
        (along, across)
    }
}

pub fn facing_from(from: Pos<Meters>, toward: Pos<Meters>) -> Radians {
    if from.distance(toward) == Meters(0.0) {
        Radians::SOUTH
    } else {
        Radians::of(toward - from)
    }
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy)]
#[schemars(rename = "PlacedShape")]
struct WirePlacedShape {
    #[schemars(with = "crate::core::math::PosSchema")]
    at: Pos<Meters>,
    facing: Radians,
    shape: WireShape,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy)]
#[schemars(rename = "WireShape")]
enum WireShape {
    Circle { radius: Meters },
    Rect { width: Meters, height: Meters },
    Cone { angle: Degrees, length: Meters },
    Line { length: Meters, width: Meters },
}

impl From<PlacedShape> for WirePlacedShape {
    fn from(placed: PlacedShape) -> WirePlacedShape {
        let shape = match placed.shape {
            Shape::Circle { radius } => WireShape::Circle { radius },
            Shape::Rect { width, height } => WireShape::Rect { width, height },
            Shape::Cone { angle, length } => WireShape::Cone { angle, length },
            Shape::Line { length, width } => WireShape::Line { length, width },
        };
        WirePlacedShape {
            at: placed.at,
            facing: placed.facing,
            shape,
        }
    }
}

impl From<WirePlacedShape> for PlacedShape {
    fn from(wire: WirePlacedShape) -> PlacedShape {
        let shape = match wire.shape {
            WireShape::Circle { radius } => Shape::Circle { radius },
            WireShape::Rect { width, height } => Shape::Rect { width, height },
            WireShape::Cone { angle, length } => Shape::Cone { angle, length },
            WireShape::Line { length, width } => Shape::Line { length, width },
        };
        PlacedShape {
            at: wire.at,
            facing: wire.facing,
            shape,
        }
    }
}

/// How many candidate points a spread picks among, and how many rounds its picks relax over.
const SPREAD_CANDIDATES: usize = 4096;
const SPREAD_ROUNDS: usize = 12;

fn nearest_index(points: impl Iterator<Item = Pos<Meters>>, to: Pos<Meters>) -> Option<usize> {
    points
        .enumerate()
        .min_by(|a, b| (a.1 - to).length().total_cmp(&(b.1 - to).length()))
        .map(|(index, _)| index)
}
