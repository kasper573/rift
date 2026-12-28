//! What a body stands on over the ground: a deck laid over it, a floor on posts or a flight of
//! steps walked however the ground and the liquid lie under it, or a liquid walked on as ground
//! is. On the ground's own storey a place has one such surface: where a deck lies, it is what is
//! stood on, whatever lies under it. Over that lie the floors of the storeys above, each stood
//! on by the bodies of its storey alone, and the climbs that lead from one storey to another.

use std::sync::Arc;

use bevy::math::{DVec2, DVec3};
use bevy_ecs::prelude::Component;

use super::{HeightReads, LiquidReads, WalkedLiquids};
use crate::core::geometry::inside_outline;
use crate::core::math::{Offset, Pos, Rect};
use crate::core::units::{MeterPos, Meters, Storey};

/// A deck laid over the ground: what is stood on inside `outline`, `height` high, or rising
/// from that as its `ramp` tells.
#[derive(Clone, Debug, PartialEq)]
pub struct Deck {
    pub outline: Vec<Pos<Meters>>,
    pub height: Meters,
    pub ramp: Option<DeckRamp>,
}

/// How a deck rises: from its height at `foot` evenly to `rise` higher at `top`, level across.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeckRamp {
    pub foot: Pos<Meters>,
    pub top: Pos<Meters>,
    pub rise: Meters,
}

impl Deck {
    /// A deck lying level.
    pub fn level(outline: Vec<Pos<Meters>>, height: Meters) -> Deck {
        Deck {
            outline,
            height,
            ramp: None,
        }
    }

    /// How high the deck lies at `at`.
    pub fn height_at(&self, at: Pos<Meters>) -> Meters {
        let Some(ramp) = self.ramp else {
            return self.height;
        };
        let (base, slope) = ramp.plane(self.height.0);
        Meters(base + slope.dot(DVec2::new(at.x, at.y)))
    }

    /// The ground it lies over.
    pub fn covers(&self) -> Rect<Meters> {
        Rect::from_points(self.outline.iter().copied())
    }

    /// How far along the ray from `origin` it comes down onto the deck, between `from` and `to`
    /// along it.
    fn met_along(&self, origin: DVec3, direction: DVec3, (from, to): (f64, f64)) -> Option<f64> {
        let (base, slope) = match self.ramp {
            Some(ramp) => ramp.plane(self.height.0),
            None => (self.height.0, DVec2::ZERO),
        };
        // The deck's height over the ray less the ray's own, which falls to nothing where the
        // two meet.
        let over = base + slope.dot(DVec2::new(origin.x, origin.z)) - origin.y;
        let closing = direction.y - slope.dot(DVec2::new(direction.x, direction.z));
        if closing >= 0.0 {
            return None;
        }
        let along = over / closing;
        let met = origin + direction * along;
        ((from..=to).contains(&along) && inside_outline(&self.outline, Pos::new(met.x, met.z)))
            .then_some(along)
    }
}

impl DeckRamp {
    /// The plane a deck `height` high at the ramp's foot lies in: its height where east and
    /// south are nothing, and how much it gains a metre east and south.
    fn plane(&self, height: f64) -> (f64, DVec2) {
        let run = DVec2::new(self.top.x - self.foot.x, self.top.y - self.foot.y);
        let slope = run * (self.rise.0 / run.length_squared().max(f64::EPSILON));
        (
            height - slope.dot(DVec2::new(self.foot.x, self.foot.y)),
            slope,
        )
    }
}

/// What a building of an area goes by for as long as it stands, whatever else is built or taken down
/// round it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BuildingKey(pub u64);

/// The part of a building something is or stands in: one of its storeys, or its roof, which goes by
/// the storey over its highest.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HousedIn {
    pub building: BuildingKey,
    pub storey: Storey,
}

impl HousedIn {
    pub fn on(building: BuildingKey, storey: Storey) -> HousedIn {
        HousedIn { building, storey }
    }

    /// Whether a view whose viewer stands in the part `inside` lifts it off: a part of the same
    /// building, over the viewer's storey.
    pub fn lifted_from(self, inside: Option<HousedIn>) -> bool {
        inside.is_some_and(|inside| self.building == inside.building && self.storey > inside.storey)
    }
}

/// A floor laid a storey or more over the ground: what a body of its storey stands on inside
/// `outline`, `height` high, but for the `wells` left open in it over what climbs up through it.
#[derive(Clone, Debug, PartialEq)]
pub struct UpperFloor {
    pub storey: Storey,
    pub outline: Vec<Pos<Meters>>,
    pub height: Meters,
    pub wells: Vec<Vec<Pos<Meters>>>,
    /// The building whose roof or storeys above lie over it: none for a floor open to the sky.
    pub under: Option<BuildingKey>,
}

