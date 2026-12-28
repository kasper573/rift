//! Where a prop stands: its foot on the ground under its middle, on the liquid's surface over it
//! for a prop afloat, or, for one that snaps to the ground, on the ground under it or on a prop placed there,
//! as a warp's shine lies on a floor laid over the ground, and along it where it slopes. Under each
//! point of its model, a foot inside another model rises out onto the face it leaves it through,
//! and a foot inside nothing is let down onto the highest face looking up under it, never under the
//! ground. The prop then lies along the plane closest to where its points rest, lifted until none
//! of them rests over it, its shape as it is.

use std::sync::Arc;

use bevy::math::{DAffine3, DMat2, DQuat, DVec2, DVec3};
use bevy::prelude::*;

use crate::core::content::Content;
use crate::core::content::gltf::ModelTop;
use crate::core::ground::{HeightReads, LiquidReads, StoodOn};
use crate::core::math::{Pos, Rect};
use crate::core::parts::PartSet;
use crate::core::render::WorldPlace;
use crate::core::render::world::lids::{StoodFace, StoodModel};
use crate::core::units::Meters;
use crate::systems::area::laid_scene::AreaModules;
use crate::systems::area::laid_things::StoodUpon;
use crate::systems::area::prop::{PropId, PropPlacement, PropStance};

/// What the props of an area rest on besides its ground: the decks laid over it and, for those that
/// snap, the props placed there that don't.
#[derive(Clone, Copy)]
pub struct SnapSurfaces<'a> {
    content: &'a Content,
    decks: &'a StoodOn,
    parts: &'a PartSet<AreaModules>,
}

impl<'a> SnapSurfaces<'a> {
    pub(super) fn of(parts: &'a PartSet<AreaModules>) -> SnapSurfaces<'a> {
        SnapSurfaces {
            content: parts.content(),
            decks: parts.field::<StoodUpon>().on(),
            parts,
        }
    }

    /// The same for props that go by the ids of `content`, such as one in hand that nothing places yet.
    pub fn for_props_of(self, content: &'a Content) -> SnapSurfaces<'a> {
        SnapSurfaces { content, ..self }
    }

    /// How `placed` stands on the ground of `heights` under the liquid of `liquid`: its foot `rise`
    /// above the ground under its middle, or above the liquid's surface there for a prop afloat;
    /// one that snaps rests on what lies under its model.
    pub fn stand(
        self,
        (heights, liquid): (HeightReads<'_>, LiquidReads<'_>),
        placed: &PropPlacement,
    ) -> WorldPlace {
        let ground = StoodGround {
            heights,
            liquid,
            decks: self.decks,
        };
        ground.stand(self.content, placed, |within| self.floors(within))
    }

    /// Whether a prop of `prop` snaps to what lies under it, which nothing else then rests on.
    pub fn snaps(self, prop: PropId) -> bool {
        let prop = prop.try_get(self.content);
        prop.is_some_and(|prop| prop.snapping(self.content).is_some())
    }

    /// The props reaching over `stretch` that a snapping prop may rest on, as they stand on the
    /// ground of `heights` under the liquid of `liquid`.
    pub fn floors_over(
        self,
        (heights, liquid): (HeightReads<'_>, LiquidReads<'_>),
        stretch: Rect<Meters>,
    ) -> Vec<StoodModel> {
        let ground = StoodGround {
            heights,
            liquid,
            decks: self.decks,
        };
        let floors = self.floors(stretch).into_iter();
        floors.map(|floor| ground.floor(floor)).collect()
    }

    /// The ground under every prop something snapping may rest on whose own foot stands in
    /// `stretch`.
    pub fn standing_on(self, stretch: Rect<Meters>) -> impl Iterator<Item = Rect<Meters>> {
        let floors = self.floors(stretch).into_iter();
        floors
            .filter(move |floor| stretch.contains(floor.placed.at))
            .map(RestedOn::ground)
    }

    /// How `placed` stands on the ground of `heights` under the liquid of `liquid`, both read no
    /// finer than `spacing`, as a view from far off shows it: its foot `rise` above the ground
    /// under its middle, or above the liquid's surface there for a prop afloat, whether it snaps
    /// or not, so standing it there makes no finer tile of either.
    pub fn stand_from_afar(
        self,
        (heights, liquid): (HeightReads<'_>, LiquidReads<'_>),
        placed: &PropPlacement,
        spacing: Meters,
    ) -> WorldPlace {
        let under = match self.decks.deck_at(placed.at) {
            Some(deck) => deck.height_at(placed.at),
            None => heights.height_at_spacing(placed.at, spacing),
        };
        let base = if is_afloat(self.content, placed) {
            liquid
                .surface_over_spacing(heights, placed.at, spacing)
                .unwrap_or(under)
        } else {
            under
        };
        stood(placed, base + placed.rise)
    }

    fn floors(self, within: Rect<Meters>) -> Vec<&'a RestedOn> {
        let floors = self.parts.near::<RestedOn>(within).into_iter();
        floors.map(|(_, floor)| floor).collect()
    }
}

/// The ground an area's props stand on as it is read, with the decks laid over it.
#[derive(Clone, Copy)]
pub(super) struct StoodGround<'g> {
    pub heights: HeightReads<'g>,
    pub liquid: LiquidReads<'g>,
    pub decks: &'g StoodOn,
}

