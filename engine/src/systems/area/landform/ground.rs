//! Which terrain lies on each sample of the land: the first of the land's rules that holds for the
//! sample's warmth, wetness, height, slope and water, each measure frayed as weather and soil fray
//! the borders between grounds.

use noise::{Fbm, MultiFractal, NoiseFn, Perlin};
use rayon::prelude::*;

use super::water::{Waters, Which};
use super::wonder::Raised;
use super::{Field, GroundRule, Kept, LandDef, Spot, distances_through};
use crate::core::math::{Rng, Within, smoothstep};
use crate::core::units::Celsius;

/// What lies on a sample of the land: the terrain of one of the land's rules, by its place among
/// them, the ice its frozen water turned to, or a terrain of the area's own that the ground it
/// keeps is painted with, by its place among the area's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Laid {
    Rule(usize),
    Ice,
    Kept(u8),
}

/// What lies on a sample of the land, the share of a downpour that falls on it: as much as the
/// air there carries damp, the sea's, the climate's and its wonders', not what drains through it;
/// and how warm the air over it lies at height zero.
#[derive(Clone, Copy, Debug)]
pub(super) struct Lying {
    pub laid: Laid,
    pub rain: f32,
    pub warmth: Celsius,
}

/// What lies on each sample of `heights`, the climates `wonders` carry lying round them. Dry land
/// within the land's blend of the ground `kept` lies under the terrain that ground is painted with
/// where it ends, less of it the further out, in patches the blend across: painted ground would
/// else end on the ruled line its tiles end on, wherever the land's own rules lay another terrain.
pub(super) fn lay(
    heights: &Field,
    waters: &Waters,
    land: &LandDef,
    wonders: &Raised,
    lapse: f64,
    kept: &Kept,
) -> Vec<Lying> {
    let climate = &land.climate;
    let base = land.sea.map_or(0.0, |sea| sea.level.0);
    let under_water = |at: usize| {
        waters
            .at(at)
            .is_some_and(|(surface, _)| surface > heights.values[at])
    };
    let off_sea = land.sea.map(|_| {
        let shadow = climate.shadow.map(|shadow| shadow.0);
        distances_through(
            heights.columns,
            heights.rows,
            |at| waters.at(at).is_some_and(|(_, which)| which == Which::Sea),
            |at| {
                shadow.map_or(1.0, |shadow| {
                    1.0 + (heights.values[at] - base).max(0.0) / shadow
                })
            },
        )
    });
    let fray = land.fray;
    let wander = |offset: u32| {
        (fray.reach.0 > 0.0).then(|| {
            Fbm::<Perlin>::new(land.seed.wrapping_add(FRAY_SEEDS + offset))
                .set_octaves(4)
                .set_frequency(1.0 / fray.reach.0)
        })
    };
    let wanders = [wander(0), wander(1), wander(2), wander(3)];
    let soaks = f64::from(climate.soaks.0);
    let oddities = oddities(heights, land);
    let swings = climate.swings.map(|swings| {
        let noise = |offset: u32| {
            Fbm::<Perlin>::new(land.seed.wrapping_add(SWING_SEEDS + offset))
                .set_octaves(4)
                .set_frequency(1.0 / swings.across.0)
        };
        (swings, noise(0), noise(1))
    });
    let blend = land.blend.0;
    let patches = (blend > 0.0).then(|| {
        Fbm::<Perlin>::new(land.seed.wrapping_add(BLEND_SEED))
            .set_octaves(4)
            .set_frequency(1.0 / blend)
    });
    let last_row = heights.rows.saturating_sub(1).max(1) as f64;
    let last_column = heights.columns.saturating_sub(1).max(1) as f64;
    (0..heights.len())
        .into_par_iter()
        .map(|at| {
            let (column, row) = (at % heights.columns, at / heights.columns);
            let place = [
                column as f64 * heights.spacing,
                row as f64 * heights.spacing,
            ];
            let moved = |which: usize, by: f64| {
                wanders[which]
                    .as_ref()
                    .map_or(0.0, |noise| noise.get(place) * by)
            };
            let height = heights.values[at];
            let wet = under_water(at);
            let sea_level_warmth = climate
                .warmth
                .at(column as f64 / last_column, row as f64 / last_row);
            let standing = waters
                .at(at)
                .map_or(height, |(surface, _)| surface.max(height));
            let up = (standing - base).max(0.0) / 1000.0;
            let sea_damp = off_sea.as_ref().map_or(0.0, |away| {
                (-away[at] * heights.spacing / climate.damp.0).exp()
            });
            let drained = (waters.drains(at) / soaks).sqrt().min(1.0);
            let (odd_warmth, odd_wetness) = oddities.at(place);
            let (lean_warmth, lean_wetness) = wonders.leaning(at);
            let (swing_warmth, swing_wetness) =
                swings.as_ref().map_or((0.0, 0.0), |(swings, warm, wet)| {
                    (
                        f64::from(swings.warmth.0) * warm.get(place),
                        f64::from(swings.wetness) * wet.get(place),
                    )
                });
            let damp =
                land.sea.map_or(1.0, |_| sea_damp) + odd_wetness + lean_wetness + swing_wetness;
            let rain = damp.clamp(0.0, 1.0) as f32;
            let air_at_sea = sea_level_warmth + odd_warmth + lean_warmth + swing_warmth;
            let measures = Measures {
                warmth: air_at_sea - lapse * up + moved(0, f64::from(fray.warmth.0)),
                wetness: if wet {
                    1.0
                } else {
                    sea_damp.max(drained).min(1.0)
                } + odd_wetness
                    + lean_wetness
                    + swing_wetness
                    + moved(1, f64::from(fray.wetness)),
                height: height + moved(2, fray.height.0),
                slope: heights.slope(at) + moved(3, f64::from(fray.slope.0)),
                under_water: wet,
                shore: !wet && heights.neighbours(at).any(under_water),
            };
            let frozen = land.ice.is_some_and(|ice| {
                waters.at(at).is_some() && measures.warmth < f64::from(ice.below.0)
            });
            let kept_terrain = kept
                .terrain(at)
                .filter(|_| !wet)
                .and_then(|(away, terrain)| {
                    let thins = f64::from(smoothstep(0.0, blend as f32, away as f32));
                    let draw = 0.5 + 0.5 * patches.as_ref()?.get(place);
                    (draw > thins).then_some(terrain)
                });
            let laid = if frozen {
                Laid::Ice
            } else if let Some(terrain) = kept_terrain {
                Laid::Kept(terrain)
            } else {
                Laid::Rule(
                    land.grounds
                        .iter()
                        .position(|rule| measures.hold(rule))
                        .unwrap_or(land.grounds.len() - 1),
                )
            };
            Lying {
                laid,
                rain,
                warmth: Celsius((air_at_sea + lapse * base / 1000.0) as f32),
            }
        })
        .collect()
}