impl UpperFloor {
    /// The ground its outline lies over.
    pub fn covers(&self) -> Rect<Meters> {
        Rect::from_points(self.outline.iter().copied())
    }

    /// Whether `at` lies inside its outline, over a well of its or not.
    pub fn lies_round(&self, at: Pos<Meters>) -> bool {
        self.covers().contains(at) && inside_outline(&self.outline, at)
    }

    /// Whether the floor lies at `at`: inside its outline and over none of its wells.
    pub fn holds(&self, at: Pos<Meters>) -> bool {
        self.lies_round(at) && !self.wells.iter().any(|well| inside_outline(well, at))
    }

    /// How far along the ray from `origin` it comes down onto the floor, between `from` and
    /// `to` along it.
    fn met_along(&self, origin: DVec3, direction: DVec3, (from, to): (f64, f64)) -> Option<f64> {
        if direction.y >= 0.0 {
            return None;
        }
        let along = (self.height.0 - origin.y) / direction.y;
        let met = origin + direction * along;
        ((from..=to).contains(&along) && self.holds(Pos::new(met.x, met.z))).then_some(along)
    }
}

/// One end of a climb: where a body stands to take it, on which storey and how high.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClimbEnd {
    pub at: Pos<Meters>,
    pub storey: Storey,
    pub height: Meters,
}

/// A climb as a body goes up it: straight from where it stands at its `foot` to where it stands
/// at its `top`, `half_width` to each side. For `lead` at each end it goes over the floor of that
/// end's storey, and between them up the climb's rise, which rises evenly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClimbLine {
    pub foot: ClimbEnd,
    pub top: ClimbEnd,
    pub lead: Meters,
    pub half_width: Meters,
}

impl ClimbLine {
    /// The ground a body on it stands over.
    pub fn covers(&self) -> Rect<Meters> {
        let reach = self.half_width.0 + ON_A_CLIMB;
        Rect::from_points([self.foot.at, self.top.at]).inflate(reach, reach)
    }

    /// How far the climb runs over the ground.
    pub fn run(&self) -> Meters {
        self.foot.at.distance(self.top.at)
    }

    /// How far a body goes up its rise, from where it leaves the floor at its foot to where
    /// it steps onto the one at its top.
    pub fn climbed(&self) -> Meters {
        Meters(self.rising().hypot(self.top.height.0 - self.foot.height.0))
    }

    /// The share of its pace over the ground a body going up or down the climb makes at `at`:
    /// less the steeper its rise, and all of it on its level ends.
    pub fn ground_share(&self, at: Pos<Meters>) -> f64 {
        if !self.rising_at(at) {
            return 1.0;
        }
        self.rising() / self.climbed().0
    }

    /// How high a body going up the climb stands at `at`, where that is on its rise: none on
    /// its level ends, which lie on the floors of their storeys, and none off it.
    pub fn rise_at(&self, at: Pos<Meters>) -> Option<Meters> {
        let run = self.run().0;
        if run <= 0.0 {
            return None;
        }
        let way = (self.top.at - self.foot.at) / run;
        let off = at - self.foot.at;
        let (along, across) = (off.dot(way), off.cross(way).abs());
        if across > self.half_width.0 || !self.rises_at(along) {
            return None;
        }
        let share = (along - self.lead.0) / self.rising();
        Some(Meters(
            self.foot.height.0 + (self.top.height.0 - self.foot.height.0) * share.clamp(0.0, 1.0),
        ))
    }

    /// How far from its foot toward its top `at` lies, as a share of the way, where `at` lies
    /// on the line a body goes up the climb by and not merely within its width.
    pub fn share_at(&self, at: Pos<Meters>) -> Option<f64> {
        let run = self.run().0;
        if run <= 0.0 {
            return None;
        }
        let way = (self.top.at - self.foot.at) / run;
        let off = at - self.foot.at;
        let along = off.dot(way);
        (off.cross(way).abs() <= ON_A_CLIMB && (0.0..=run).contains(&along)).then_some(along / run)
    }

    /// The storey a body on the climb at `at` is on: its top's once it is up the rise, its
    /// foot's until then.
    pub fn storey_at(&self, at: Pos<Meters>) -> Storey {
        if self.along(at) < self.run().0 - self.lead.0 {
            self.foot.storey
        } else {
            self.top.storey
        }
    }

