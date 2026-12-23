//! A storey of a building as it is built: the walls round its rooms and between them, cut for
//! the doors and windows set in them, its floors, and under a ground floor the footing its edge
//! is held by.

use bevy::math::{DVec2, Vec2, Vec3};
use geo::{BooleanOps, Coord, LineString, MultiPolygon, Polygon, unary_union};

use super::WallDef;
use super::look::{BuiltWall, CapLook, FacedWall, SlabLook, StepsLook};
use super::mesh::{BuiltModel, Face, Lay, Mesher};
use super::outline::{self, Shell};
use super::stood::{BuildingPlan, WallOpening};
use super::{frame, laid};
use crate::systems::area::material::MaterialId;
use crate::systems::area::prop::OpeningPasses;

/// The `storey`th storey of the building as it is drawn.
pub(super) fn built(plan: &BuildingPlan, storey: usize) -> BuiltModel {
    let mut mesher = Mesher::default();
    let wall = plan.wall(storey);
    let (low, high) = (
        plan.level(storey) as f32,
        (plan.level(storey) + wall.height.0) as f32,
    );
    let shells = plan.shells(storey);
    let openings = plan.openings(storey);
    if let Some(wall) = wall.built(plan.content) {
        let run = RingWall {
            wall,
            inside: plan.inside(),
            low,
            high,
            openings: &openings,
            floored: false,
        };
        for ring in shells.iter().flat_map(Shell::rings) {
            run.build(&mut mesher, ring, |from, to| {
                open_spans(plan, storey, from, to)
            });
        }
    }
    inner_walls(&mut mesher, plan, storey, &openings, (low, high));
    partitions(&mut mesher, plan, storey, (low, high));
    floors(&mut mesher, plan, storey, &shells, low);
    for flight in plan.flights(storey) {
        if let StepsLook::Built { material, tile, .. } = flight.look {
            laid::flight(
                &mut mesher,
                material,
                (tile.0 as f32, flight.width as f32),
                (flight.foot.as_vec2(), low),
                ((flight.foot + flight.way * flight.run).as_vec2(), high),
                flight.treads,
            );
        }
    }
    if let Some(posts) = &plan.def.posts {
        let look = posts.look(plan.content);
        let foot = if storey == 0 {
            low - laid::SUNK as f32
        } else {
            low
        };
        for at in plan.posts(storey) {
            laid::post(
                &mut mesher,
                look.material,
                (look.tile.0 as f32, look.thick.0 as f32),
                at.as_vec2(),
                (foot, high),
            );
        }
    }
    super::roof::beside(&mut mesher, plan, storey);
    if storey == 0 {
        footing(&mut mesher, plan, &shells, low);
    }
    mesher.finish()
}

/// How far past its rooms' outlines a storey is built: by what stands proud of its walls and of
/// the footing under it.
pub(super) fn reach(plan: &BuildingPlan, storey: usize) -> f64 {
    let proud = |wall: &WallDef| {
        wall.faced(plan.content).map_or(0.0, |faced| {
            faced
                .cap
                .map_or(0.0, |cap| cap.proud.0)
                .max(faced.frame.map_or(0.0, |frame| frame.proud.0))
        })
    };
    let footing = plan.building.storeys[storey]
        .rooms
        .iter()
        .filter(|_| storey == 0)
        .filter_map(|room| plan.floor(room).edge)
        .map(|edge| proud(edge.get(plan.content)))
        .fold(0.0, f64::max);
    proud(plan.wall(storey)).max(footing)
}

/// A wall round a ring of a shell, from `low` to `high`: faced outside as its kind looks, and
/// inside as `inside` says, with no inner face without.
struct RingWall<'a> {
    wall: BuiltWall,
    inside: Option<(MaterialId, f32)>,
    low: f32,
    high: f32,
    openings: &'a [WallOpening],
    /// Whether a floor covers it within its ring, as a ground floor covers its footing: its
    /// coping then reaches in only as far as the ring.
    floored: bool,
}

