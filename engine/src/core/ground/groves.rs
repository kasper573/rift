//! Groves and glades: how what grows on a ground lies thick in places and open between them,
//! by a field of noise over the ground. What grows there and what shows it from afar read the
//! same field, so a glade is open in the scenery, under the canopy and on the map alike.

use std::sync::OnceLock;

use noise::{Fbm, MultiFractal, NoiseFn, Perlin};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::serial;
use crate::core::math::Pos;
use crate::core::units::Meters;

/// How a ground's growth lies in groves and glades: thick in groves about `across` wide and open
/// between them over `open` of the ground, thickening from nothing at a glade's edge to all of
/// it across a further `rim` of the ground, all of it laid out from `seed`.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Groves {
    pub across: Meters,
    pub open: f32,
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub rim: f32,
    #[serde(default, skip_serializing_if = "serial::is_zero_u64")]
    pub seed: u64,
}

/// How thick the growth of a ground's groves lies at each place, or how open its glades.
#[derive(Clone, Debug)]
pub struct GroveField {
    noise: RankedNoise,
    groves: Groves,
    glades: bool,
}

/// Noise over the ground in shapes about `across` wide, told at each place as its rank among
/// all the values it takes, 0 its lowest to 1 its highest: noise takes its middle values most,
/// and its rank takes every share of the ground alike, so a share of the ground can be cut out
/// of it.
#[derive(Clone, Debug)]
pub struct RankedNoise(Fbm<Perlin>);

impl RankedNoise {
    pub fn new(seed: u64, across: Meters) -> RankedNoise {
        let seed = (seed ^ (seed >> 32)) as u32;
        RankedNoise(noise_of(seed).set_frequency(1.0 / across.0))
    }

    pub fn at(&self, at: Pos<Meters>) -> f64 {
        rank_of(self.0.get([at.x, at.y]))
    }
}

impl PartialEq for GroveField {
    fn eq(&self, other: &GroveField) -> bool {
        self.groves == other.groves && self.glades == other.glades
    }
}

impl GroveField {
    /// How thick the growth lies: none over the glades, all of it past their rims.
    pub fn thick(groves: Groves) -> GroveField {
        GroveField::of(groves, false)
    }

    /// How open the ground lies: all of it over the glades, none past their rims.
    pub fn open(groves: Groves) -> GroveField {
        GroveField::of(groves, true)
    }

    /// How much of the growth stands at `at`, 0 none to 1 all of it.
    pub fn at(&self, at: Pos<Meters>) -> f64 {
        let rank = self.noise.at(at);
        let (open, rim) = (f64::from(self.groves.open), f64::from(self.groves.rim));
        let thick = if rim > 0.0 {
            ((rank - open) / rim).clamp(0.0, 1.0)
        } else {
            f64::from(u8::from(rank >= open))
        };
        if self.glades { 1.0 - thick } else { thick }
    }

    /// How much of the growth stands over all the ground, on average.
    pub fn mean(&self) -> f64 {
        let (open, rim) = (f64::from(self.groves.open), f64::from(self.groves.rim));
        let thick = (1.0 - open - rim / 2.0).clamp(0.0, 1.0);
        if self.glades { 1.0 - thick } else { thick }
    }

    fn of(groves: Groves, glades: bool) -> GroveField {
        GroveField {
            noise: RankedNoise::new(groves.seed, groves.across),
            groves,
            glades,
        }
    }
}

fn noise_of(seed: u32) -> Fbm<Perlin> {
    Fbm::<Perlin>::new(seed)
        .set_octaves(OCTAVES)
        .set_persistence(PERSISTENCE)
}

/// Where `value` of the noise ranks among all it takes, 0 its lowest to 1 its highest: what
/// turns the noise, which takes its middle values most, into shares of the ground.
fn rank_of(value: f64) -> f64 {
    static RANKED: OnceLock<Vec<f64>> = OnceLock::new();
    let ranked = RANKED.get_or_init(|| {
        let noise = noise_of(0);
        let mut values: Vec<f64> = (0..RANKED_SIDE * RANKED_SIDE)
            .map(|at| {
                let (column, row) = (at % RANKED_SIDE, at / RANKED_SIDE);
                noise.get([
                    f64::from(column) * RANKED_STEP,
                    f64::from(row) * RANKED_STEP,
                ])
            })
            .collect();
        values.sort_by(f64::total_cmp);
        values
    });
    ranked.partition_point(|&below| below < value) as f64 / ranked.len() as f64
}

/// The noise's broad shapes, with half as strong a finer layer twice to break their outlines.
const OCTAVES: usize = 3;
const PERSISTENCE: f64 = 0.5;

/// The lattice of points the noise is ranked from.
const RANKED_SIDE: u32 = 96;
const RANKED_STEP: f64 = 0.37;