    /// The ground its rise stands over: what nobody of the storey of its foot walks through,
    /// and what the floor it comes up through stands open over.
    pub fn rise(&self) -> Vec<Pos<Meters>> {
        let way = (self.top.at - self.foot.at) / self.run().0.max(f64::EPSILON);
        let across = Offset::new(-way.y, way.x) * self.half_width.0;
        let (from, to) = (
            self.foot.at + way * self.lead.0,
            self.top.at - way * self.lead.0,
        );
        vec![from + across, to + across, to - across, from - across]
    }

    /// The ground it takes as it is walked: from where one stands at its foot to where one
    /// stands at its top, as wide as it is.
    pub fn taken(&self) -> Vec<Pos<Meters>> {
        let way = (self.top.at - self.foot.at) / self.run().0.max(f64::EPSILON);
        let across = Offset::new(-way.y, way.x) * self.half_width.0;
        let (from, to) = (self.foot.at, self.top.at);
        vec![from + across, to + across, to - across, from - across]
    }

    /// Whether the climb rises at the point of it nearest `at`, rather than lying level.
    pub fn rising_at(&self, at: Pos<Meters>) -> bool {
        self.rises_at(self.along(at))
    }

    /// How far from its foot the point of the climb nearest `at` lies, over the ground.
    pub fn along(&self, at: Pos<Meters>) -> f64 {
        let run = self.run().0;
        if run <= 0.0 {
            return 0.0;
        }
        (at - self.foot.at).dot(self.top.at - self.foot.at) / run
    }

    /// How far its rise runs over the ground.
    pub fn rising(&self) -> f64 {
        (self.run().0 - 2.0 * self.lead.0).max(0.0)
    }

    /// Whether the climb rises `along` it from its foot, rather than lying level.
    fn rises_at(&self, along: f64) -> bool {
        self.rising() > 0.0 && along >= self.lead.0 && along < self.run().0 - self.lead.0
    }
}

/// How far off the line of a climb a body going up it may stand.
const ON_A_CLIMB: f64 = 0.01;

/// What is laid over a ground for bodies to stand on, found by the ground it covers: each asked for
/// where it is wanted, in the order it is laid, and some a little outside that may come with it.
pub trait OverGround: Send + Sync {
    fn decks(&self, within: Rect<Meters>) -> Vec<&Deck>;

    /// The floors of the storeys above the ground.
    fn floors(&self, within: Rect<Meters>) -> Vec<&UpperFloor>;

    fn climbs(&self, within: Rect<Meters>) -> Vec<&ClimbLine>;
}

/// The decks laid over a ground, and nothing over its storey.
struct Decks(Vec<Deck>);

impl OverGround for Decks {
    fn decks(&self, _: Rect<Meters>) -> Vec<&Deck> {
        self.0.iter().collect()
    }

    fn floors(&self, _: Rect<Meters>) -> Vec<&UpperFloor> {
        Vec::new()
    }

    fn climbs(&self, _: Rect<Meters>) -> Vec<&ClimbLine> {
        Vec::new()
    }
}

/// What stands over a ground for bodies to stand on.
#[derive(Clone)]
pub struct StoodOn {
    laid: Arc<dyn OverGround>,
    liquids: Option<WalkedLiquids>,
}

impl Default for StoodOn {
    fn default() -> StoodOn {
        StoodOn::of(Vec::new(), None)
    }
}

impl StoodOn {
    pub fn of(decks: Vec<Deck>, liquids: Option<WalkedLiquids>) -> StoodOn {
        StoodOn::over(Arc::new(Decks(decks)), liquids)
    }

    /// What `laid` lays over the ground, beside the liquids walked on as ground is.
    pub fn over(laid: Arc<dyn OverGround>, liquids: Option<WalkedLiquids>) -> StoodOn {
        StoodOn { laid, liquids }
    }

    /// How high what a body on `storey` stands on at `at` lies: the rise of a climb that leads
    /// from or to its storey where it is on one, which nobody stands on but by going up or down
    /// the climb, else the floor of its storey, and on the ground's storey what
    /// [`StoodOn::stood_at`] tells. Where its storey has no floor, the highest floor under it,
    /// down to the ground.
    pub fn height_on(
        &self,
        heights: HeightReads<'_>,
        surface: LiquidReads<'_>,
        at: Pos<Meters>,
        storey: Storey,
    ) -> Meters {
        let climbed = (self.laid.climbs(spot(at)).into_iter())
            .filter(|climb| climb.foot.storey == storey || climb.top.storey == storey)
            .filter(|climb| climb.covers().contains(at))
            .find_map(|climb| climb.rise_at(at));
        if let Some(height) = climbed {
            return height;
        }
        if storey.is_ground() {
            return self.stood_at(heights, surface, at);
        }
        (self.laid.floors(spot(at)).into_iter())
            .filter(|floor| floor.storey <= storey && floor.lies_round(at))
            .max_by_key(|floor| floor.storey)
            .map_or_else(|| self.stood_at(heights, surface, at), |floor| floor.height)
    }

