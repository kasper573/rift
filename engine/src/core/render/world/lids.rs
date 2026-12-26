//! What lies low over the ground, for what the ground grows not to stand up through it: the
//! models standing there, seen from above, the walls and houses standing on it, and the decks and
//! climbs laid over it. A floor laid on a meadow has no grass coming up between its boards, nor has
//! a stone, a rug or a step, while grass stands right up to a trunk, among leaves, and as thickly as
//! ever in the shade of what hangs higher than it reaches.

use std::ops::Range;
use std::sync::Arc;

use bevy::math::{DAffine3, DVec2, DVec3};
use bevy::prelude::*;

use crate::core::content::gltf::ModelTop;
use crate::core::geometry::inside_outline;
use crate::core::ground::{ClimbLine, Deck, StoodOn};
use crate::core::math::{Pos, Rect};
use crate::core::render::WorldPlace;
use crate::core::spatial::SpatialIndex;
use crate::core::units::Meters;

/// A model as it stands in the world, seen from above.
#[derive(Clone, Debug)]
pub struct StoodModel {
    stands: DAffine3,
    into_model: DAffine3,
    top: Arc<ModelTop>,
}

/// Where a face of a model crosses a line straight up through it as it stands in the world: how
/// high over the area's ground level, and whether the face looks up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StoodFace {
    pub height: f64,
    pub looks_up: bool,
}

impl StoodModel {
    /// The model whose top is `top`, brought into the world by `stands`.
    pub fn new(stands: DAffine3, top: Arc<ModelTop>) -> StoodModel {
        StoodModel {
            stands,
            into_model: stands.inverse(),
            top,
        }
    }

    pub fn placed(place: &WorldPlace, top: Arc<ModelTop>) -> StoodModel {
        let stands = DAffine3::from_scale_rotation_translation(
            place.scale.as_dvec3(),
            place.rotation.as_dquat(),
            DVec3::new(place.at.x, place.foot.0, place.at.y),
        );
        StoodModel::new(stands, top)
    }

    /// The ground it stands over.
    pub fn ground(&self) -> Rect<Meters> {
        let (low, high) = self.top.extent();
        let corners = [
            low,
            Vec2::new(high.x, low.y),
            high,
            Vec2::new(low.x, high.y),
        ]
        .map(|corner| {
            let corner = DVec3::new(f64::from(corner.x), 0.0, f64::from(corner.y));
            self.stands.transform_point3(corner)
        });
        Rect::from_points(corners.into_iter().map(|at| Pos::new(at.x, at.z)))
    }

    /// Where its faces cross the line straight up through `point`, lowest first.
    pub fn faces_over(&self, point: DVec3) -> Vec<StoodFace> {
        let local = self.into_model.transform_point3(point).xz();
        let faces = self.top.faces_over(local).into_iter();
        let stood = faces.map(|face| StoodFace {
            height: (self.stands)
                .transform_point3(DVec3::new(local.x, face.height, local.y))
                .y,
            looks_up: face.looks_up,
        });
        stood.collect()
    }

    /// Whether the triangle `card` goes through any of its faces that isn't cut out.
    fn crossed_by(&self, card: [DVec3; 3]) -> bool {
        (self.top).crossed_by(card.map(|corner| self.into_model.transform_point3(corner)))
    }
}

/// An upright card growing out of the ground at `foot`, its foot reaching `half` to either side: a
/// blade, which comes to a point `tall` over it, or a sheet, as wide there as at its foot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UprightCard {
    pub foot: DVec3,
    pub half: DVec2,
    pub tall: f64,
    pub shape: CardShape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardShape {
    Blade,
    Sheet,
}

impl UprightCard {
    /// The triangles it is made of, from as far under the ground as what lies on it may be sunk.
    fn triangles(&self) -> impl Iterator<Item = [DVec3; 3]> {
        let half = DVec3::new(self.half.x, 0.0, self.half.y);
        let (foot, top) = (
            self.foot - DVec3::Y * SUNK,
            self.foot + DVec3::Y * self.tall,
        );
        let (first, second) = match self.shape {
            CardShape::Blade => ([foot - half, foot + half, top], None),
            CardShape::Sheet => (
                [foot - half, foot + half, top + half],
                Some([foot - half, top + half, top - half]),
            ),
        };
        [first].into_iter().chain(second)
    }

