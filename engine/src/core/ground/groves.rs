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

/// How thick the growth of a ground's groves lies at each place, or how open its glades; or
/// how thick what grows by several such fields at once lies, which is thick only where all of
/// them are.
#[derive(Clone, Debug, PartialEq)]
pub struct GroveField(Vec<GroveLayer>);

#[derive(Clone, Debug)]
struct GroveLayer {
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

impl PartialEq for GroveLayer {
    fn eq(&self, other: &GroveLayer) -> bool {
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

    /// What grows by this field and by `other` at once: thick only where both are.
    pub fn within(mut self, other: GroveField) -> GroveField {
        self.0.extend(other.0);
        self
    }

    /// How much of the growth stands at `at`, 0 none to 1 all of it.
    pub fn at(&self, at: Pos<Meters>) -> f64 {
        self.0.iter().map(|layer| layer.at(at)).product()
    }

    /// How much of the growth stands at `at`, where more than `least` of it does: told without
    /// reading every field where one of them already leaves no more.
    pub fn above(&self, at: Pos<Meters>, least: f64) -> Option<f64> {
        self.0.iter().try_fold(1.0, |thick, layer| {
            let thick = thick * layer.at(at);
            (thick > least).then_some(thick)
        })
    }

    /// How much of the growth stands over a stretch of ground `across` wide round `at`: what
    /// stands at `at` for a stretch its shapes are far wider than, and toward what stands over
    /// all the ground as the stretch grows to the shapes' width, past which it holds groves and
    /// glades alike.
    pub fn over(&self, at: Pos<Meters>, across: Meters) -> f64 {
        self.0
            .iter()
            .map(|layer| {
                let spans = (across.0 / layer.groves.across.0).clamp(0.0, 1.0);
                if spans >= 1.0 {
                    return layer.mean();
                }
                layer.at(at) * (1.0 - spans) + layer.mean() * spans
            })
            .product()
    }

    /// How much of the growth stands over all the ground, on average, its fields taken to lie
    /// each where it will.
    pub fn mean(&self) -> f64 {
        self.0.iter().map(GroveLayer::mean).product()
    }

    fn of(groves: Groves, glades: bool) -> GroveField {
        GroveField(vec![GroveLayer {
            noise: RankedNoise::new(groves.seed, groves.across),
            groves,
            glades,
        }])
    }
}

impl GroveLayer {
    fn at(&self, at: Pos<Meters>) -> f64 {
        let rank = self.noise.at(at);
        let (open, rim) = (f64::from(self.groves.open), f64::from(self.groves.rim));
        let thick = if rim > 0.0 {
            ((rank - open) / rim).clamp(0.0, 1.0)
        } else {
            f64::from(u8::from(rank >= open))
        };
        if self.glades { 1.0 - thick } else { thick }
    }

    fn mean(&self) -> f64 {
        let (open, rim) = (f64::from(self.groves.open), f64::from(self.groves.rim));
        let thick = (1.0 - open - rim / 2.0).clamp(0.0, 1.0);
        if self.glades { 1.0 - thick } else { thick }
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
    static RANKED: OnceLock<RankedValues> = OnceLock::new();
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
        let starts = (0..=RANKED_SPANS)
            .map(|span| values.partition_point(|&value| ranked_span(value) < span))
            .collect();
        RankedValues { values, starts }
    });
    let span = ranked_span(value);
    let (from, to) = (ranked.starts[span], ranked.starts[span + 1]);
    let below = from + ranked.values[from..to].partition_point(|&below| below < value);
    below as f64 / ranked.values.len() as f64
}

/// The values the noise takes over a lattice of points, lowest first, and where among them
/// those of each span of values begin: a value is ranked among those of its own span, every
/// value of a lower span lying below it.
struct RankedValues {
    values: Vec<f64>,
    starts: Vec<usize>,
}

/// Which of the [`RANKED_SPANS`] equal spans of the values the noise takes `value` lies in: the
/// higher the value, never the lower the span.
fn ranked_span(value: f64) -> usize {
    ((value + 1.0) / 2.0 * RANKED_SPANS as f64).clamp(0.0, (RANKED_SPANS - 1) as f64) as usize
}

/// The noise's broad shapes, with half as strong a finer layer twice to break their outlines.
const OCTAVES: usize = 3;
const PERSISTENCE: f64 = 0.5;

/// The lattice of points the noise is ranked from.
const RANKED_SIDE: u32 = 96;
const RANKED_STEP: f64 = 0.37;

/// How many spans the ranked values are found by: enough that a span holds a handful.
const RANKED_SPANS: usize = 2048;