    /// The floor of `storey` lying at `at`.
    pub fn floor_at(&self, at: Pos<Meters>, storey: Storey) -> Option<&UpperFloor> {
        let mut floors = self.laid.floors(spot(at)).into_iter();
        floors.find(|floor| floor.storey == storey && floor.holds(at))
    }

    /// The floor of `storey` whose outline `at` lies in, over a well of its or not.
    pub fn floor_round(&self, at: Pos<Meters>, storey: Storey) -> Option<&UpperFloor> {
        let mut floors = self.laid.floors(spot(at)).into_iter();
        floors.find(|floor| floor.storey == storey && floor.lies_round(at))
    }

    /// Every floor of the storeys above the ground reaching into `rect`.
    pub fn floors_within(&self, rect: Rect<Meters>) -> impl Iterator<Item = &UpperFloor> {
        let floors = self.laid.floors(rect).into_iter();
        floors.filter(move |floor| floor.covers().intersects(&rect))
    }

    /// How far along the ray from `origin` it first comes down onto a floor of a storey above
    /// the ground that `shown` tells is in the picture, between `from` and `to` along it, and
    /// the storey of that floor.
    pub fn floor_under(
        &self,
        origin: DVec3,
        direction: DVec3,
        span: (f64, f64),
        shown: impl Fn(&UpperFloor) -> bool,
    ) -> Option<(f64, Storey)> {
        (self
            .laid
            .floors(under_ray(origin, direction, span))
            .into_iter())
        .filter(|floor| shown(floor))
        .filter_map(|floor| Some((floor.met_along(origin, direction, span)?, floor.storey)))
        .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// How high what a body stands on at `at` lies: a deck where one lies there, else the
    /// surface of a liquid walked on where one stands over the ground, else the ground.
    pub fn stood_at(
        &self,
        heights: HeightReads<'_>,
        surface: LiquidReads<'_>,
        at: Pos<Meters>,
    ) -> Meters {
        match self.deck_at(at) {
            Some(deck) => deck.height_at(at),
            None => self.under_decks(heights, surface, at),
        }
    }

    /// How high what a body would stand on at `at` lies were no deck laid there.
    pub fn under_decks(
        &self,
        heights: HeightReads<'_>,
        surface: LiquidReads<'_>,
        at: Pos<Meters>,
    ) -> Meters {
        WalkedLiquids::stood_at(self.liquids.as_ref(), heights, surface, at)
    }

    /// The deck lying at `at`: of those that overlap, the highest.
    pub fn deck_at(&self, at: Pos<Meters>) -> Option<&Deck> {
        (self.laid.decks(spot(at)).into_iter())
            .filter(|deck| deck.covers().contains(at) && inside_outline(&deck.outline, at))
            .max_by(|a, b| a.height_at(at).0.total_cmp(&b.height_at(at).0))
    }

    /// Every deck reaching into `rect`.
    pub fn decks_within(&self, rect: Rect<Meters>) -> impl Iterator<Item = &Deck> {
        let decks = self.laid.decks(rect).into_iter();
        decks.filter(move |deck| deck.covers().intersects(&rect))
    }

    /// Every climb reaching into `rect`.
    pub fn climbs_within(&self, rect: Rect<Meters>) -> impl Iterator<Item = &ClimbLine> {
        let climbs = self.laid.climbs(rect).into_iter();
        climbs.filter(move |climb| climb.covers().intersects(&rect))
    }

    /// Whether a liquid walked on as ground is lies anywhere.
    pub fn walks_liquid(&self) -> bool {
        self.liquids.is_some()
    }

    /// How far along the ray from `origin` it first comes down onto a deck, between `from` and
    /// `to` along it.
    pub fn deck_under(&self, origin: DVec3, direction: DVec3, span: (f64, f64)) -> Option<f64> {
        (self
            .laid
            .decks(under_ray(origin, direction, span))
            .into_iter())
        .filter_map(|deck| deck.met_along(origin, direction, span))
        .min_by(f64::total_cmp)
    }
}

fn spot(at: Pos<Meters>) -> Rect<Meters> {
    Rect::from_points([at])
}

/// The ground under the ray from `origin`, between `from` and `to` along it.
fn under_ray(origin: DVec3, direction: DVec3, (from, to): (f64, f64)) -> Rect<Meters> {
    let ends = [from, to].map(|along| origin + direction * along);
    Rect::from_points(ends.map(|end| Pos::new(end.x, end.z)))
}
