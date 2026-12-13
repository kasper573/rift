//! The geometry a gesture reads off the scene: what encloses a point, the side of a building's
//! wall nearest it, and the lines and outlines a stroke makes.

use bevy::math::DVec2;
use engine::core::geometry::inside_outline;
use engine::core::math::Pos;
use engine::core::units::{Degrees, Meters, Storey};
use engine::systems::area::AreaModule;
use engine::systems::area::prop::MAX_POLYGON_POINTS;
use engine::systems::build::building::{BuildingPartition, BuildingRoom, LatticeSteps};
use engine::systems::build::{Building, Lattice, WallId};
use geo::algorithm::buffer::{BufferStyle, LineCap, LineJoin};
use geo::{Area, Buffer, Coord, LineString};

use super::draw::{DrawCx, DrawShape, DrawnChange, Gesture, Refused};
use super::lay::lattice_at;

/// What encloses a point: a room of a building, a floor, or a yard a wall runs all round.
pub enum Enclosure {
    Room {
        pointer: String,
        building: Building,
        storey: usize,
        room: usize,
        outline: Vec<Pos<Meters>>,
    },
    Floor(Vec<Pos<Meters>>),
    Yard(Vec<Pos<Meters>>),
}

impl Enclosure {
    pub fn outline(self) -> Vec<Pos<Meters>> {
        match self {
            Enclosure::Room { outline, .. }
            | Enclosure::Floor(outline)
            | Enclosure::Yard(outline) => outline,
        }
    }
}

/// What encloses `at` on `storey`: the room it lies in, else the smallest floor of the storey
/// or walled yard round it.
pub fn around(cx: &DrawCx, at: Pos<Meters>, storey: Storey) -> Option<Enclosure> {
    for (pointer, module) in cx.modules() {
        let AreaModule::Building(building) = module else {
            continue;
        };
        let Some(held) = building.storeys.get(storey.index()) else {
            continue;
        };
        for (room, outline) in held
            .rooms
            .iter()
            .map(|room| placed(building, room))
            .enumerate()
        {
            if inside_outline(&outline, at) {
                return Some(Enclosure::Room {
                    pointer: pointer.to_owned(),
                    building: building.clone(),
                    storey: storey.index(),
                    room,
                    outline,
                });
            }
        }
    }
    cx.modules()
        .filter_map(|(_, module)| match module {
            AreaModule::Floor(floor) if floor.storey == storey => {
                Some(Enclosure::Floor(floor.outline.clone()))
            }
            AreaModule::Wall(run) if storey == Storey::GROUND && closed(&run.points) => {
                Some(Enclosure::Yard(run.points[..run.points.len() - 1].to_vec()))
            }
            _ => None,
        })
        .filter(|enclosure| match enclosure {
            Enclosure::Floor(outline) | Enclosure::Yard(outline) => inside_outline(outline, at),
            Enclosure::Room { .. } => false,
        })
        .min_by(|a, b| {
            let size = |enclosure: &Enclosure| match enclosure {
                Enclosure::Floor(outline) | Enclosure::Yard(outline) => area_of(outline),
                Enclosure::Room { outline, .. } => area_of(outline),
            };
            size(a).total_cmp(&size(b))
        })
}

/// Whether a line ends where it began, round at least a triangle.
fn closed(points: &[Pos<Meters>]) -> bool {
    points.len() >= 4 && points[0].distance_to(points[points.len() - 1]) < 0.25
}

fn area_of(outline: &[Pos<Meters>]) -> f64 {
    let twice: f64 = (0..outline.len())
        .map(|at| {
            let (a, b) = (outline[at], outline[(at + 1) % outline.len()]);
            a.x * b.y - b.x * a.y
        })
        .sum();
    twice.abs() / 2.0
}

/// A room's outline where its building stands.
fn placed(building: &Building, room: &BuildingRoom) -> Vec<Pos<Meters>> {
    room.outline
        .iter()
        .map(|corner| building.place(corner.meters()))
        .collect()
}

/// The building whose ground storey holds `at`, with where it is written.
pub fn building_at(cx: &DrawCx, at: Pos<Meters>) -> Option<(String, Building)> {
    cx.modules().find_map(|(pointer, module)| match module {
        AreaModule::Building(building)
            if building.storeys.first().is_some_and(|ground| {
                ground
                    .rooms
                    .iter()
                    .any(|room| inside_outline(&placed(building, room), at))
            }) =>
        {
            Some((pointer.to_owned(), building.clone()))
        }
        _ => None,
    })
}

