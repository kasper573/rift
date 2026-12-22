//! Where a prop stands: its foot on the ground under its middle, on the liquid's surface over it
//! for a prop afloat, or, for one that snaps to the ground, on the ground under it or on a prop placed there,
//! as a warp's shine lies on a floor laid over the ground, and along it where it slopes. Under each
//! point of its model, a foot inside another model rises out onto the face it leaves it through,
//! and a foot inside nothing is let down onto the highest face looking up under it, never under the
//! ground. The prop then lies along the plane closest to where its points rest, lifted until none
//! of them rests over it, its shape as it is.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy::math::{DAffine3, DMat2, DQuat, DVec2, DVec3};
use bevy::prelude::*;

use crate::core::content::Content;
use crate::core::content::gltf::ModelTop;
use crate::core::content::media::GltfInfos;
use crate::core::ground::{Heightfield, LiquidSurface, StoodOn};
use crate::core::math::{Pos, Rect};
use crate::core::render::WorldPlace;
use crate::core::spatial::SpatialIndex;
use crate::core::units::Meters;
use crate::systems::area::prop::{PropDef, PropId, PropPlacement, PropStance};

/// What the props of an area that snap to the ground rest on besides the ground: the props placed
/// there that don't snap, filed by the ground each covers, and the model of every prop that snaps;
/// and which props stand afloat.
pub struct SnapSurfaces {
    snapping: HashMap<PropId, Arc<ModelTop>>,
    afloat: HashSet<PropId>,
    floors: Vec<Floor>,
    index: SpatialIndex,
    /// The decks laid over the area's ground, which a prop standing on one stands on.
    decks: StoodOn,
}

