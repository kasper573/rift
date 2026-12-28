//! The geometry a gesture reads off the scene: what encloses a point, the side of a building's
//! wall nearest it, and the lines and outlines a stroke makes.

use engine::core::geometry::inside_outline;
use engine::core::ground::SAMPLES_PER_METER;
use engine::core::math::{Offset, Pos};
use engine::core::units::{Meters, Storey};
use engine::systems::area::prop::MAX_POLYGON_POINTS;
use engine::systems::area::{AreaModule, AreaModuleKind};
use engine::systems::build::{Building, Lattice};
use geo::algorithm::buffer::{BufferStyle, LineCap, LineJoin};
use geo::{
    Area, BooleanOps, Buffer, ConvexHull, Coord, LineString, MultiPolygon, Polygon, unary_union,
};

use super::draw::DrawCx;

/// What encloses a point: a room of a building, a floor, or a yard a wall runs all round.
pub enum Enclosure {
    Room {
        pointer: String,
        building: Box<Building>,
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
    for (pointer, module) in cx.round(AreaModuleKind::Building, at, Meters(0.0)) {
        let AreaModule::Building(building) = module else {
            continue;
        };
        for (room, outline) in outlines(building, storey).into_iter().enumerate() {
            if inside_outline(&outline, at) {
                return Some(Enclosure::Room {
                    pointer: pointer.to_owned(),
                    building: Box::new(building.clone()),
                    storey: storey.index(),
                    room,
                    outline,
                });
            }
        }
    }
    let here = |kind| cx.round(kind, at, Meters(0.0));
    here(AreaModuleKind::Floor)
        .chain(here(AreaModuleKind::Wall))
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

/// How much ground `outline` takes, in square metres.
pub fn area_of(outline: &[Pos<Meters>]) -> f64 {
    let twice: f64 = (0..outline.len())
        .map(|at| {
            let (a, b) = (outline[at], outline[(at + 1) % outline.len()]);
            a.x * b.y - b.x * a.y
        })
        .sum();
    twice.abs() / 2.0
}

/// The outline of each room of a building's `storey` where the building stands, none of a storey
/// it doesn't have.
pub fn outlines(building: &Building, storey: Storey) -> Vec<Vec<Pos<Meters>>> {
    if building.storeys.len() <= storey.index() {
        return Vec::new();
    }
    let place = |corner: &Lattice| building.place(corner.meters());
    let rooms = building.rooms(storey.index()).iter();
    rooms.map(|room| room.iter().map(place).collect()).collect()
}

/// The building whose ground storey holds `at`, with where it is written.
pub fn building_at(cx: &DrawCx, at: Pos<Meters>) -> Option<(String, Building)> {
    let mut here = cx.round(AreaModuleKind::Building, at, Meters(0.0));
    here.find_map(|(pointer, module)| match module {
        AreaModule::Building(building)
            if outlines(building, Storey::GROUND)
                .iter()
                .any(|room| inside_outline(room, at)) =>
        {
            Some((pointer.to_owned(), building.clone()))
        }
        _ => None,
    })
}

/// How near a wall the pointer is to mean it, in metres.
const BY_THE_WALL: f64 = 1.0;

/// The point of a building's lattice on a wall of its `storey` nearest `at`, within reach of it,
/// with the building and where it is written.
pub fn on_wall(
    cx: &DrawCx,
    at: Pos<Meters>,
    storey: Storey,
) -> Option<(String, Building, Lattice)> {
    let mut nearest: Option<(f64, &str, &Building, Lattice)> = None;
    for (pointer, module) in cx.round(AreaModuleKind::Building, at, Meters(BY_THE_WALL)) {
        let AreaModule::Building(building) = module else {
            continue;
        };
        if building.storeys.len() <= storey.index() {
            continue;
        }
        for outline in building.rooms(storey.index()) {
            for side in 0..outline.len() {
                let (start, end) = (outline[side], outline[(side + 1) % outline.len()]);
                let (from, to) = (building.place(start.meters()), building.place(end.meters()));
                let length = from.distance_to(to);
                if length < 1.0 {
                    continue;
                }
                let share = ((at - from).dot(to - from) / (length * length)).clamp(0.0, 1.0);
                let far = (from + (to - from) * share).distance_to(at);
                if far > BY_THE_WALL || nearest.is_some_and(|near| near.0 <= far) {
                    continue;
                }
                let steps = (length / Lattice::STEP.0).round() as i32;
                let along =
                    ((share * f64::from(steps)).round() as i32).clamp(1, (steps - 1).max(1));
                let on = Lattice(
                    start.0 + (end.0 - start.0).signum() * along,
                    start.1 + (end.1 - start.1).signum() * along,
                );
                nearest = Some((far, pointer, building, on));
            }
        }
    }
    nearest.map(|(_, pointer, building, on)| (pointer.to_owned(), building.clone(), on))
}

/// How far the nearest way of the scene lies from `at`, none in a scene without ways.
pub fn nearest_way(cx: &DrawCx, at: Pos<Meters>) -> Option<f64> {
    let nearest = (cx.scene).nearest(AreaModuleKind::Way, at, |module| match module {
        AreaModule::Way(way) => Some(distance_to_line(&way.points, at)),
        _ => None,
    });
    nearest.map(|(_, far)| far)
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

/// The outline of the ground [`swept`] within `half` of a stroke, reaching on to either side over
/// what is `wet` where that ends within `half` more: a river no wider than the strip goes whole
/// wherever the strip covers its middle, and a lake stays beside it.
pub fn swept_to_shore(
    points: &[Pos<Meters>],
    half: f64,
    wet: &dyn Fn(Pos<Meters>) -> bool,
) -> Vec<Pos<Meters>> {
    let strip = swept(points, half);
    if strip.len() < 3 {
        return strip;
    }
    let mut pieces = vec![polygon_of(&strip)];
    for side in [1.0, -1.0] {
        let ribs = ribs(&thinned(points, half), half, side);
        let shores: Vec<Option<[Pos<Meters>; 2]>> = (ribs.iter())
            .map(|&(at, out)| {
                let steps = (half / SHORE_STEP).ceil() as usize;
                let reached = |step: usize| at + out * (half + step as f64 * SHORE_STEP);
                let wet_for = (0..=steps).position(|step| !wet(reached(step)))?;
                // The bank is read between the ground's samples, and the last wet one may lie on.
                (wet_for > 0).then(|| [at + out * (half - SHORE_STEP), reached(wet_for + 1)])
            })
            .collect();
        for beside in shores.windows(2) {
            if let [Some([near, far]), Some([next, next_far])] = *beside {
                pieces.push(polygon_of(&[near, far, next_far, next]).convex_hull());
            }
        }
    }
    let widest = (unary_union(&pieces).into_iter())
        .max_by(|a, b| a.unsigned_area().total_cmp(&b.unsigned_area()));
    widest.map_or(strip, |widest| corners_of(widest.exterior()))
}

/// How far apart a strip feels for the shore, along it and out from it: half of what lies between
/// two of the ground's samples.
const SHORE_STEP: f64 = 0.5 / SAMPLES_PER_METER as f64;

/// Spots along the line through `points`, run on by `half` at both its ends, each with the way out
/// of the line to its `side`: at a bend, all the ways between those of the two it joins.
fn ribs(points: &[Pos<Meters>], half: f64, side: f64) -> Vec<(Pos<Meters>, Offset<Meters>)> {
    let mut ribs: Vec<(Pos<Meters>, Offset<Meters>)> = Vec::new();
    let last = points.len().saturating_sub(2);
    for (index, ends) in points.windows(2).enumerate() {
        let long = ends[0].distance_to(ends[1]);
        if long <= 0.0 {
            continue;
        }
        let along = (ends[1] - ends[0]) * (1.0 / long);
        let out = Offset::new(-along.y, along.x) * side;
        if let Some(&(_, before)) = ribs.last() {
            let turned =
                (before.x * out.y - before.y * out.x).atan2(before.x * out.x + before.y * out.y);
            let fan = (turned.abs() * half / SHORE_STEP).ceil() as usize;
            ribs.extend((1..fan).map(|part| {
                let (sin, cos) = (turned * part as f64 / fan as f64).sin_cos();
                let way = Offset::new(
                    before.x * cos - before.y * sin,
                    before.x * sin + before.y * cos,
                );
                (ends[0], way)
            }));
        }
        let from = if index == 0 { -half } else { 0.0 };
        let to = if index == last { long + half } else { long };
        let steps = ((to - from) / SHORE_STEP).ceil();
        ribs.extend((0..=steps as usize).map(|step| {
            let at = from + (to - from) * step as f64 / steps;
            (ends[0] + along * at, out)
        }));
    }
    ribs
}

/// How much more coarsely each try at a stroke's outline follows it than the try before.
const COARSER: f64 = 1.5;

/// The ground within `half` of the line through `points`, squared off at its ends.
pub(super) fn band(points: &[Pos<Meters>], half: f64) -> MultiPolygon {
    let line = LineString::from_iter(points.iter().map(|at| Coord { x: at.x, y: at.y }));
    let style = BufferStyle::new(half)
        .line_cap(LineCap::Square)
        .line_join(LineJoin::Bevel);
    line.buffer_with_style(style)
}

/// The outline within `half` of the line through `points`, the widest of what it rings if it
/// crosses itself.
fn banded(points: &[Pos<Meters>], half: f64) -> Vec<Pos<Meters>> {
    let Some(widest) = band(points, half)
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

/// `outline` with `piece` joined to it: one outline round both where they touch or lie over
/// each other, none where the piece lies apart. Ground the two ring round between them is taken
/// in, as an outline holds no hole.
pub fn joined(outline: &[Pos<Meters>], piece: &[Pos<Meters>]) -> Option<Vec<Pos<Meters>>> {
    let together = polygon_of(outline).union(&polygon_of(piece));
    let [one] = together.0.as_slice() else {
        return None;
    };
    Some(corners_of(one.exterior()))
}

/// Whether `piece` lies over ground of `outline`, more than along an edge they share.
pub fn overlaps(outline: &[Pos<Meters>], piece: &[Pos<Meters>]) -> bool {
    let shared = polygon_of(outline).intersection(&polygon_of(piece));
    shared.unsigned_area() >= SLIVER
}

/// What is left of an outline a piece is cut out of.
#[derive(Clone, Debug, PartialEq)]
pub enum Cut {
    /// The piece lies apart from it.
    Untouched,
    /// The pieces left, one or more.
    Kept(Vec<Vec<Pos<Meters>>>),
    /// The piece lies inside it, touching no edge.
    Hole,
    /// Nothing is left.
    All,
}

/// `outline` with `piece` cut out of it. What is left smaller than [`SLIVER`] goes with the cut.
pub fn cut(outline: &[Pos<Meters>], piece: &[Pos<Meters>]) -> Cut {
    let whole = polygon_of(outline);
    let left = whole.difference(&polygon_of(piece));
    if left.0.iter().any(|part| !part.interiors().is_empty()) {
        return Cut::Hole;
    }
    let kept: Vec<&Polygon> = (left.0.iter())
        .filter(|part| part.unsigned_area() >= SLIVER)
        .collect();
    let left_over: f64 = kept.iter().map(|part| part.unsigned_area()).sum();
    if kept.is_empty() {
        Cut::All
    } else if kept.len() == 1 && whole.unsigned_area() - left_over < SLIVER {
        Cut::Untouched
    } else {
        Cut::Kept(
            kept.into_iter()
                .map(|part| corners_of(part.exterior()))
                .collect(),
        )
    }
}

/// The least ground that counts as a piece of its own, in square metres.
const SLIVER: f64 = 0.01;

pub(super) fn polygon_of(outline: &[Pos<Meters>]) -> Polygon {
    let ring = LineString::from_iter(outline.iter().map(|at| Coord { x: at.x, y: at.y }));
    Polygon::new(ring, Vec::new())
}

/// The corners of a closed ring, without the one that closes it and without those that lie on
/// the straight line between their neighbours.
pub(super) fn corners_of(ring: &LineString) -> Vec<Pos<Meters>> {
    let mut corners: Vec<Pos<Meters>> = (ring.coords())
        .map(|coord| Pos::new(coord.x, coord.y))
        .collect();
    corners.pop();
    let mut at = 0;
    while corners.len() > 3 && at < corners.len() {
        let before = corners[(at + corners.len() - 1) % corners.len()];
        let after = corners[(at + 1) % corners.len()];
        let (along, off) = (after - before, corners[at] - before);
        if (along.x * off.y - along.y * off.x).abs() < 1e-9 {
            corners.remove(at);
        } else {
            at += 1;
        }
    }
    corners
}
