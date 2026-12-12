//! What a body stands on over the ground: a deck laid over it, a floor on posts or a flight of
//! steps walked however the ground and the liquid lie under it, or a liquid walked on as ground
//! is. A place has one such surface: where a deck lies, it is what is stood on, whatever lies
//! under it.

use std::sync::Arc;

use bevy::math::{DVec2, DVec3};

use super::{Heightfield, LiquidSurface, WalkedLiquids};
use crate::core::geometry::inside_outline;
use crate::core::math::{Pos, Rect};
use crate::core::units::Meters;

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

/// What stands over a ground for bodies to stand on.
#[derive(Clone, Debug, Default)]
pub struct StoodOn {
    decks: Arc<[(Rect<Meters>, Deck)]>,
    liquids: Option<WalkedLiquids>,
}

impl StoodOn {
    pub fn of(decks: Vec<Deck>, liquids: Option<WalkedLiquids>) -> StoodOn {
        StoodOn {
            decks: decks
                .into_iter()
                .map(|deck| (Rect::from_points(deck.outline.iter().copied()), deck))
                .collect(),
            liquids,
        }
    }

    /// How high what a body stands on at `at` lies: a deck where one lies there, else the
    /// surface of a liquid walked on where one stands over the ground, else the ground.
    pub fn stood_at(
        &self,
        heights: &Heightfield,
        surface: &LiquidSurface,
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
        heights: &Heightfield,
        surface: &LiquidSurface,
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