impl RingWall<'_> {
    /// Builds the run round `ring`, leaving out of each edge the stretches `open` tells, each
    /// from so far along the edge to so far.
    fn build(
        &self,
        mesher: &mut Mesher,
        ring: &[DVec2],
        open: impl Fn(DVec2, DVec2) -> Vec<(f64, f64)>,
    ) {
        let FacedWall {
            material,
            tile,
            cap,
            frame,
        } = &self.wall.faced;
        let thick = self.wall.thick.0;
        let inner = outline::moved_in(ring, thick);
        let round: f64 = outline::edges(ring)
            .map(|(from, to)| (to - from).length())
            .sum();
        let mut walked = 0.0;
        for (at, (from, to)) in outline::edges(ring).enumerate() {
            let length = (to - from).length();
            walked += length;
            let Some(way) = (to - from).try_normalize() else {
                continue;
            };
            let outward = outline::outward(way);
            // Seen from outside, the edge runs from its far end back to its near one.
            let face = Face {
                origin: Vec3::new(to.x as f32, 0.0, to.y as f32),
                right: Vec3::new(-way.x as f32, 0.0, -way.y as f32),
                up: Vec3::Y,
            };
            let lay = Lay {
                tile: tile.0 as f32,
                shift: Vec2::new((round - walked) as f32, -self.high),
                foot: self.low,
                span: self.high - self.low,
            };
            let (near, far) = (inner[at], inner[(at + 1) % inner.len()]);
            let trimmed = (near - from).dot(way);
            let within = (far - near).dot(way);
            let back = Face {
                origin: Vec3::new(near.x as f32, 0.0, near.y as f32),
                right: Vec3::new(way.x as f32, 0.0, way.y as f32),
                up: Vec3::Y,
            };
            let holes: Vec<Polygon<f64>> = self
                .openings
                .iter()
                .filter(|opening| {
                    let along = (opening.on - from).dot(way);
                    opening.outward.dot(outward) > 0.5
                        && (opening.on - from).dot(outward).abs() <= ON_LINE
                        && (0.0..=length).contains(&along)
                })
                .map(|opening| {
                    let middle = (to - opening.on).dot(way);
                    ring_polygon(opening.outline.iter().map(|corner| {
                        DVec2::new(
                            middle + corner.x,
                            f64::from(self.low) + opening.up + corner.y,
                        )
                    }))
                })
                .collect();
            let holes = unary_union(&holes);
            let spans = stretches(length, &open(from, to));
            for &(start, end) in &spans {
                // The stretch as its outer face tells it, from the edge's far end.
                let (left, right) = (length - end, length - start);
                let panel = rect_polygon(
                    DVec2::new(left, f64::from(self.low)),
                    DVec2::new(right, f64::from(self.high)),
                );
                let cut = holes.intersection(&MultiPolygon::new(vec![panel.clone()]));
                let faced = MultiPolygon::new(vec![panel]).difference(&holes);
                for piece in &faced {
                    let (outer, yards) = corners_of(piece, |corner| corner);
                    mesher.polygon(*material, &face, &outer, &yards, &lay);
                }
                for hole in &cut {
                    for (from, to) in outline::edges(&ring_of(hole.exterior())) {
                        let on_edge = |at: f64, edge: f64| (at - edge).abs() <= ON_LINE;
                        let along_foot = on_edge(from.y, f64::from(self.low))
                            && on_edge(to.y, f64::from(self.low));
                        let along_head = on_edge(from.y, f64::from(self.high))
                            && on_edge(to.y, f64::from(self.high));
                        let along_side = (on_edge(from.x, left) && on_edge(to.x, left))
                            || (on_edge(from.x, right) && on_edge(to.x, right));
                        if along_foot || along_head || along_side {
                            continue;
                        }
                        reveal(mesher, *material, &face, (from, to), thick as f32, lay.tile);
                    }
                }
                // The same stretch as the inner face tells it, from the edge's near end.
                let behind = |on: f64| (length - trimmed - on).clamp(0.0, within);
                if let Some((inside, inside_tile)) = self.inside {
                    let lay = Lay {
                        tile: inside_tile,
                        shift: Vec2::new(walked as f32, -self.high),
                        foot: self.low,
                        span: self.high - self.low,
                    };
                    let panel = rect_polygon(
                        DVec2::new(behind(right), f64::from(self.low)),
                        DVec2::new(behind(left), f64::from(self.high)),
                    );
                    let mirrored = MultiPolygon::new(
                        holes
                            .iter()
                            .map(|hole| {
                                ring_polygon(ring_of(hole.exterior()).into_iter().map(|corner| {
                                    DVec2::new(length - trimmed - corner.x, corner.y)
                                }))
                            })
                            .collect(),
                    );
                    for piece in &MultiPolygon::new(vec![panel]).difference(&mirrored) {
                        let (outer, yards) = corners_of(piece, |corner| corner);
                        mesher.polygon(inside, &back, &outer, &yards, &lay);
                    }
                }
                // Its top, between the two faces, where neither a coping nor a floor covers it.
                if cap.is_none() && !self.floored {
                    let top = Face {
                        origin: Vec3::new(0.0, self.high, 0.0),
                        right: Vec3::X,
                        up: -Vec3::Z,
                    };
                    let outer_at = |on: f64| to - way * on;
                    let inner_at = |on: f64| near + way * behind(on);
                    let flat = |at: DVec2| Vec2::new(at.x as f32, -at.y as f32);
                    mesher.polygon(
                        *material,
                        &top,
                        &[
                            flat(outer_at(left)),
                            flat(outer_at(right)),
                            flat(inner_at(right)),
                            flat(inner_at(left)),
                        ],
                        &[],
                        &Lay::tiled(lay.tile),
                    );
                }
                // An end that stands free of the next edge is closed across the wall's thickness.
                let across = Vec3::new(outward.x as f32, 0.0, outward.y as f32);
                let (low, high) = (Vec2::new(0.0, self.low), Vec2::new(thick as f32, self.high));
                if start > ON_LINE {
                    let end_face = Face {
                        origin: face.at(Vec2::new(right as f32, 0.0)),
                        right: -across,
                        up: Vec3::Y,
                    };
                    mesher.rect(*material, &end_face, low, high, &lay);
                }
                if end < length - ON_LINE {
                    let end_face = Face {
                        origin: face.at(Vec2::new(left as f32, 0.0)) - across * thick as f32,
                        right: across,
                        up: Vec3::Y,
                    };
                    mesher.rect(*material, &end_face, low, high, &lay);
                }
                if let Some(frame) = frame {
                    let blocked: Vec<(Vec2, Vec2)> = cut
                        .iter()
                        .map(|hole| {
                            let (low, high) = ring_of(hole.exterior()).iter().fold(
                                (DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)),
                                |(low, high), corner| (low.min(*corner), high.max(*corner)),
                            );
                            (low.as_vec2(), high.as_vec2())
                        })
                        .collect();
                    frame::wall(
                        mesher,
                        frame,
                        &face,
                        (
                            Vec2::new(left as f32, self.low),
                            Vec2::new(right as f32, self.high),
                        ),
                        &blocked,
                    );
                }
            }
        }
        if let Some(cap) = cap {
            self.cap(mesher, cap, ring, &inner);
        }
    }

    /// The coping along the top of the run round `ring`, over the wall from its outer face to
    /// `inner` and standing proud of it.
    fn cap(&self, mesher: &mut Mesher, cap: &CapLook, ring: &[DVec2], inner: &[DVec2]) {
        let proud = outline::moved_in(ring, -cap.proud.0);
        let lay = Lay::tiled(cap.tile.0 as f32);
        let thick = cap.thick.0 as f32;
        let foot = self.high - thick;
        let top = Face {
            origin: Vec3::new(0.0, self.high, 0.0),
            right: Vec3::X,
            up: -Vec3::Z,
        };
        let under = Face {
            origin: Vec3::new(0.0, foot, 0.0),
            right: Vec3::X,
            up: Vec3::Z,
        };
        let band = |mesher: &mut Mesher, face: &Face, flip: f32, a: &[DVec2], b: &[DVec2]| {
            // Round a yard the ring that stands proud is the smaller of the two.
            let (wide, narrow) = if outline::area(a).abs() >= outline::area(b).abs() {
                (a, b)
            } else {
                (b, a)
            };
            let flat = |ring: &[DVec2]| -> Vec<Vec2> {
                ring.iter()
                    .map(|corner| Vec2::new(corner.x as f32, flip * corner.y as f32))
                    .collect()
            };
            mesher.polygon(cap.material, face, &flat(wide), &[flat(narrow)], &lay);
        };
        band(
            mesher,
            &top,
            -1.0,
            &proud,
            if self.floored { ring } else { inner },
        );
        band(mesher, &under, 1.0, &proud, ring);
        for (from, to) in outline::edges(&proud) {
            let Some(way) = (to - from).try_normalize() else {
                continue;
            };
            let face = Face {
                origin: Vec3::new(to.x as f32, foot, to.y as f32),
                right: Vec3::new(-way.x as f32, 0.0, -way.y as f32),
                up: Vec3::Y,
            };
            mesher.rect(
                cap.material,
                &face,
                Vec2::ZERO,
                Vec2::new((to - from).length() as f32, thick),
                &lay,
            );
        }
    }
}

