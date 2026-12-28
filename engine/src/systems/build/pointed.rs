//! Which part of a building's kind made what a ray meets first, for a view of the building to lead
//! to where that part is written.

use bevy::math::{DVec2, DVec3, Vec3};

use super::outline;
use super::stood::{BuildingPlan, BuiltPiece, LaidBuilding, WallOpening};
use super::{BuiltModel, MaterialId, roof, storey};
use crate::core::content::Content;
use crate::core::math::Pos;
use crate::core::render::origin::WorldRay;
use crate::core::units::{Degrees, MeterSize, Meters};
use crate::systems::area::LaidModule;
use crate::systems::area::Picture;
use crate::systems::area::prop::PropPlacement;

/// What a building's kind says of a part of the building.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildingPart {
    /// The outer wall of a storey, by its place among the kind's walls.
    Wall(usize),
    Inner,
    Floor,
    Door,
    Windows,
    Posts,
    Roof,
    Gable,
    /// What is strewn round it, by its place among the kind's dressings.
    Dressing(usize),
}

/// The part of the building of `picture` that `ray` meets first, none where it meets no part of
/// one. The pieces are built anew for it, which a press can wait for and a frame can't.
pub fn part_pointed_at(
    content: &Content,
    picture: &Picture,
    ray: WorldRay,
) -> Option<BuildingPart> {
    let area = &picture.area;
    let buildings = picture
        .placed
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Building(building) => Some(building),
            _ => None,
        });
    let built = buildings.filter_map(|building| {
        let local = LocalRay::of(building, building.foot(area.heights.at_hand()), ray);
        met(&BuildingPlan::of(content, building), local)
    });
    let strewn = area.strewn_within(area.size.bounds());
    let dressed = strewn.filter_map(|(by, prop)| {
        let module = area.place_of(by)?;
        let index = picture.placed.get(module as usize)?.dressing?;
        let ground = area.heights.at_hand().height_at(prop.at);
        let along = TurnedBox::of_prop(content, prop, ground)?.entered_by(ray)?;
        Some((along, BuildingPart::Dressing(index)))
    });
    built
        .chain(dressed)
        .min_by(|(a, _), (b, _)| a.total_cmp(b))
        .map(|(_, part)| part)
}

/// A ray in a building's own metres: east, up from its foot, and south.
#[derive(Clone, Copy)]
struct LocalRay {
    from: DVec3,
    way: DVec3,
}

impl LocalRay {
    fn of(building: &LaidBuilding, foot: Meters, ray: WorldRay) -> LocalRay {
        turned(ray, building.at, building.yaw, foot)
    }

    fn at(&self, along: f64) -> DVec3 {
        self.from + self.way * along
    }

    /// How far along it meets the triangle of `corners`.
    fn meets(&self, corners: [Vec3; 3]) -> Option<f64> {
        let [a, b, c] = corners.map(|corner| corner.as_dvec3());
        let (ab, ac) = (b - a, c - a);
        let across = self.way.cross(ac);
        let slant = ab.dot(across);
        if slant.abs() < 1e-12 {
            return None;
        }
        let from = self.from - a;
        let u = from.dot(across) / slant;
        let up = from.cross(ab);
        let v = self.way.dot(up) / slant;
        let along = ac.dot(up) / slant;
        (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && along > 0.0).then_some(along)
    }

    /// How far along it goes through `opening`, its foot `up` high.
    fn passes(&self, opening: &WallOpening, up: f64) -> Option<f64> {
        let level = DVec2::new(self.way.x, self.way.z);
        let toward = level.dot(opening.outward);
        if toward.abs() < 1e-9 {
            return None;
        }
        let from = DVec2::new(self.from.x, self.from.z);
        let along = (opening.stands - from).dot(opening.outward) / toward;
        let at = self.at(along);
        let right = DVec2::new(-opening.outward.y, opening.outward.x);
        let on = DVec2::new(
            (DVec2::new(at.x, at.z) - opening.stands).dot(right),
            at.y - up,
        );
        (along > 0.0 && outline::holds(&opening.outline, on)).then_some(along)
    }
}

fn turned(ray: WorldRay, at: Pos<Meters>, yaw: Degrees, foot: Meters) -> LocalRay {
    let level = |x: f64, z: f64| super::building::local(at, yaw, Pos::new(x, z));
    let from = level(ray.origin.x, ray.origin.z);
    let ahead = ray.origin + ray.direction;
    let way = level(ahead.x, ahead.z) - from;
    LocalRay {
        from: DVec3::new(from.x, ray.origin.y - foot.0, from.y),
        way: DVec3::new(way.x, ray.direction.y, way.y),
    }
}

/// The part of the building of `plan` that `ray` meets first, and how far along.
fn met(plan: &BuildingPlan, ray: LocalRay) -> Option<(f64, BuildingPart)> {
    let storeys = 0..plan.storeys();
    let openings = storeys.clone().flat_map(|storey| {
        let level = plan.level(storey);
        plan.openings(storey)
            .into_iter()
            .filter_map(move |opening| {
                let along = ray.passes(&opening, level + opening.up)?;
                Some((along, set_in(plan, &opening)))
            })
    });
    let walls = storeys.filter_map(|index| {
        let (along, face) = nearest(&storey::built(plan, index), ray)?;
        Some((along, of_storey(plan, index, ray.at(along), face)))
    });
    let over = nearest(&roof::built(plan), ray)
        .map(|(along, face)| (along, of_roof(plan, plan.storeys(), face)));
    openings
        .chain(walls)
        .chain(over)
        .min_by(|(a, _), (b, _)| a.total_cmp(b))
}

