//! Groves and glades: how what grows on a ground lies thick in places and open between them,
//! by a field of noise over the ground. What grows there and what shows it from afar read the
//! same field, so a glade is open in the scenery, under the canopy and on the map alike.

use std::sync::OnceLock;

use noise::{NoiseFn, Perlin};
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
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Groves {
    /// How wide the groves are.
    pub across: Meters,
    /// How much of the ground lies open between them, from 0 to 1.
    pub open: f32,
    /// How much more of the ground it takes to thicken from a glade's edge to full growth.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub rim: f32,
    /// Changes where the groves and glades lie.
    #[schemars(extend("default" = 0))]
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
pub struct RankedNoise {
    octaves: [Perlin; OCTAVES],
    frequency: f64,
}

impl RankedNoise {
    pub fn new(seed: u64, across: Meters) -> RankedNoise {
        let seed = (seed ^ (seed >> 32)) as u32;
        RankedNoise::of(seed, 1.0 / across.0)
    }

    pub fn at(&self, at: Pos<Meters>) -> f64 {
        rank_of(self.value_unless(at, None).unwrap_or_default())
    }

    /// Its value at `at`, unless reading its finer octaves could no longer carry it past
    /// `bound`, a value it must lie past.
    fn value_unless(&self, at: Pos<Meters>, bound: Option<Bound>) -> Option<f64> {
        // Summed as the noise crate's `Fbm` sums its octaves, each a `Perlin` seeded one past the
        // last, so every value and every rank of it stays what the groves were laid out by.
        let mut point = [at.x * self.frequency, at.y * self.frequency];
        let mut result = 0.0;
        let mut attenuation = PERSISTENCE;
        for octave in &self.octaves {
            result += octave.get(point) * attenuation;
            attenuation *= PERSISTENCE;
            point = [point[0] * LACUNARITY, point[1] * LACUNARITY];
            // Each octave left adds at most its attenuation, a `Perlin` lying within -1 and 1.
            let left = attenuation * 2.0;
            let falls_short = match bound {
                Some(Bound::Over(least)) => (result + left) * SCALE + BOUND_MARGIN < least,
                Some(Bound::Under(most)) => (result - left) * SCALE - BOUND_MARGIN > most,
                None => false,
            };
            if falls_short {
                return None;
            }
        }
        Some(result * SCALE)
    }

    fn of(seed: u32, frequency: f64) -> RankedNoise {
        RankedNoise {
            octaves: std::array::from_fn(|octave| Perlin::new(seed.wrapping_add(octave as u32))),
            frequency,
        }
    }
}

/// A value the noise must lie past to be of use: over the first, or under the second.
#[derive(Clone, Copy, Debug)]
enum Bound {
    Over(f64),
    Under(f64),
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
    /// reading every field where one of them already leaves no more, nor all of a field where
    /// it certainly does.
    pub fn above(&self, at: Pos<Meters>, least: f64) -> Option<f64> {
        self.0.iter().try_fold(1.0, |thick, layer| {
            let thick = thick * layer.past(at, least / thick)?;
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
        self.of_rank(self.noise.at(at))
    }

    /// How much of the growth the layer leaves at `at`, unless it certainly leaves no more than
    /// `least`.
    fn past(&self, at: Pos<Meters>, least: f64) -> Option<f64> {
        let (open, rim) = (f64::from(self.groves.open), f64::from(self.groves.rim));
        let leaves = |least: f64| if rim > 0.0 { open + least * rim } else { open };
        let bound = if self.glades {
            ranked().over(leaves(1.0 - least)).map(Bound::Under)
        } else {
            ranked().under(leaves(least)).map(Bound::Over)
        };
        let value = self.noise.value_unless(at, bound)?;
        Some(self.of_rank(rank_of(value)))
    }

    fn of_rank(&self, rank: f64) -> f64 {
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

/// Where `value` of the noise ranks among all it takes, 0 its lowest to 1 its highest: what
/// turns the noise, which takes its middle values most, into shares of the ground.
fn rank_of(value: f64) -> f64 {
    let ranked = ranked();
    let span = ranked_span(value);
    let (from, to) = (ranked.starts[span], ranked.starts[span + 1]);
    let below = from + ranked.values[from..to].partition_point(|&below| below < value);
    below as f64 / ranked.values.len() as f64
}

fn ranked() -> &'static RankedValues {
    static RANKED: OnceLock<RankedValues> = OnceLock::new();
    RANKED.get_or_init(|| {
        let noise = RankedNoise::of(0, 1.0);
        let mut values: Vec<f64> = (0..RANKED_SIDE * RANKED_SIDE)
            .map(|at| {
                let (column, row) = (at % RANKED_SIDE, at / RANKED_SIDE);
                let at = Pos::new(
                    f64::from(column) * RANKED_STEP,
                    f64::from(row) * RANKED_STEP,
                );
                noise.value_unless(at, None).unwrap_or_default()
            })
            .collect();
        values.sort_by(f64::total_cmp);
        let starts = (0..=RANKED_SPANS)
            .map(|span| values.partition_point(|&value| ranked_span(value) < span))
            .collect();
        RankedValues { values, starts }
    })
}

/// The values the noise takes over a lattice of points, lowest first, and where among them
/// those of each span of values begin: a value is ranked among those of its own span, every
/// value of a lower span lying below it.
struct RankedValues {
    values: Vec<f64>,
    starts: Vec<usize>,
}

impl RankedValues {
    /// A value of the noise no value at or under ranks as high as `rank`, a couple of ranks
    /// short of it so no rounding in reckoning a rank crosses it: none where there is none.
    fn under(&self, rank: f64) -> Option<f64> {
        let below = (rank * self.values.len() as f64).floor() as i64 - 2;
        usize::try_from(below)
            .ok()
            .and_then(|below| self.values.get(below).copied())
    }

    /// A value of the noise no value over ranks as low as `rank`, a couple of ranks past it.
    fn over(&self, rank: f64) -> Option<f64> {
        let above = (rank * self.values.len() as f64).ceil() as i64 + 2;
        usize::try_from(above)
            .ok()
            .and_then(|above| self.values.get(above).copied())
    }
}

/// Which of the [`RANKED_SPANS`] equal spans of the values the noise takes `value` lies in: the
/// higher the value, never the lower the span.
fn ranked_span(value: f64) -> usize {
    ((value + 1.0) / 2.0 * RANKED_SPANS as f64).clamp(0.0, (RANKED_SPANS - 1) as f64) as usize
}

/// The noise's broad shapes, with half as strong a finer layer twice to break their outlines,
/// each `LACUNARITY` times finer than the last, their sum told within -1 and 1 by `SCALE`.
const OCTAVES: usize = 3;
const PERSISTENCE: f64 = 0.5;
const LACUNARITY: f64 = core::f64::consts::PI * 2.0 / 3.0;
const SCALE: f64 =
    1.0 / (PERSISTENCE + PERSISTENCE * PERSISTENCE + PERSISTENCE * PERSISTENCE * PERSISTENCE);
/// How far past a bound a sum of octaves is judged to fall, past what its rounding moves it.
const BOUND_MARGIN: f64 = 1e-9;

/// The lattice of points the noise is ranked from.
const RANKED_SIDE: u32 = 96;
const RANKED_STEP: f64 = 0.37;

/// How many spans the ranked values are found by: enough that a span holds a handful.
const RANKED_SPANS: usize = 2048;