/// How near a line a point lies to count as on it.
const ON_LINE: f64 = 1e-3;

/// How far inside its outline the edge of a floor's slab lies, so it never lies in the face of
/// the wall it is built into.
const SEAM: f64 = 0.01;

/// How far over the ground a ground floor's slab and the top of the footing round it are drawn:
/// the ground lies level at the floor's own height under and round it, and the two would be
/// drawn through one another.
const PROUD: f32 = 0.01;

/// The stretches of a side `length` long left standing by the `open` ones, each from so far
/// along it to so far.
fn stretches(length: f64, open: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut open: Vec<(f64, f64)> = open.to_vec();
    open.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut standing = Vec::new();
    let mut from = 0.0;
    for (start, end) in open {
        if start - from > ON_LINE {
            standing.push((from, start));
        }
        from = f64::max(from, end);
    }
    if length - from > ON_LINE {
        standing.push((from, length));
    }
    standing
}

/// The stretches of the edge from `from` to `to` that sides of the storey's rooms standing open
/// run along, each from so far along the edge to so far.
fn open_spans(plan: &BuildingPlan, storey: usize, from: DVec2, to: DVec2) -> Vec<(f64, f64)> {
    let length = (to - from).length();
    let Some(way) = (to - from).try_normalize() else {
        return Vec::new();
    };
    let across = outline::outward(way);
    plan.building.storeys[storey]
        .rooms
        .iter()
        .flat_map(|room| {
            let corners = room.corners();
            let count = corners.len();
            room.open
                .iter()
                .filter_map(|side| {
                    let (a, b) = (
                        *corners.get(usize::from(*side))?,
                        corners[(usize::from(*side) + 1) % count],
                    );
                    let on_line = |at: DVec2| (at - from).dot(across).abs() <= ON_LINE;
                    let (start, end) = ((a - from).dot(way), (b - from).dot(way));
                    let (start, end) = (start.min(end).max(0.0), start.max(end).min(length));
                    (on_line(a) && on_line(b) && end - start > ON_LINE).then_some((start, end))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The walls between the storey's rooms: one along every stretch two rooms share a side over,
/// faced on both sides as the building's inner wall looks.
fn inner_walls(
    mesher: &mut Mesher,
    plan: &BuildingPlan,
    storey: usize,
    openings: &[WallOpening],
    (low, high): (f32, f32),
) {
    let wall = plan.inner();
    let Some(FacedWall { material, tile, .. }) = &wall.faced(plan.content) else {
        return;
    };
    let thick = wall.thick.0;
    for SharedSide {
        from,
        way,
        across,
        start,
        end,
    } in shared_sides(plan, storey)
    {
        let on_line = |at: DVec2| (at - from).dot(across).abs() <= ON_LINE;
        let lay = Lay {
            tile: tile.0 as f32,
            shift: Vec2::new(0.0, -high),
            foot: low,
            span: high - low,
        };
        // The wall stands astride the line the rooms share: a face on either side.
        for side in [1.0, -1.0] {
            let out = across * side;
            let (near, far) = if side > 0.0 {
                (from + way * end, from + way * start)
            } else {
                (from + way * start, from + way * end)
            };
            let run = (far - near).normalize_or_zero();
            let origin = near + out * (thick / 2.0);
            let face = Face {
                origin: Vec3::new(origin.x as f32, 0.0, origin.y as f32),
                right: Vec3::new(run.x as f32, 0.0, run.y as f32),
                up: Vec3::Y,
            };
            let holes: Vec<Polygon<f64>> = openings
                .iter()
                .filter(|opening| {
                    let along = (opening.on - from).dot(way);
                    on_line(opening.on) && (start..=end).contains(&along)
                })
                .map(|opening| {
                    let middle = (opening.on - near).dot(run);
                    let mirror = opening.outward.dot(out).signum();
                    ring_polygon(opening.outline.iter().map(|corner| {
                        DVec2::new(
                            middle + corner.x * mirror,
                            f64::from(low) + opening.up + corner.y,
                        )
                    }))
                })
                .collect();
            let holes = unary_union(&holes);
            let panel = rect_polygon(
                DVec2::new(0.0, f64::from(low)),
                DVec2::new(end - start, f64::from(high)),
            );
            for piece in &MultiPolygon::new(vec![panel.clone()]).difference(&holes) {
                let (outer, yards) = corners_of(piece, |corner| corner);
                mesher.polygon(*material, &face, &outer, &yards, &lay);
            }
            if side > 0.0 {
                for hole in &holes.intersection(&MultiPolygon::new(vec![panel])) {
                    for (from, to) in outline::edges(&ring_of(hole.exterior())) {
                        let foot = f64::from(low);
                        if (from.y - foot).abs() <= ON_LINE && (to.y - foot).abs() <= ON_LINE {
                            continue;
                        }
                        reveal(mesher, *material, &face, (from, to), thick as f32, lay.tile);
                    }
                }
            }
        }
        let top = Face {
            origin: Vec3::new(0.0, high, 0.0),
            right: Vec3::X,
            up: -Vec3::Z,
        };
        let flat = |at: DVec2| Vec2::new(at.x as f32, -at.y as f32);
        let (near, far) = (from + way * start, from + way * end);
        let half = across * (thick / 2.0);
        let mut corners = [near + half, far + half, far - half, near - half];
        if outline::area(&corners) < 0.0 {
            corners.reverse();
        }
        mesher.polygon(
            *material,
            &top,
            &corners.map(flat),
            &[],
            &Lay::tiled(lay.tile),
        );
    }
}

/// The walls inside the storey's rooms that part nothing: each a box along its line, faced all
/// round as its kind looks, as high as its kind and no higher than the storey.
fn partitions(mesher: &mut Mesher, plan: &BuildingPlan, storey: usize, (low, high): (f32, f32)) {
    for partition in plan.partitions(storey) {
        let Some(FacedWall { material, tile, .. }) = &partition.wall.faced(plan.content) else {
            continue;
        };
        let top = high.min(low + partition.wall.height.0 as f32);
        let lay = Lay {
            tile: tile.0 as f32,
            shift: Vec2::new(0.0, -top),
            foot: low,
            span: top - low,
        };
        let corners = partition.stands();
        // Each side is seen from outside, from its far corner back to its near one.
        for (near, far) in outline::edges(&corners) {
            let run = (near - far).normalize_or_zero();
            let face = Face {
                origin: Vec3::new(far.x as f32, 0.0, far.y as f32),
                right: Vec3::new(run.x as f32, 0.0, run.y as f32),
                up: Vec3::Y,
            };
            let panel = rect_polygon(
                DVec2::new(0.0, f64::from(low)),
                DVec2::new((near - far).length(), f64::from(top)),
            );
            let (outer, yards) = corners_of(&panel, |corner| corner);
            mesher.polygon(*material, &face, &outer, &yards, &lay);
        }
        let over = Face {
            origin: Vec3::new(0.0, top, 0.0),
            right: Vec3::X,
            up: -Vec3::Z,
        };
        let flat = |at: DVec2| Vec2::new(at.x as f32, -at.y as f32);
        let mut round = corners;
        if outline::area(&round) < 0.0 {
            round.reverse();
        }
        mesher.polygon(
            *material,
            &over,
            &round.map(flat),
            &[],
            &Lay::tiled(lay.tile),
        );
    }
}

/// A stretch two rooms of a storey share a side over: along the line from `from` running
/// `way`, from `start` to `end` along it, `across` being the way out of the first of the two.
struct SharedSide {
    from: DVec2,
    way: DVec2,
    across: DVec2,
    start: f64,
    end: f64,
}

fn shared_sides(plan: &BuildingPlan, storey: usize) -> Vec<SharedSide> {
    let rooms: Vec<Vec<DVec2>> = plan.building.storeys[storey]
        .rooms
        .iter()
        .map(|room| room.corners())
        .collect();
    let mut shared = Vec::new();
    for (first, room) in rooms.iter().enumerate() {
        for (from, to) in outline::edges(room) {
            let Some(way) = (to - from).try_normalize() else {
                continue;
            };
            let across = outline::outward(way);
            let length = (to - from).length();
            for other in rooms.iter().skip(first + 1) {
                for (a, b) in outline::edges(other) {
                    let on_line = |at: DVec2| (at - from).dot(across).abs() <= ON_LINE;
                    if !on_line(a) || !on_line(b) {
                        continue;
                    }
                    let (start, end) = ((a - from).dot(way), (b - from).dot(way));
                    let (start, end) = (start.min(end).max(0.0), start.max(end).min(length));
                    if end - start > ON_LINE {
                        shared.push(SharedSide {
                            from,
                            way,
                            across,
                            start,
                            end,
                        });
                    }
                }
            }
        }
    }
    shared
}

/// The ground the walls of the storey stand on, each stretch of wall a box going round it,
/// those round its rooms first and then those between them, each told as outer or not: less
/// the sides that stand open, and less every opening that `passes` tells lets through what is
/// asked about.
pub(super) fn standing(
    plan: &BuildingPlan,
    storey: usize,
    passes: impl Fn(&OpeningPasses) -> bool,
) -> Vec<(bool, [DVec2; 4])> {
    let openings = plan.openings(storey);
    let passed = |from: DVec2, way: DVec2, across: DVec2| -> Vec<(f64, f64)> {
        openings
            .iter()
            .filter(|opening| {
                passes(&opening.passes) && (opening.on - from).dot(across).abs() <= ON_LINE
            })
            .map(|opening| {
                let (low, high) = opening
                    .outline
                    .iter()
                    .fold((f64::MAX, f64::MIN), |span, at| {
                        (span.0.min(at.x), span.1.max(at.x))
                    });
                let middle = (opening.on - from).dot(way);
                (middle + low, middle + high)
            })
            .collect()
    };
    let mut boxes = Vec::new();
    let thick = plan.wall(storey).thick.0;
    for shell in plan.shells(storey) {
        for ring in shell.rings() {
            for (from, to) in outline::edges(ring) {
                let Some(way) = (to - from).try_normalize() else {
                    continue;
                };
                let outward = outline::outward(way);
                let mut open = open_spans(plan, storey, from, to);
                open.extend(passed(from, way, outward));
                for (start, end) in stretches((to - from).length(), &open) {
                    let (near, far) = (from + way * start, from + way * end);
                    boxes.push((
                        true,
                        [near, far, far - outward * thick, near - outward * thick],
                    ));
                }
            }
        }
    }
    let half = plan.inner().thick.0 / 2.0;
    for side in shared_sides(plan, storey) {
        let open: Vec<(f64, f64)> = passed(side.from, side.way, side.across)
            .into_iter()
            .map(|(low, high)| (low - side.start, high - side.start))
            .collect();
        for (start, end) in stretches(side.end - side.start, &open) {
            let near = side.from + side.way * (side.start + start);
            let far = side.from + side.way * (side.start + end);
            let out = side.across * half;
            boxes.push((false, [near + out, far + out, far - out, near - out]));
        }
    }
    boxes
}

/// The floor of every room of the storey: a slab seen from above, and over a storey below it
/// from beneath and at its edge too.
fn floors(mesher: &mut Mesher, plan: &BuildingPlan, storey: usize, shells: &[Shell], level: f32) {
    let proud = if storey == 0 { PROUD } else { 0.0 };
    let top = Face {
        origin: Vec3::new(0.0, level + proud, 0.0),
        right: Vec3::X,
        up: -Vec3::Z,
    };
    // The floor stands open over each flight that comes up through it.
    let wells: Vec<Polygon<f64>> = storey
        .checked_sub(1)
        .map(|below| plan.flights(below))
        .unwrap_or_default()
        .iter()
        .map(|flight| ring_polygon(flight.footprint()))
        .collect();
    let wells = unary_union(&wells);
    for room in &plan.building.storeys[storey].rooms {
        let Some(SlabLook {
            material,
            tile,
            thick,
            ..
        }) = plan.floor(room).slab(plan.content)
        else {
            continue;
        };
        let lay = Lay::tiled(tile.0 as f32);
        let slab = MultiPolygon::new(vec![ring_polygon(room.corners())]).difference(&wells);
        for piece in &slab {
            let (above, yards) = corners_of(piece, |corner| DVec2::new(corner.x, -corner.y));
            mesher.polygon(material, &top, &above, &yards, &lay);
            if storey == 0 {
                continue;
            }
            let under = Face {
                origin: Vec3::new(0.0, level - thick.0 as f32, 0.0),
                right: Vec3::X,
                up: Vec3::Z,
            };
            let (below, yards) = corners_of(piece, |corner| corner);
            mesher.polygon(material, &under, &below, &yards, &lay);
        }
    }
    if storey == 0 {
        return;
    }
    let Some(SlabLook {
        material,
        tile,
        thick,
        ..
    }) = plan.def.floor.get(plan.content).slab(plan.content)
    else {
        return;
    };
    for shell in shells {
        for ring in shell.rings() {
            for (from, to) in outline::edges(&outline::moved_in(ring, SEAM)) {
                let Some(way) = (to - from).try_normalize() else {
                    continue;
                };
                let face = Face {
                    origin: Vec3::new(to.x as f32, level - thick.0 as f32, to.y as f32),
                    right: Vec3::new(-way.x as f32, 0.0, -way.y as f32),
                    up: Vec3::Y,
                };
                mesher.rect(
                    material,
                    &face,
                    Vec2::ZERO,
                    Vec2::new((to - from).length() as f32, thick.0 as f32),
                    &Lay::tiled(tile.0 as f32),
                );
            }
        }
    }
}

/// The footing under a ground floor whose kind has its edge held: the edge's wall built down
/// from the floor, round everything the storey stands on.
fn footing(mesher: &mut Mesher, plan: &BuildingPlan, shells: &[Shell], level: f32) {
    let edge = plan.def.floor.get(plan.content).edge;
    let Some(wall) = edge.and_then(|edge| edge.get(plan.content).built(plan.content)) else {
        return;
    };
    let run = RingWall {
        wall,
        inside: None,
        low: level - wall.height.0 as f32,
        high: level + PROUD,
        openings: &[],
        floored: true,
    };
    for shell in shells {
        for ring in shell.rings() {
            run.build(mesher, ring, |_, _| Vec::new());
        }
    }
}

/// The side of an opening through a wall `deep` thick: from the edge of the opening in the
/// wall's `face`, running from `from` to `to` round it, straight back through the wall.
fn reveal(
    mesher: &mut Mesher,
    material: MaterialId,
    face: &Face,
    (from, to): (DVec2, DVec2),
    deep: f32,
    tile: f32,
) {
    let (from, to) = (from.as_vec2(), to.as_vec2());
    let length = (to - from).length();
    if length <= f32::EPSILON {
        return;
    }
    let way = (to - from) / length;
    let side = Face {
        origin: face.at(from),
        right: (face.right * way.x + face.up * way.y).normalize_or_zero(),
        up: -face.normal(),
    };
    mesher.rect(
        material,
        &side,
        Vec2::ZERO,
        Vec2::new(length, deep),
        &Lay::tiled(tile),
    );
}

fn rect_polygon(low: DVec2, high: DVec2) -> Polygon<f64> {
    ring_polygon([
        low,
        DVec2::new(high.x, low.y),
        high,
        DVec2::new(low.x, high.y),
    ])
}

fn ring_polygon(corners: impl IntoIterator<Item = DVec2>) -> Polygon<f64> {
    Polygon::new(
        LineString::from(
            corners
                .into_iter()
                .map(|corner| Coord {
                    x: corner.x,
                    y: corner.y,
                })
                .collect::<Vec<_>>(),
        ),
        Vec::new(),
    )
}

/// The corners of a ring, without the one that closes it.
fn ring_of(line: &LineString<f64>) -> Vec<DVec2> {
    let mut corners: Vec<DVec2> = line
        .coords()
        .map(|corner| DVec2::new(corner.x, corner.y))
        .collect();
    if corners.len() > 1 && corners.first() == corners.last() {
        corners.pop();
    }
    corners
}

/// A polygon's outline and the holes in it, each corner as `placed` puts it.
fn corners_of(
    polygon: &Polygon<f64>,
    placed: impl Fn(DVec2) -> DVec2,
) -> (Vec<Vec2>, Vec<Vec<Vec2>>) {
    let ring = |line: &LineString<f64>| -> Vec<Vec2> {
        ring_of(line)
            .into_iter()
            .map(|corner| placed(corner).as_vec2())
            .collect()
    };
    (
        ring(polygon.exterior()),
        polygon.interiors().iter().map(ring).collect(),
    )
}
