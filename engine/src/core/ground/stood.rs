//! What a body stands on over the ground: a deck laid over it, a floor on posts or a flight of
//! steps walked however the ground and the liquid lie under it, or a liquid walked on as ground
//! is. On the ground's own storey a place has one such surface: where a deck lies, it is what is
//! stood on, whatever lies under it. Over that lie the floors of the storeys above, each stood
//! on by the bodies of its storey alone, and the climbs that lead from one storey to another.

use std::sync::Arc;

use bevy::math::{DVec2, DVec3};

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

/// A floor laid a storey or more over the ground: what a body of its storey stands on inside
/// `outline`, `height` high, but for the `wells` left open in it over what climbs up through it.
#[derive(Clone, Debug, PartialEq)]
pub struct UpperFloor {
    pub storey: Storey,
    pub outline: Vec<Pos<Meters>>,
    pub height: Meters,
    pub wells: Vec<Vec<Pos<Meters>>>,
    /// The building whose roof or storeys above lie over it, by its place among the buildings
    /// of its area: none for a floor open to the sky.
    pub under: Option<u32>,
}

impl UpperFloor {
    /// Whether the floor lies at `at`: inside its outline and over none of its wells.
    pub fn holds(&self, at: Pos<Meters>) -> bool {
        inside_outline(&self.outline, at) && !self.wells.iter().any(|well| inside_outline(well, at))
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

/// What stands over a ground for bodies to stand on.
#[derive(Clone, Debug, Default)]
pub struct StoodOn {
    decks: Arc<[(Rect<Meters>, Deck)]>,
    liquids: Option<WalkedLiquids>,
    floors: Arc<[(Rect<Meters>, UpperFloor)]>,
    climbs: Arc<[(Rect<Meters>, ClimbLine)]>,
}

impl StoodOn {
    pub fn of(decks: Vec<Deck>, liquids: Option<WalkedLiquids>) -> StoodOn {
        StoodOn {
            decks: decks
                .into_iter()
                .map(|deck| (Rect::from_points(deck.outline.iter().copied()), deck))
                .collect(),
            liquids,
            floors: Arc::default(),
            climbs: Arc::default(),
        }
    }

    /// The same, with `floors` laid over the ground on the storeys above it and `climbs`
    /// leading between the storeys.
    pub fn with_storeys(self, floors: Vec<UpperFloor>, climbs: Vec<ClimbLine>) -> StoodOn {
        StoodOn {
            floors: floors
                .into_iter()
                .map(|floor| (Rect::from_points(floor.outline.iter().copied()), floor))
                .collect(),
            climbs: climbs
                .into_iter()
                .map(|climb| {
                    let reach = climb.half_width.0 + ON_A_CLIMB;
                    (
                        Rect::from_points([climb.foot.at, climb.top.at]).inflate(reach, reach),
                        climb,
                    )
                })
                .collect(),
            ..self
        }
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
        let climbed = self
            .climbs
            .iter()
            .filter(|(bounds, climb)| {
                (climb.foot.storey == storey || climb.top.storey == storey) && bounds.contains(at)
            })
            .find_map(|(_, climb)| climb.rise_at(at));
        if let Some(height) = climbed {
            return height;
        }
        if storey.is_ground() {
            return self.stood_at(heights, surface, at);
        }
        self.floors
            .iter()
            .filter(|(bounds, floor)| {
                floor.storey <= storey && bounds.contains(at) && inside_outline(&floor.outline, at)
            })
            .max_by_key(|(_, floor)| floor.storey)
            .map_or_else(
                || self.stood_at(heights, surface, at),
                |(_, floor)| floor.height,
            )
    }

    /// The floor of `storey` lying at `at`, with its place among the floors.
    pub fn floor_at(&self, at: Pos<Meters>, storey: Storey) -> Option<(usize, &UpperFloor)> {
        self.floors
            .iter()
            .enumerate()
            .find(|(_, (bounds, floor))| {
                floor.storey == storey && bounds.contains(at) && floor.holds(at)
            })
            .map(|(index, (_, floor))| (index, floor))
    }

    /// The floor of `storey` whose outline `at` lies in, over a well of its or not.
    pub fn floor_round(&self, at: Pos<Meters>, storey: Storey) -> Option<&UpperFloor> {
        self.floors
            .iter()
            .find(|(bounds, floor)| {
                floor.storey == storey && bounds.contains(at) && inside_outline(&floor.outline, at)
            })
            .map(|(_, floor)| floor)
    }

    /// Every floor of the storeys above the ground reaching into `rect`.
    pub fn floors_within(&self, rect: Rect<Meters>) -> impl Iterator<Item = &UpperFloor> {
        self.floors
            .iter()
            .filter(move |(bounds, _)| bounds.intersects(&rect))
            .map(|(_, floor)| floor)
    }

    /// Every floor of the storeys above the ground reaching into `rect`, with its place among
    /// the floors.
    pub fn floors_among(&self, rect: Rect<Meters>) -> impl Iterator<Item = (usize, &UpperFloor)> {
        self.floors
            .iter()
            .enumerate()
            .filter(move |(_, (bounds, _))| bounds.intersects(&rect))
            .map(|(index, (_, floor))| (index, floor))
    }

    pub fn floors(&self) -> impl Iterator<Item = &UpperFloor> {
        self.floors.iter().map(|(_, floor)| floor)
    }

    pub fn climbs(&self) -> impl Iterator<Item = &ClimbLine> {
        self.climbs.iter().map(|(_, climb)| climb)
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
        self.floors
            .iter()
            .filter(|(_, floor)| shown(floor))
            .filter_map(|(_, floor)| {
                Some((floor.met_along(origin, direction, span)?, floor.storey))
            })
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
            Some((_, deck)) => deck.height_at(at),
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

    /// The deck lying at `at` with its place among the decks: of those that overlap, the
    /// highest.
    pub fn deck_at(&self, at: Pos<Meters>) -> Option<(usize, &Deck)> {
        self.decks
            .iter()
            .enumerate()
            .filter(|(_, (bounds, deck))| bounds.contains(at) && inside_outline(&deck.outline, at))
            .map(|(index, (_, deck))| (index, deck))
            .max_by(|(_, a), (_, b)| a.height_at(at).0.total_cmp(&b.height_at(at).0))
    }

    /// Every deck reaching into `rect`, with its place among the decks.
    pub fn decks_within(&self, rect: Rect<Meters>) -> impl Iterator<Item = (usize, &Deck)> {
        self.decks
            .iter()
            .enumerate()
            .filter(move |(_, (bounds, _))| bounds.intersects(&rect))
            .map(|(index, (_, deck))| (index, deck))
    }

    /// The ground under every deck, floor and climb laid here and not in `before`, or there and not
    /// here.
    pub fn changes_from(&self, before: &StoodOn) -> Vec<Rect<Meters>> {
        fn gone<T: PartialEq>(
            from: &[(Rect<Meters>, T)],
            to: &[(Rect<Meters>, T)],
        ) -> Vec<Rect<Meters>> {
            (from.iter())
                .filter(|laid| !to.contains(laid))
                .map(|(bounds, _)| *bounds)
                .collect()
        }
        let mut changed = gone(&self.decks, &before.decks);
        changed.extend(gone(&before.decks, &self.decks));
        changed.extend(gone(&self.floors, &before.floors));
        changed.extend(gone(&before.floors, &self.floors));
        changed.extend(gone(&self.climbs, &before.climbs));
        changed.extend(gone(&before.climbs, &self.climbs));
        changed
    }

    /// Every climb reaching into `rect`.
    pub fn climbs_within(&self, rect: Rect<Meters>) -> impl Iterator<Item = &ClimbLine> {
        self.climbs
            .iter()
            .filter(move |(bounds, _)| bounds.intersects(&rect))
            .map(|(_, climb)| climb)
    }

    pub fn decks(&self) -> impl Iterator<Item = &Deck> {
        self.decks.iter().map(|(_, deck)| deck)
    }

    /// Whether a liquid walked on as ground is lies anywhere.
    pub fn walks_liquid(&self) -> bool {
        self.liquids.is_some()
    }

    /// How far along the ray from `origin` it first comes down onto a deck, between `from` and
    /// `to` along it.
    pub fn deck_under(&self, origin: DVec3, direction: DVec3, span: (f64, f64)) -> Option<f64> {
        self.decks
            .iter()
            .filter_map(|(_, deck)| deck.met_along(origin, direction, span))
            .min_by(f64::total_cmp)
    }
}
