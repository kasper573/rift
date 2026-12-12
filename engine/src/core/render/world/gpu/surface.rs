//! The surface a sheet on liquid lies on, worked out of a block of the ground and its liquid: how
//! high it stands at each point, how it falls and how far each point lies from the shoreline, as
//! the texels of the ground the GPU holds tell them.

use bevy::math::Vec2;

use crate::core::ground::{GroundHeight, Level, LiquidLevel, shore_distances};
use crate::core::render::world::liquid::{SHORE_BACK, SHORE_REACH};
use crate::core::units::Meters;

/// How far under the ground the surface lies away from any liquid.
pub(super) const DRY_SINK: Meters = Meters(1.0);

/// How many points out from the liquid its level runs on over dry ground before the surface
/// sinks under it.
pub(super) const LEVEL_RUNS_ON: usize = 4;

/// The steepest fall a surface texel tells, in metres a metre: its levels each way from the
/// midpoint hold the fall's share of this by its square root, so the gentlest river, falling
/// less than a millimetre a metre, still tells which way it runs.
pub const SURFACE_FALL_MOST: f32 = 2.0;

/// How many levels of a surface texel's fall lie to each side of the level that doesn't fall,
/// the middle of what the texel holds.
const FALL_LEVELS: f32 = (u16::MAX / 2) as f32;
const FALL_MIDDLE: f32 = FALL_LEVELS + 1.0;

/// How many points round a block of the lattice its surface is worked out from, the points lying
/// `spacing` apart: a block read with this margin tells the surface as its neighbours do where
/// they meet.
pub(super) fn margin(spacing: Meters) -> u32 {
    ((SHORE_REACH.0 / spacing.0).ceil() as u32).max(LEVEL_RUNS_ON as u32)
}

/// The height of the surface a sheet on liquid lies on over each of a lattice of points `columns`
/// across, in metres, the ground's and the liquid's levels at each given. The surface is the
/// liquid's where liquid stands over the ground, and beside it, [`LEVEL_RUNS_ON`] points out, the
/// highest liquid's next to it, so a sheet runs on flat into the bank and meets it where the liquid
/// does, and the ground beside the liquid knows how high over it it lies; away from any liquid it
/// lies under the ground.
pub(super) fn surface_levels(
    heights: &[GroundHeight],
    liquid: &[LiquidLevel],
    columns: usize,
) -> Vec<f64> {
    let rows = heights.len() / columns;
    let wet: Vec<bool> = wet(heights, liquid).collect();
    let ground = |index: usize| heights[index].meters().0;
    let level_of = |index: usize| liquid[index].height().map_or(f64::MIN, |level| level.0);
    let around = |here: usize| around(here, columns, rows);
    let mut levels: Vec<Option<f64>> = vec![None; heights.len()];
    for here in (0..heights.len()).filter(|&here| wet[here]) {
        levels[here] = Some(level_of(here));
    }
    let mut reached = shoreline(&wet, columns);
    for _ in 0..LEVEL_RUNS_ON {
        if reached.is_empty() {
            break;
        }
        let next = beside_all(&reached, |here| {
            around(here).filter(|&there| levels[there].is_none())
        });
        let risen: Vec<Option<f64>> = next
            .iter()
            .map(|&here| {
                around(here)
                    .filter_map(|there| levels[there])
                    .max_by(f64::total_cmp)
            })
            .collect();
        for (&here, level) in next.iter().zip(risen) {
            levels[here] = level;
        }
        reached = next;
    }
    levels
        .iter()
        .enumerate()
        .map(|(here, level)| level.unwrap_or_else(|| ground(here) - DRY_SINK.0))
        .collect()
}

