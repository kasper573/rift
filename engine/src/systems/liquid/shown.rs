//! The liquids lying on the ground on view, as the client reads them to show what happens on
//! them: how each ripples and what the rain does on it, and which lies where.

use bevy::prelude::*;

use crate::core::content::Content;
use crate::core::ground::LiquidMap;
use crate::core::math::Pos;
use crate::core::units::Meters;
use crate::systems::area::Area;
use crate::systems::liquid::{RainOn, Ripples};

/// How each liquid lying on the ground on view ripples and takes the rain, by its index in the
/// ground's liquid map, and which lies where.
#[derive(Resource, Clone, Default)]
pub struct ShownLiquids {
    map: LiquidMap,
    /// How each ripples, as thick as it is: none for a liquid that lies smooth.
    ripples: Vec<Option<Ripples>>,
    rain: Vec<RainOn>,
}

impl ShownLiquids {
    pub fn of(content: &Content, area: &Area) -> ShownLiquids {
        let liquids = || area.liquids.iter().map(|liquid| liquid.get(content));
        ShownLiquids {
            map: area.liquid_map.clone(),
            ripples: liquids()
                .map(|liquid| Some(liquid.ripples?.thickened(liquid.viscosity)))
                .collect(),
            rain: liquids().map(|liquid| liquid.rain).collect(),
        }
    }

    pub(super) fn any_ripples(&self) -> bool {
        self.ripples.iter().any(Option::is_some)
    }

    pub(super) fn ripples(&self) -> &[Option<Ripples>] {
        &self.ripples
    }

    /// What the rain does on each, by its index in the map.
    pub(super) fn rain(&self) -> &[RainOn] {
        &self.rain
    }

    /// Which of the liquids the map names at `at`.
    pub(super) fn lying(&self, at: Pos<Meters>) -> u8 {
        self.map.at_hand().at(at)
    }

    /// Whether every place asked about so far was told as its map has it.
    pub(super) fn told(&self) -> bool {
        !self.map.missed_any()
    }

    /// Which of the liquids that ripple the map names at `at`.
    pub(super) fn rippling(&self, at: Pos<Meters>) -> Option<u8> {
        let lying = self.lying(at);
        self.ripples
            .get(usize::from(lying))
            .is_some_and(Option::is_some)
            .then_some(lying)
    }

    pub(super) fn ripples_at(&self, at: Pos<Meters>) -> Option<&Ripples> {
        self.ripples.get(usize::from(self.rippling(at)?))?.as_ref()
    }

    pub(super) fn rain_on(&self, at: Pos<Meters>) -> Option<RainOn> {
        self.rain.get(usize::from(self.lying(at))).copied()
    }
}