/// The climate's oddities as they lie on the land, and the noise their outlines wander by.
struct Oddities {
    placed: Vec<Spot>,
    outline: Fbm<Perlin>,
}

impl Oddities {
    /// How much warmer and wetter than the climate has it the land lies at `place`.
    fn at(&self, place: [f64; 2]) -> (f64, f64) {
        self.placed
            .iter()
            .fold((0.0, 0.0), |(warmth, wetness), spot| {
                let wander = 1.0 + ODDITY_WANDER * self.outline.get(place);
                let [x, y] = spot.middle;
                let off = (place[0] - x).hypot(place[1] - y) / spot.radius / wander;
                let share = f64::from(smoothstep(1.0, ODDITY_CORE, off as f32));
                (warmth + share * spot.warmth, wetness + share * spot.wetness)
            })
    }
}

/// Where `land`'s climate oddities lie over `heights`, drawn from its seed, as many of each as
/// cover its share of the area at its typical size.
fn oddities(heights: &Field, land: &LandDef) -> Oddities {
    let area = heights.len() as f64 * heights.spacing * heights.spacing;
    let (width, height) = (
        heights.columns as f64 * heights.spacing,
        heights.rows as f64 * heights.spacing,
    );
    let mut placed: Vec<Spot> = Vec::new();
    for (index, oddity) in land.climate.oddities.iter().enumerate() {
        let mut rng = Rng::new(u64::from(land.seed).wrapping_mul(ODDITY_SEEDS) + index as u64);
        let typical = oddity.across.typical() / 2.0;
        let count = (f64::from(oddity.share) * area / (std::f64::consts::PI * typical * typical))
            .round() as usize;
        for _ in 0..count {
            let radius = oddity.across.drawn(&mut rng) / 2.0;
            let middle = [
                f64::from(rng.rand_float()) * width,
                f64::from(rng.rand_float()) * height,
            ];
            placed.push(Spot {
                middle,
                radius,
                warmth: f64::from(oddity.warmth.0),
                wetness: f64::from(oddity.wetness),
            });
        }
    }
    let typical = land
        .climate
        .oddities
        .iter()
        .map(|oddity| oddity.across.typical())
        .fold(1.0, f64::max);
    Oddities {
        placed,
        outline: Fbm::<Perlin>::new(land.seed.wrapping_add(ODDITY_NOISE))
            .set_octaves(4)
            .set_frequency(ODDITY_WAVES / typical),
    }
}

/// What a sample's terrain follows from.
struct Measures {
    warmth: f64,
    wetness: f64,
    height: f64,
    slope: f64,
    under_water: bool,
    shore: bool,
}

impl Measures {
    fn hold(&self, rule: &GroundRule) -> bool {
        within(rule.warmth, self.warmth, |warmth| f64::from(warmth.0))
            && within(rule.wetness, self.wetness, f64::from)
            && within(rule.height, self.height, |height| height.0)
            && within(rule.slope, self.slope, |slope| f64::from(slope.0))
            && rule
                .under_water
                .is_none_or(|under| under == self.under_water)
            && rule.shore.is_none_or(|shore| shore == self.shore)
    }
}

/// Whether `value` lies within `bounds`, `of` giving each bound's value; it does where there are
/// none.
fn within<T: Copy>(bounds: Option<Within<T>>, value: f64, of: impl Fn(T) -> f64) -> bool {
    bounds.is_none_or(|bounds| bounds.holds(value, of))
}

/// Where the patches the kept ground's terrain thins out in draw their seed from.
const BLEND_SEED: u32 = 80;
/// Where the fray's noise draws its seeds from, past the seeds the land's shapes draw.
const FRAY_SEEDS: u32 = 16;
/// Where the oddities' draws and noise take their seeds from; how far their outlines wander from
/// round, in radii, in waves this many to the width of the largest; and out to where, in radii,
/// they hold whole before fading.
const ODDITY_SEEDS: u64 = 0x2545_F491;
const ODDITY_NOISE: u32 = 48;
const ODDITY_WANDER: f64 = 0.35;
const ODDITY_WAVES: f64 = 3.0;
const ODDITY_CORE: f32 = 0.4;
/// Where the climate's swings draw their noise's seeds from.
const SWING_SEEDS: u32 = 64;