    /// Whether it goes up through something as high over the area's ground level as `height` tells
    /// over each ground point it lies over.
    fn goes_through(&self, height: impl Fn(Pos<Meters>) -> Option<Meters>) -> bool {
        self.stands_over(|at| height(at).is_some_and(|height| self.span().contains(&height.0)))
    }

    /// Whether `there` holds of a ground point its foot stands over: its middle or either end.
    fn stands_over(&self, there: impl Fn(Pos<Meters>) -> bool) -> bool {
        [-1.0, 0.0, 1.0].into_iter().any(|side| {
            let at = self.foot.xz() + self.half * side;
            there(Pos::new(at.x, at.y))
        })
    }

    /// How low and how high it reaches.
    fn span(&self) -> Range<f64> {
        self.foot.y - SUNK..self.foot.y + self.tall
    }
}

/// Something solid standing in the world, as a wall or a house does: from `low` to `high` over the
/// area's ground level, on the ground an odd number of `rings` go round, the outline of it and that
/// of each yard it leaves open.
#[derive(Clone, Debug, PartialEq)]
pub struct StoodMass {
    pub rings: Vec<Vec<Pos<Meters>>>,
    pub low: Meters,
    pub high: Meters,
}

impl StoodMass {
    /// The ground it stands over.
    pub fn ground(&self) -> Rect<Meters> {
        Rect::from_points(self.rings.iter().flatten().copied())
    }

    fn holds(&self, at: Pos<Meters>) -> bool {
        (self.rings.iter())
            .filter(|ring| inside_outline(ring, at))
            .count()
            % 2
            == 1
    }
}

/// How far under the ground a surface meant to lie on it may lie, in metres: what is stood on
/// ground that isn't quite level has a corner that deep in it.
const SUNK: f64 = 0.02;

/// What lies over the ground of a stretch of an area.
pub struct GroundLids {
    models: Vec<StoodModel>,
    filed: SpatialIndex,
    masses: Vec<StoodMass>,
    filed_masses: SpatialIndex,
    stood_on: StoodOn,
}

impl GroundLids {
    /// `models` and `masses` standing over the ground, and the decks and climbs of `stood_on` laid
    /// over it.
    pub fn of(models: Vec<StoodModel>, masses: Vec<StoodMass>, stood_on: StoodOn) -> GroundLids {
        let mut filed = SpatialIndex::new(FILED_CELL);
        filed.refile(models.iter().map(StoodModel::ground));
        let mut filed_masses = SpatialIndex::new(FILED_CELL);
        filed_masses.refile(masses.iter().map(StoodMass::ground));
        GroundLids {
            models,
            filed,
            masses,
            filed_masses,
            stood_on,
        }
    }

    /// Those lying over some of `stretch`.
    pub fn over(&self, stretch: Rect<Meters>) -> LidsOver<'_> {
        LidsOver {
            models: (self.filed.within(stretch))
                .map(|index| &self.models[index])
                .collect(),
            masses: (self.filed_masses.within(stretch))
                .map(|index| &self.masses[index])
                .collect(),
            decks: (self.stood_on.decks_within(stretch))
                .map(|(_, deck)| deck)
                .collect(),
            climbs: self.stood_on.climbs_within(stretch).collect(),
        }
    }
}

/// The ground a filed model's cells span each way.
const FILED_CELL: Meters = Meters(8.0);

/// What lies over a stretch of ground.
pub struct LidsOver<'a> {
    models: Vec<&'a StoodModel>,
    masses: Vec<&'a StoodMass>,
    decks: Vec<&'a Deck>,
    climbs: Vec<&'a ClimbLine>,
}

impl LidsOver<'_> {
    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
            && self.masses.is_empty()
            && self.decks.is_empty()
            && self.climbs.is_empty()
    }

    /// Whether `card` would stand up through something lying over the ground, or in something solid
    /// standing on it.
    pub fn pierced_by(&self, card: &UprightCard) -> bool {
        let span = card.span();
        let deck = |deck: &&Deck| {
            card.goes_through(|at| inside_outline(&deck.outline, at).then(|| deck.height_at(at)))
        };
        let mass = |mass: &&StoodMass| {
            mass.low.0 < span.end
                && mass.high.0 >= span.start
                && card.stands_over(|at| mass.holds(at))
        };
        (self.decks.iter()).any(deck)
            || (self.climbs.iter()).any(|climb| card.goes_through(|at| climb.rise_at(at)))
            || (self.masses.iter()).any(mass)
            || (self.models.iter())
                .any(|model| card.triangles().any(|triangle| model.crossed_by(triangle)))
    }
}