/// A side of a room: the room among its storey's, the corner the side runs from, and how far
/// along it from that corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WallSide {
    pub room: u16,
    pub side: u16,
    pub along: LatticeSteps,
}

/// How near a wall the pointer is to mean it, in metres.
const BY_THE_WALL: f64 = 1.0;

/// The side of a room's wall on `storey` nearest `at`, within reach of it, with the building
/// and where it is written.
pub fn wall_side(
    cx: &DrawCx,
    at: Pos<Meters>,
    storey: Storey,
) -> Option<(String, Building, WallSide)> {
    let mut nearest: Option<(f64, String, Building, WallSide)> = None;
    for (pointer, module) in cx.modules() {
        let AreaModule::Building(building) = module else {
            continue;
        };
        let Some(held) = building.storeys.get(storey.index()) else {
            continue;
        };
        for (room, held_room) in held.rooms.iter().enumerate() {
            let outline = placed(building, held_room);
            for side in 0..outline.len() {
                let (from, to) = (outline[side], outline[(side + 1) % outline.len()]);
                let length = from.distance_to(to);
                if length < 1.0 {
                    continue;
                }
                let share = ((at - from).dot(to - from) / (length * length)).clamp(0.0, 1.0);
                let far = (from + (to - from) * share).distance_to(at);
                if far > BY_THE_WALL || nearest.as_ref().is_some_and(|near| near.0 <= far) {
                    continue;
                }
                let steps = (length / Lattice::STEP.0).round() as i32;
                let along =
                    ((share * f64::from(steps)).round() as i32).clamp(1, (steps - 1).max(1));
                nearest = Some((
                    far,
                    pointer.to_owned(),
                    building.clone(),
                    WallSide {
                        room: room as u16,
                        side: side as u16,
                        along: LatticeSteps(along),
                    },
                ));
            }
        }
    }
    nearest.map(|(_, pointer, building, side)| (pointer, building, side))
}

/// How far the nearest way of the scene lies from `at`, none in a scene without ways.
pub fn nearest_way(cx: &DrawCx, at: Pos<Meters>) -> Option<f64> {
    cx.modules()
        .filter_map(|(_, module)| match module {
            AreaModule::Way(way) => Some(distance_to_line(&way.points, at)),
            _ => None,
        })
        .min_by(f64::total_cmp)
}

/// A wall drawn inside the building at `inside`: a line a wall that parts nothing, a box a
/// room, each on the lattice of the building.
pub fn in_building(
    cx: &DrawCx,
    inside: &str,
    wall: WallId,
    gesture: &Gesture,
) -> Result<Vec<DrawnChange>, Refused> {
    let Some(AreaModule::Building(building)) = cx
        .modules()
        .find(|(pointer, _)| *pointer == inside)
        .map(|(_, module)| module)
    else {
        return Err(Refused::because(
            "The building the stage is inside of is gone",
        ));
    };
    let mut building = building.clone();
    let style = cx
        .def(building.style)
        .ok_or_else(|| Refused::because("The building's style doesn't load"))?;
    let local = |at: Pos<Meters>| {
        let off = Degrees(-building.yaw.0).rotate(at - building.at);
        lattice_at(DVec2::new(off.x, off.y))
    };
    let Some(storey) = building.storeys.get_mut(gesture.storey.index()) else {
        return Err(Refused::because(
            "The building has no such storey: add one first",
        ));
    };
    let (Some(&from), Some(&to)) = (gesture.points.first(), gesture.points.last()) else {
        return Err(Refused::because("The gesture names no point"));
    };
    let (from, to) = (local(from), local(to));
    match (gesture.shape, gesture.take_away) {
        (DrawShape::Patch, false) => {
            let (low, high) = (
                Lattice(from.0.min(to.0), from.1.min(to.1)),
                Lattice(from.0.max(to.0), from.1.max(to.1)),
            );
            building
                .add_room(gesture.storey.index(), low, high)
                .map_err(Refused::because)?;
        }
        (_, false) => {
            if from == to {
                return Err(Refused::because(
                    "Drag from one end of the wall to the other",
                ));
            }
            storey.partitions.push(BuildingPartition {
                wall: (wall != style.inner).then_some(wall),
                from,
                to,
            });
        }
        (_, true) => {
            let before = storey.partitions.len();
            storey.partitions.retain(|partition| {
                let line = [partition.from.meters(), partition.to.meters()];
                let near = |at: Lattice| {
                    let (a, b, p) = (line[0], line[1], at.meters());
                    let share = ((p - a).dot(b - a) / (b - a).length_squared()).clamp(0.0, 1.0);
                    (a + (b - a) * share).distance(p) <= 0.5
                };
                !near(from) && !near(to)
            });
            if storey.partitions.len() == before {
                return Err(Refused::because("No inner wall stands under the stroke"));
            }
        }
    }
    Ok(vec![DrawnChange::Set(
        inside.to_owned(),
        AreaModule::Building(building),
    )])
}