impl SnapSurfaces {
    /// What snapping props rest on among `placed`, the props standing in an area.
    pub fn of<'a>(
        content: &Content,
        placed: impl IntoIterator<Item = &'a PropPlacement>,
        decks: StoodOn,
    ) -> SnapSurfaces {
        let models = content.built::<GltfInfos>();
        let afloat = content
            .table::<PropDef>()
            .iter()
            .filter(|(_, def)| def.stands == PropStance::Afloat)
            .map(|(id, _)| id)
            .collect();
        let snapping = content
            .table::<PropDef>()
            .iter()
            .filter(|(_, def)| def.stands == PropStance::Snap)
            .filter_map(|(id, def)| {
                let model = models.0.get(def.model.as_str())?;
                Some((id, model.top.clone()))
            })
            .collect::<HashMap<_, _>>();
        let floors: Vec<Floor> = placed
            .into_iter()
            .filter(|placed| !snapping.contains_key(&placed.prop))
            .filter_map(|placed| {
                let model = models.0.get(placed.prop.get(content).model.as_str())?;
                Some(Floor {
                    placed: placed.clone(),
                    top: model.top.clone(),
                    low: model.bounds.min.xz(),
                    high: model.bounds.max.xz(),
                })
            })
            .collect();
        let mut index = SpatialIndex::new(Meters(FILED_CELL));
        index.refile(floors.iter().map(Floor::ground));
        SnapSurfaces {
            snapping,
            afloat,
            floors,
            index,
            decks,
        }
    }

    /// How `placed` stands on the ground of `heights` under the liquid of `liquid`: its foot `rise`
    /// above the ground under its middle, or above the liquid's surface there for a prop afloat;
    /// one that snaps rests on what lies under its model.
    pub fn stand(
        &self,
        (heights, liquid): (&Heightfield, &LiquidSurface),
        placed: &PropPlacement,
    ) -> WorldPlace {
        let laid = self.laid((heights, liquid), placed);
        let flat = stood(placed, laid);
        let Some(top) = self.snapping.get(&placed.prop) else {
            return flat;
        };
        let standing = standing(placed, laid);
        let rests: Vec<DVec3> = top
            .covered()
            .map(|local| {
                let ground = standing
                    .transform_point3(DVec3::new(f64::from(local.x), 0.0, f64::from(local.y)))
                    .xz();
                let rest = self.rest_at((heights, liquid), ground, laid.0);
                DVec3::new(ground.x - placed.at.x, rest, ground.y - placed.at.y)
            })
            .collect();
        let Some(slope) = slope_of(&rests) else {
            return flat;
        };
        let foot = rests
            .iter()
            .map(|rest| rest.y - slope.dot(rest.xz()))
            .fold(f64::MIN, f64::max);
        let up = Vec3::new(-slope.x as f32, 1.0, -slope.y as f32).normalize();
        WorldPlace {
            foot: Meters(foot),
            rotation: Quat::from_rotation_arc(Vec3::Y, up) * flat.rotation,
            ..flat
        }
    }

    /// How `placed` stands on the ground of `heights` under the liquid of `liquid`, both read no
    /// finer than `spacing`, as a view from far off shows it: its foot `rise` above the ground
    /// under its middle, or above the liquid's surface there for a prop afloat, whether it snaps
    /// or not, so standing it there makes no finer tile of either.
    pub fn stand_from_afar(
        &self,
        (heights, liquid): (&Heightfield, &LiquidSurface),
        placed: &PropPlacement,
        spacing: Meters,
    ) -> WorldPlace {
        let under = match self.decks.deck_at(placed.at) {
            Some((_, deck)) => deck.height_at(placed.at),
            None => heights.height_at_spacing(placed.at, spacing),
        };
        let base = if self.afloat.contains(&placed.prop) {
            liquid
                .surface_over_spacing(heights, placed.at, spacing)
                .unwrap_or(under)
        } else {
            under
        };
        stood(placed, base + placed.rise)
    }

    /// Where a foot standing at `foot` over the ground point `ground` rests: out of every model it
    /// lies inside, one after another, as out of a floor laid on another; else on the highest face
    /// looking up under it; and never under the ground.
    fn rest_at(
        &self,
        (heights, liquid): (&Heightfield, &LiquidSurface),
        ground: DVec2,
        foot: f64,
    ) -> f64 {
        let under = self.under(heights, Pos::new(ground.x, ground.y)).0;
        let models: Vec<Vec<StoodFace>> = self
            .index
            .within(Rect::new(Pos::new(ground.x, ground.y), Default::default()))
            .map(|index| &self.floors[index])
            .map(|floor| floor.faces_over(self.laid((heights, liquid), &floor.placed), ground))
            .collect();
        let mut rest = foot.max(under);
        let mut risen = foot < under;
        while let Some(out) = models
            .iter()
            .filter_map(|faces| way_out(faces, rest))
            .reduce(f64::max)
        {
            rest = out;
            risen = true;
        }
        if risen {
            return rest;
        }
        models
            .iter()
            .flatten()
            .filter(|face| face.looks_up && face.height <= foot + LEVEL)
            .map(|face| face.height)
            .fold(under, f64::max)
    }

    /// Where `placed`'s foot stands before it snaps: `rise` above the ground under its middle, or
    /// above the liquid's surface there for a prop afloat.
    fn laid(
        &self,
        (heights, liquid): (&Heightfield, &LiquidSurface),
        placed: &PropPlacement,
    ) -> Meters {
        let under = self.under(heights, placed.at);
        let base = if self.afloat.contains(&placed.prop) {
            liquid.surface_over(heights, placed.at).unwrap_or(under)
        } else {
            under
        };
        base + placed.rise
    }

    /// How high what a prop standing at `at` stands on lies: a deck laid there, or the ground.
    fn under(&self, heights: &Heightfield, at: Pos<Meters>) -> Meters {
        match self.decks.deck_at(at) {
            Some((_, deck)) => deck.height_at(at),
            None => heights.height_at(at),
        }
    }
}

/// Where a face of a prop's model crosses a line straight up through the prop as it stands in
/// the area: how high over the area's ground level, and whether the face looks up.
struct StoodFace {
    height: f64,
    looks_up: bool,
}

