//! The land as noise raises it, before weather wears it: lowlands rolling over the sea, ranges
//! along belts that wind across them with sharp ridges, and the sea between the land masses, all of
//! it warped so nothing runs straight.

use noise::{Fbm, MultiFractal, NoiseFn, Perlin, RidgedMulti};

use super::{Field, SeededLand};
use crate::core::math::smoothstep;

/// The land `land` raises over a level `columns` by `rows`, `spacing` metres apart.
pub(super) fn raised(land: &SeededLand, columns: usize, rows: usize, spacing: f64) -> Field {
    let relief = land.relief;
    let seed = land.seed;
    let ridges = relief.ridges.0;
    let fbm = |offset: u32, octaves: usize, wave: f64| {
        Fbm::<Perlin>::new(seed.wrapping_add(offset))
            .set_octaves(octaves)
            .set_frequency(1.0 / wave)
    };
    let apart = relief.apart.0;
    let warp_x = fbm(0, 4, apart);
    let warp_y = fbm(1, 4, apart);
    let belts = fbm(2, 3, apart);
    let crests = RidgedMulti::<Perlin>::new(seed.wrapping_add(3))
        .set_octaves(ridge_octaves(ridges, spacing))
        .set_frequency(1.0 / ridges)
        .set_lacunarity(RIDGE_LACUNARITY);
    let rolls = fbm(4, 6, relief.swells.0);
    let warp = relief.warp.0;
    let warped = |[x, y]: [f64; 2]| [x + warp * warp_x.get([x, y]), y + warp * warp_y.get([x, y])];

    let belt = Field::new(columns, rows, spacing, |_, place| belts.get(warped(place)));
    let belt_edge = past_share(&belt.values, f64::from(relief.ranges));
    let mass = land.sea.map(|sea| {
        let lands = fbm(5, 6, sea.lands.0);
        let isles = sea
            .islands
            .map(|islands| (fbm(6, 4, islands.across.0), f64::from(islands.scatter)));
        let (width, height) = ((columns - 1) as f64 * spacing, (rows - 1) as f64 * spacing);
        let margin = sea.edges.map_or(1.0, |edges| edges.0 * MARGIN_SWIRLS);
        let (margin_x, margin_y, margin_width) =
            (fbm(7, 4, margin), fbm(8, 4, margin), fbm(9, 3, margin));
        let mass = Field::new(columns, rows, spacing, |_, place| {
            let [x, y] = place;
            let held = sea.edges.map_or(0.0, |edges| {
                let edges = edges.0;
                let half = width.min(height) / 2.0;
                let in_from_rounded = |[x, y]: [f64; 2]| {
                    let (u, v) = (
                        ((x - width / 2.0) / (width / 2.0)).abs(),
                        ((y - height / 2.0) / (height / 2.0)).abs(),
                    );
                    let round = (u.powf(MARGIN_ROUNDING) + v.powf(MARGIN_ROUNDING))
                        .powf(1.0 / MARGIN_ROUNDING);
                    (1.0 - round) * half
                };
                let wandered = [
                    x + edges * MARGIN_WANDER * margin_x.get([x, y]),
                    y + edges * MARGIN_WANDER * margin_y.get([x, y]),
                ];
                let widening = (margin_width.get([x, y]) + 1.0) / 2.0;
                let reach = edges * (MARGIN_LEAST + (MARGIN_MOST - MARGIN_LEAST) * widening);
                let wide = 1.0 - smoothstep(0.0, reach as f32, in_from_rounded(wandered) as f32);
                let in_from_edge = x.min(y).min(width - x).min(height - y);
                let rim = 1.0 - smoothstep(0.0, (edges * MARGIN_LEAST) as f32, in_from_edge as f32);
                f64::from(wide.max(rim))
            });
            let place = warped(place);
            let isle = isles
                .as_ref()
                .map_or(0.0, |(isles, scatter)| scatter * isles.get(place).max(0.0));
            lands.get(place) + isle - held * EDGE_SINKS
        });
        let coast = past_share(&mass.values, 1.0 - f64::from(sea.share));
        (sea, mass, coast)
    });
    let sea_level = land.sea.map_or(0.0, |sea| sea.level.0);
    let (lowlands, rolling, peaks) = (relief.lowlands.0, relief.rolling.0, relief.peaks.0);
    Field::new(columns, rows, spacing, |at, place| {
        let place = warped(place);
        let crest = ((crests.get(place) + 1.0) / 2.0)
            .clamp(0.0, 1.0)
            .powf(CREST_SHARPNESS);
        let on_range = f64::from(smoothstep(
            (belt_edge - BELT_FADE) as f32,
            (belt_edge + BELT_FADE) as f32,
            belt.values[at] as f32,
        ));
        let hills = (1.0 - on_range) * rolling * crest;
        let above = lowlands + rolling * rolls.get(place) + hills + on_range * peaks * crest;
        let Some((sea, mass, coast)) = &mass else {
            return above;
        };
        let inland = (mass.values[at] - coast) as f32;
        if inland >= 0.0 {
            sea_level + above * f64::from(smoothstep(0.0, COAST_RISE, inland))
        } else {
            sea_level - sea.depth.0 * f64::from(smoothstep(0.0, COAST_RISE, -inland))
        }
    })
}

/// The value that `share` of `values` lie past.
pub(super) fn past_share(values: &[f64], share: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    let place = (((sorted.len() - 1) as f64) * (1.0 - share.clamp(0.0, 1.0))).round() as usize;
    *sorted.select_nth_unstable_by(place, f64::total_cmp).1
}

/// How many octaves of ridges a level `spacing` apart shows: each finer than the last, down to a
/// few samples across.
fn ridge_octaves(ridges: f64, spacing: f64) -> usize {
    let mut octaves = 1;
    let mut wave = ridges;
    while octaves < RIDGE_OCTAVES_MOST && wave / RIDGE_LACUNARITY > spacing * 3.0 {
        wave /= RIDGE_LACUNARITY;
        octaves += 1;
    }
    octaves
}

/// How much finer each octave of ridges is than the last, and the most octaves drawn.
const RIDGE_LACUNARITY: f64 = 2.1;
const RIDGE_OCTAVES_MOST: usize = 12;
/// How sharply crests stand over the troughs between them: past 1 they narrow and the troughs widen.
const CREST_SHARPNESS: f64 = 1.8;
/// How far, in the belts' noise, the land rises from lowland to range across a range's edge.
const BELT_FADE: f64 = 0.2;
/// How the sea's margin wanders: in swirls as wide as this many of its widths, as far as this many
/// of its widths, round a square rounded off this much (2 a circle, the larger the squarer), as
/// narrow as the least and as wide as the most of its widths, and held all the same along the very
/// edge as wide as the least.
const MARGIN_SWIRLS: f64 = 3.0;
const MARGIN_WANDER: f64 = 1.5;
const MARGIN_ROUNDING: f64 = 3.0;
const MARGIN_LEAST: f64 = 0.25;
const MARGIN_MOST: f64 = 2.0;
/// How far, in the land masses' noise, the sea's edges sink the land at the very edge: past the
/// whole reach of the noise, so no land stands there.
const EDGE_SINKS: f64 = 4.0;
/// How far, in the land masses' noise, the land falls from the lowlands to the coast and from the
/// coast to the sea's depth.
const COAST_RISE: f32 = 0.08;