/// How far `at` lies from the line through `points`.
pub fn distance_to_line(points: &[Pos<Meters>], at: Pos<Meters>) -> f64 {
    nearest_on(points, at).map_or(f64::MAX, |(_, far)| far)
}

/// How far along the line through `points` the point of it nearest `at` lies.
pub fn along(points: &[Pos<Meters>], at: Pos<Meters>) -> f64 {
    nearest_on(points, at).map_or(0.0, |(along, _)| along)
}

/// The point of the line through `points` nearest `at`: how far along the line it lies, and
/// how far from `at`.
fn nearest_on(points: &[Pos<Meters>], at: Pos<Meters>) -> Option<(f64, f64)> {
    let mut walked = 0.0;
    let mut nearest: Option<(f64, f64)> = None;
    for pair in points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let length = from.distance_to(to);
        let share = if length > 0.0 {
            ((at - from).dot(to - from) / (length * length)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let far = (from + (to - from) * share).distance_to(at);
        if nearest.is_none_or(|(_, near)| far < near) {
            nearest = Some((walked + share * length, far));
        }
        walked += length;
    }
    nearest
}

/// The stretches of the line through `points` that lie before `from` and after `to` along it,
/// each at least half a metre long.
pub fn without(points: &[Pos<Meters>], from: f64, to: f64) -> Vec<Vec<Pos<Meters>>> {
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut walked = 0.0;
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let length = a.distance_to(b);
        let at = |along: f64| a + (b - a) * ((along - walked) / length.max(f64::EPSILON));
        if walked < from {
            if before.is_empty() {
                before.push(a);
            }
            before.push(if walked + length <= from { b } else { at(from) });
        }
        if walked + length > to {
            if after.is_empty() {
                after.push(if walked >= to { a } else { at(to) });
            }
            after.push(b);
        }
        walked += length;
    }
    [before, after]
        .into_iter()
        .filter(|kept| {
            kept.windows(2)
                .map(|pair| pair[0].distance_to(pair[1]))
                .sum::<f64>()
                >= 0.5
        })
        .collect()
}

/// The points of a stroke at least `step` apart, its first and its last among them.
pub fn thinned(points: &[Pos<Meters>], step: f64) -> Vec<Pos<Meters>> {
    let mut kept: Vec<Pos<Meters>> = Vec::new();
    for (index, point) in points.iter().enumerate() {
        let last = index + 1 == points.len();
        match kept.last() {
            Some(before) if before.distance_to(*point) < step => {
                if last && kept.len() > 1 {
                    kept.pop();
                    kept.push(*point);
                } else if last && before.distance_to(*point) >= 0.25 {
                    kept.push(*point);
                }
            }
            _ => kept.push(*point),
        }
    }
    kept
}

/// The outline of the ground within `half` of a stroke, squared off at its ends: one simple
/// outline however the stroke wavers or crosses itself, any ground it rings round taken in, and
/// of no more corners than an outline holds, the stroke followed more coarsely where it would
/// take more.
pub fn swept(points: &[Pos<Meters>], half: f64) -> Vec<Pos<Meters>> {
    let mut step = half;
    loop {
        let followed = thinned(points, step);
        if followed.len() < 2 {
            return Vec::new();
        }
        let outline = banded(&followed, half);
        if outline.len() <= MAX_POLYGON_POINTS || followed.len() == 2 {
            return outline;
        }
        step *= COARSER;
    }
}

/// How much more coarsely each try at a stroke's outline follows it than the try before.
const COARSER: f64 = 1.5;

/// The outline within `half` of the line through `points`, the widest of what it rings if it
/// crosses itself.
fn banded(points: &[Pos<Meters>], half: f64) -> Vec<Pos<Meters>> {
    let line = LineString::from_iter(points.iter().map(|at| Coord { x: at.x, y: at.y }));
    let style = BufferStyle::new(half)
        .line_cap(LineCap::Square)
        .line_join(LineJoin::Bevel);
    let Some(widest) = line
        .buffer_with_style(style)
        .into_iter()
        .max_by(|a, b| a.unsigned_area().total_cmp(&b.unsigned_area()))
    else {
        return Vec::new();
    };
    let mut outline: Vec<Pos<Meters>> = widest
        .exterior()
        .coords()
        .map(|coord| Pos::new(coord.x, coord.y))
        .collect();
    outline.pop();
    outline
}