/// What a ray meets of a model: in what material, and whether it stands upright.
struct MetFace {
    material: MaterialId,
    upright: bool,
}

fn nearest(model: &BuiltModel, ray: LocalRay) -> Option<(f64, MetFace)> {
    let faces = model.parts.iter().flat_map(|part| {
        part.indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter_map(move |corners| {
                let corners =
                    corners.map(|at| Vec3::from_array(part.vertices[at as usize].position));
                let along = ray.meets(corners)?;
                let [a, b, c] = corners;
                let face = MetFace {
                    material: part.material,
                    upright: (b - a).cross(c - a).normalize_or_zero().y.abs() < 0.1,
                };
                Some((along, face))
            })
    });
    faces.min_by(|(a, _), (b, _)| a.total_cmp(b))
}

fn set_in(plan: &BuildingPlan, opening: &WallOpening) -> BuildingPart {
    let windows = plan.def.windows.map(|windows| windows.prop);
    if opening.prop != plan.def.door && windows == Some(opening.prop) {
        BuildingPart::Windows
    } else {
        BuildingPart::Door
    }
}

/// What the face of a storey met `at` is part of. Its walls, what is within them and what covers a
/// lower wing beside it are one model, told apart by where they stand.
fn of_storey(plan: &BuildingPlan, storey: usize, at: DVec3, face: MetFace) -> BuildingPart {
    let level = DVec2::new(at.x, at.z);
    let shells = plan.shells(storey);
    let rings = shells.iter().flat_map(|shell| shell.rings());
    let edges = rings.flat_map(|ring| outline::edges(ring));
    let from_wall = edges
        .map(|(from, to)| outline::distance_to_edge(level, from, to))
        .fold(f64::MAX, f64::min);
    let in_wall = plan.wall(storey).thick.0 / 2.0 + BESIDE;
    let post = plan.def.posts.is_some_and(|posts| {
        let half = posts.thick.0 / 2.0 + BESIDE;
        let stands = |post: &DVec2| (*post - level).abs().max_element() <= half;
        plan.posts(storey).iter().any(stands)
    });
    if post {
        BuildingPart::Posts
    } else if from_wall <= in_wall {
        BuildingPart::Wall(wall_of(plan, storey))
    } else if !shells.iter().any(|shell| shell.holds(level)) {
        of_roof(plan, storey, face)
    } else if face.upright {
        BuildingPart::Inner
    } else {
        BuildingPart::Floor
    }
}

/// How far a wall's coping and frame, or a post's, may stand proud of it.
const BESIDE: f64 = 0.15;

/// What a face of the roof over the storey under `storey` is part of.
fn of_roof(plan: &BuildingPlan, storey: usize, face: MetFace) -> BuildingPart {
    let under = storey.saturating_sub(1);
    let gable = plan.roofing().gable;
    let stood = gable.or_else(|| plan.wall(under).built(plan.content));
    let of_wall = face.upright && stood.is_some_and(|wall| wall.faced.material == face.material);
    match gable {
        _ if !of_wall => BuildingPart::Roof,
        Some(_) => BuildingPart::Gable,
        None => BuildingPart::Wall(wall_of(plan, under)),
    }
}

fn wall_of(plan: &BuildingPlan, storey: usize) -> usize {
    storey.min(plan.def.walls.len().saturating_sub(1))
}

/// The box round something as it stands: what is built, or a prop.
#[derive(Clone, Copy, Debug)]
pub struct TurnedBox {
    at: Pos<Meters>,
    yaw: Degrees,
    foot: Meters,
    low: DVec3,
    high: DVec3,
}

impl TurnedBox {
    pub fn of_piece(piece: &BuiltPiece) -> TurnedBox {
        TurnedBox {
            at: piece.at,
            yaw: piece.yaw,
            foot: piece.foot,
            low: piece.shape.low.as_dvec3(),
            high: piece.shape.high.as_dvec3(),
        }
    }

    /// Round the model of `prop` standing on `ground`: none while the model isn't read.
    pub fn of_prop(content: &Content, prop: &PropPlacement, ground: Meters) -> Option<TurnedBox> {
        let bounds = prop.prop.get(content).info(content)?.bounds;
        let scale = f64::from(prop.scale);
        Some(TurnedBox {
            at: prop.at,
            yaw: prop.yaw,
            foot: ground + prop.rise,
            low: bounds.min.as_dvec3() * scale,
            high: bounds.max.as_dvec3() * scale,
        })
    }

    /// How far along `ray` it enters the box, if it does.
    pub fn entered_by(&self, ray: WorldRay) -> Option<f64> {
        let local = turned(ray, self.at, self.yaw, self.foot);
        let (mut enter, mut leave) = (0.0f64, f64::INFINITY);
        for axis in 0..3 {
            let (a, b) = (
                (self.low[axis] - local.from[axis]) / local.way[axis],
                (self.high[axis] - local.from[axis]) / local.way[axis],
            );
            enter = enter.max(a.min(b));
            leave = leave.min(a.max(b));
        }
        (enter <= leave).then_some(enter)
    }
}