impl StoodGround<'_> {
    /// How `placed`, a prop of `content`, stands: [`SnapSurfaces::stand`], with `floors` handing the props
    /// something snapping may rest on over a stretch.
    pub fn stand<'f>(
        self,
        content: &Content,
        placed: &PropPlacement,
        floors: impl FnOnce(Rect<Meters>) -> Vec<&'f RestedOn>,
    ) -> WorldPlace {
        let laid = self.laid(placed, is_afloat(content, placed));
        let flat = stood(placed, laid);
        let snapping = placed.prop.try_get(content);
        let Some(top) = snapping.and_then(|prop| prop.snapping(content)) else {
            return flat;
        };
        let standing = standing(placed, laid);
        let under = StoodModel::new(standing, top.clone()).ground();
        let floors = floors(under).into_iter();
        let floors: Vec<StoodModel> = floors.map(|floor| self.floor(floor)).collect();
        let rests: Vec<DVec3> = top
            .covered()
            .map(|local| {
                let ground = standing
                    .transform_point3(DVec3::new(f64::from(local.x), 0.0, f64::from(local.y)))
                    .xz();
                let rest = self.rest_at(&floors, ground, laid.0);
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

    fn floor(self, floor: &RestedOn) -> StoodModel {
        floor.stood(self.laid(&floor.placed, floor.afloat))
    }

    /// Where a foot standing at `foot` over the ground point `ground` rests: out of every model it
    /// lies inside, one after another, as out of a floor laid on another; else on the highest face
    /// looking up under it; and never under the ground.
    fn rest_at(self, floors: &[StoodModel], ground: DVec2, foot: f64) -> f64 {
        let under = self.under(Pos::new(ground.x, ground.y)).0;
        let floors = floors.iter();
        let models: Vec<Vec<StoodFace>> = floors
            .map(|floor| floor.faces_over(DVec3::new(ground.x, 0.0, ground.y)))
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
    fn laid(self, placed: &PropPlacement, afloat: bool) -> Meters {
        let under = self.under(placed.at);
        let base = if afloat {
            let surface = self.liquid.surface_over(self.heights, placed.at);
            surface.unwrap_or(under)
        } else {
            under
        };
        base + placed.rise
    }

    /// How high what a prop standing at `at` stands on lies: a deck laid there, or the ground.
    fn under(self, at: Pos<Meters>) -> Meters {
        match self.decks.deck_at(at) {
            Some(deck) => deck.height_at(at),
            None => self.heights.height_at(at),
        }
    }
}

fn is_afloat(content: &Content, placed: &PropPlacement) -> bool {
    let prop = placed.prop.try_get(content);
    prop.is_some_and(|prop| prop.stands == PropStance::Afloat)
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

/// A prop placed in an area that something snapping may rest on: where it stands and its model seen
/// from above.
#[derive(Debug, PartialEq)]
pub(super) struct RestedOn {
    pub placed: PropPlacement,
    afloat: bool,
    top: SharedTop,
}

#[derive(Clone, Debug)]
struct SharedTop(Arc<ModelTop>);

// A model's top is all its triangles, and nearly always the very same one.
impl PartialEq for SharedTop {
    fn eq(&self, other: &SharedTop) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl RestedOn {
    /// `placed` as something to rest on: nothing where it snaps itself, or has no model.
    pub fn of(content: &Content, placed: &PropPlacement) -> Option<RestedOn> {
        let prop = placed.prop.get(content);
        let model = prop.info(content)?;
        (prop.stands != PropStance::Snap).then(|| RestedOn {
            placed: placed.clone(),
            afloat: prop.stands == PropStance::Afloat,
            top: SharedTop(model.top.clone()),
        })
    }

    pub fn ground(&self) -> Rect<Meters> {
        self.stood(Meters(0.0)).ground()
    }

    /// The prop's model as it stands with its foot at `foot`.
    fn stood(&self, foot: Meters) -> StoodModel {
        StoodModel::new(standing(&self.placed, foot), self.top.0.clone())
    }
}

/// The ground that decides how high `placed` stands: under its whole model for one that snaps, and
/// under its middle for another.
pub(super) fn rests_within(content: &Content, placed: &PropPlacement) -> Rect<Meters> {
    match placed.prop.get(content).snapping(content) {
        Some(top) => StoodModel::new(standing(placed, Meters(0.0)), top).ground(),
        None => Rect::new(placed.at, Default::default()),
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