/// The shape of the surface over each of a lattice of points `columns` across, as the surface's
/// texels hold it, the ground's heights and the surface's levels at each given in metres, the
/// points lying `spacing` apart: how it falls, as `falls` say of each point in metres a metre
/// toward east and south, and how far it lies out from the shoreline. Where the liquid stands over
/// the ground the point is out on it as deep as the liquid stands; on the ground beside it, as far
/// behind as the ground stands over the liquid's level, or where the liquid's map ends over ground
/// under its level, halfway to the first dry point.
pub(super) fn surface_shapes(
    ground: &[f64],
    levels: &[f64],
    falls: &[Vec2],
    columns: usize,
    spacing: Meters,
) -> Vec<[u16; 3]> {
    let rows = ground.len() / columns;
    let wet: Vec<bool> = ground
        .iter()
        .zip(levels)
        .map(|(ground, level)| level > ground)
        .collect();
    let mut depths = vec![-DRY_SINK.0; ground.len()];
    for here in (0..ground.len()).filter(|&here| wet[here]) {
        depths[here] = levels[here] - ground[here];
    }
    let shore = beside_all(&shoreline(&wet, columns), |here| {
        around(here, columns, rows).filter(|&there| !wet[there])
    });
    for &here in &shore {
        let beside: Vec<usize> = around(here, columns, rows)
            .filter(|&there| wet[there])
            .collect();
        let level = beside
            .iter()
            .map(|&there| levels[there])
            .fold(f64::MIN, f64::max);
        depths[here] = if level <= ground[here] {
            -(ground[here] - level)
        } else {
            let deep: f64 = beside.iter().map(|&there| depths[there]).sum();
            -deep / beside.len() as f64
        };
    }
    let shores = shore_distances(&depths, columns, spacing, SHORE_REACH, SHORE_BACK);
    (0..ground.len())
        .map(|here| {
            [
                fall_texel(falls[here].x),
                fall_texel(falls[here].y),
                shore_texel(shores[here]),
            ]
        })
        .collect()
}

/// The wet points of a lattice `columns` across with dry ground beside them: the only ones
/// anything on the ground lies beside.
fn shoreline(wet: &[bool], columns: usize) -> Vec<usize> {
    let rows = wet.len() / columns;
    (0..wet.len())
        .filter(|&here| wet[here] && around(here, columns, rows).any(|there| !wet[there]))
        .collect()
}

/// The points round `here` on a lattice `columns` across and `rows` down.
fn around(here: usize, columns: usize, rows: usize) -> impl Iterator<Item = usize> {
    let (column, row) = ((here % columns) as isize, (here / columns) as isize);
    [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ]
    .into_iter()
    .map(move |(across, down)| (column + across, row + down))
    .filter(move |&(column, row)| {
        column >= 0 && row >= 0 && (column as usize) < columns && (row as usize) < rows
    })
    .map(move |(column, row)| row as usize * columns + column as usize)
}

/// Whether liquid stands over each point of the ground.
pub(super) fn wet<'a>(
    heights: &'a [GroundHeight],
    liquid: &'a [LiquidLevel],
) -> impl Iterator<Item = bool> + 'a {
    heights
        .iter()
        .zip(liquid)
        .map(|(ground, surface)| surface.millimeters() > ground.millimeters())
}

/// How high the liquid stands at each point, in metres, none on dry ground.
pub(super) fn standing(heights: &[GroundHeight], liquid: &[LiquidLevel]) -> Vec<Option<f64>> {
    wet(heights, liquid)
        .zip(liquid)
        .map(|(wet, surface)| wet.then(|| surface.height().map_or(0.0, |level| level.0)))
        .collect()
}

/// A surface's fall, in metres a metre, as its texel holds it.
fn fall_texel(fall: f32) -> u16 {
    if fall == 0.0 {
        return FALL_MIDDLE as u16;
    }
    let share = (fall / SURFACE_FALL_MOST).clamp(-1.0, 1.0);
    (share.signum() * share.abs().sqrt() * FALL_LEVELS + FALL_MIDDLE).round() as u16
}

/// How far a point lies from the nearest dry ground, as its texel holds it.
fn shore_texel(distance: Meters) -> u16 {
    ((distance.0 + SHORE_BACK.0) / (SHORE_REACH.0 + SHORE_BACK.0) * f64::from(u16::MAX)).round()
        as u16
}

/// Every point `beside` gives for any of `points`, each once, in order.
fn beside_all<I: Iterator<Item = usize>>(
    points: &[usize],
    beside: impl Fn(usize) -> I,
) -> Vec<usize> {
    let mut all: Vec<usize> = points.iter().flat_map(|&here| beside(here)).collect();
    all.sort_unstable();
    all.dedup();
    all
}