/// Where a foot at `at` comes out of the model whose faces cross the line up through it at `faces`,
/// lowest first: counted up from below the model, the line goes in through each face looking down
/// and out through each looking up, never further out than outside, which an open face (a roof
/// with no underside) would take it. A foot inside comes out where the count is back outside;
/// none where it lies outside.
fn way_out(faces: &[StoodFace], at: f64) -> Option<f64> {
    let mut depth = 0usize;
    for face in faces {
        let over = face.height > at + LEVEL;
        if over && depth == 0 {
            return None;
        }
        depth = if face.looks_up {
            depth.saturating_sub(1)
        } else {
            depth + 1
        };
        if over && depth == 0 {
            return Some(face.height);
        }
    }
    None
}

/// How near a face lies to a foot to count as level with it, in metres: as near as a model's own
/// rounding puts a face meant to lie at its foot.
const LEVEL: f64 = 0.001;

/// How steeply the plane lying closest to `rests` rises east and south, their heights over where
/// they lie off the prop's middle; none for no rests, and flat for rests that lie along a line.
fn slope_of(rests: &[DVec3]) -> Option<DVec2> {
    if rests.is_empty() {
        return None;
    }
    let count = rests.len() as f64;
    let middle = rests.iter().copied().sum::<DVec3>() / count;
    let (mut across, mut rise) = (DMat2::ZERO, DVec2::ZERO);
    for rest in rests {
        let off = rest.xz() - middle.xz();
        across += DMat2::from_cols(off * off.x, off * off.y);
        rise += off * (rest.y - middle.y);
    }
    if across.determinant().abs() <= f64::EPSILON {
        return Some(DVec2::ZERO);
    }
    Some(across.inverse() * rise)
}

/// The ground a filed floor's cells span each way, in metres.
const FILED_CELL: f64 = 8.0;

/// A prop placed in an area that something snapping may rest on: where it stands, its model seen
/// from above, and the corners of the ground its model covers, in the model's own metres.
struct Floor {
    placed: PropPlacement,
    top: Arc<ModelTop>,
    low: Vec2,
    high: Vec2,
}

impl Floor {
    fn ground(&self) -> Rect<Meters> {
        let standing = standing(&self.placed, Meters(0.0));
        let corners = [
            DVec3::new(f64::from(self.low.x), 0.0, f64::from(self.low.y)),
            DVec3::new(f64::from(self.high.x), 0.0, f64::from(self.low.y)),
            DVec3::new(f64::from(self.low.x), 0.0, f64::from(self.high.y)),
            DVec3::new(f64::from(self.high.x), 0.0, f64::from(self.high.y)),
        ]
        .map(|corner| standing.transform_point3(corner).xz());
        Rect::from_points(corners.into_iter().map(|at| Pos::new(at.x, at.y)))
    }

    /// Where the model's faces cross the line straight up through the ground point `ground`,
    /// lowest first, as the prop stands with its foot at `foot`.
    fn faces_over(&self, foot: Meters, ground: DVec2) -> Vec<StoodFace> {
        let standing = standing(&self.placed, foot);
        let local = standing
            .inverse()
            .transform_point3(DVec3::new(ground.x, 0.0, ground.y))
            .xz();
        self.top
            .faces_over(local.as_vec2())
            .iter()
            .map(|face| StoodFace {
                height: standing
                    .transform_point3(DVec3::new(local.x, f64::from(face.height), local.y))
                    .y,
                looks_up: face.looks_up,
            })
            .collect()
    }
}

/// Where `placed` stands with its foot at `foot`, in the world's own metres.
fn standing(placed: &PropPlacement, foot: Meters) -> DAffine3 {
    DAffine3::from_scale_rotation_translation(
        DVec3::splat(f64::from(placed.scale)),
        DQuat::from_rotation_y(-f64::from(placed.yaw.radians().0)),
        DVec3::new(placed.at.x, foot.0, placed.at.y),
    )
}

/// How `placed` stands with its foot at `foot`.
fn stood(placed: &PropPlacement, foot: Meters) -> WorldPlace {
    WorldPlace {
        at: placed.at,
        foot,
        rotation: Quat::from_rotation_y(-placed.yaw.radians().0),
        scale: Vec3::splat(placed.scale),
    }
}
