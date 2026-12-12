//! Growing regions over the land: a grid of cells over the parent, each costing what it takes to
//! cross, and each region the cells nearest its spot by that cost.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};

use engine::core::ground::{Heightfield, LiquidSurface};
use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::systems::area::AreaDef;
use geo::{Area as _, BooleanOps, Coord, LineString, MultiPolygon, Polygon};
use rayon::prelude::*;

use super::Balance;
use super::trace;

/// How many cells a parent is cut into along its longer side.
const CELLS_ACROSS: f64 = 1000.0;
/// How many cells a region with a reach is cut into along its longer side.
const REACH_CELLS_ACROSS: f64 = 400.0;
/// What crossing a cell of liquid costs, against a cell of level land.
const LIQUID_COST: f32 = 26.0;
/// How the land is judged: over a region's span, where its mountain belts and the way the land
/// rises are measured against the rest of it, or round a place, where only ground too steep to
/// walk holds it in and a metre climbed costs as much as walking a few.
#[derive(Clone, Copy)]
enum Scale {
    Regional,
    Local,
}

/// How steep ground starts to hold a place in, and where it is a wall, as rise over run.
const GENTLE: f32 = 0.7;
const SHEER: f32 = 1.2;
/// What ground too steep to walk adds to crossing a cell round a place.
const CLIFF_COST: f32 = 20.0;
/// How many metres walked a metre climbed costs round a place.
const LOCAL_CLIMB: f32 = 3.0;
/// What crossing a cell of liquid costs a region with a reach: a place's own shore and the liquid
/// it works, its piers and its moorings, are part of it.
const NEAR_LIQUID_COST: f32 = 1.5;
/// What the heart of a mountain belt adds to crossing a cell: borders run along belts, as they
/// run along liquid.
const BELT_COST: f32 = 25.0;
/// How many cells round a cell its ruggedness is taken over, so a belt of mountains shows and
/// a lone rough cell doesn't.
const BELT_CELLS: usize = 3;
/// What a cell outside the parent costs, so a region reaches round the parent's edge only where
/// nothing inside leads there.
const OUTSIDE_COST: f32 = 40.0;
/// What climbing as far as the land typically rises from one cell to the next costs, in cells
/// walked: borders keep to ridges and valleys rather than cross them.
const CLIMB: f32 = 1.5;
/// How many spots across a cell is looked at, to tell how rugged it is and how much of it is
/// liquid.
const LOOKS_ACROSS: u32 = 3;
/// How deep liquid must stand over the ground for a cell to be liquid.
const WET: f64 = 0.05;
fn smoothstep(from: f32, to: f32, at: f32) -> f32 {
    let t = ((at - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `values` averaged over the cells within `reach` cells of each, twice over.
fn blurred(grid: &Grid, values: &[f32], reach: usize) -> Vec<f32> {
    let (columns, rows) = (grid.columns, grid.rows);
    let along = |values: &[f32], horizontal: bool| -> Vec<f32> {
        (0..columns * rows)
            .into_par_iter()
            .map(|index| {
                let (column, row) = (index % columns, index / columns);
                let (at, len) = if horizontal {
                    (column, columns)
                } else {
                    (row, rows)
                };
                let (from, to) = (at.saturating_sub(reach), (at + reach).min(len - 1));
                let sum: f32 = (from..=to)
                    .map(|step| {
                        if horizontal {
                            values[row * columns + step]
                        } else {
                            values[step * columns + column]
                        }
                    })
                    .sum();
                sum / (to - from + 1) as f32
            })
            .collect()
    };
    let mut out = values.to_vec();
    for _ in 0..2 {
        out = along(&along(&out, true), false);
    }
    out
}

/// How many rounds balancing the land between siblings takes.
const BALANCE_ROUNDS: usize = 120;

/// The land an area's regions grow over.
pub struct Land<'a> {
    heights: &'a Heightfield,
    liquid: &'a LiquidSurface,
}

/// Where a region grows from, if pinned, and how far it reaches.
pub struct Seeding {
    pub at: Option<Pos<Meters>>,
    pub reach: Option<Meters>,
}

impl<'a> Land<'a> {
    pub fn of(area: &'a AreaDef) -> Land<'a> {
        Land {
            heights: &area.heights,
            liquid: &area.liquid,
        }
    }

    /// How high the ground lies at `at`, and whether liquid stands over it, as the land is drawn
    /// `spacing` apart.
    pub fn sample(&self, at: Pos<Meters>, spacing: Meters) -> (f64, bool) {
        let ground = self.heights.height_at_spacing(at, spacing).0;
        let liquid = self.liquid.height_at_spacing(at, spacing).0;
        (ground.max(liquid), liquid - ground > WET)
    }
}

/// Cells laid over a stretch of the area, row by row from `origin`.
pub struct Grid {
    pub origin: Pos<Meters>,
    pub cell: f64,
    pub columns: usize,
    pub rows: usize,
}

impl Grid {
    fn over(low: Pos<Meters>, high: Pos<Meters>, across: f64) -> Grid {
        let (width, height) = (high.x - low.x, high.y - low.y);
        let cell = width.max(height) / across;
        Grid {
            origin: low,
            cell,
            columns: ((width / cell).ceil() as usize).max(1),
            rows: ((height / cell).ceil() as usize).max(1),
        }
    }

    pub fn len(&self) -> usize {
        self.columns * self.rows
    }

    pub fn middle(&self, index: usize) -> Pos<Meters> {
        let (column, row) = (index % self.columns, index / self.columns);
        Pos::new(
            self.origin.x + (column as f64 + 0.5) * self.cell,
            self.origin.y + (row as f64 + 0.5) * self.cell,
        )
    }

    fn index_at(&self, at: Pos<Meters>) -> usize {
        let column = ((at.x - self.origin.x) / self.cell).floor();
        let row = ((at.y - self.origin.y) / self.cell).floor();
        let column = column.clamp(0.0, (self.columns - 1) as f64) as usize;
        let row = row.clamp(0.0, (self.rows - 1) as f64) as usize;
        row * self.columns + column
    }

    /// The cells beside `index`, each with how far its middle lies, in cells.
    fn beside(&self, index: usize) -> impl Iterator<Item = (usize, f32)> + use<> {
        let (columns, rows) = (self.columns as i64, self.rows as i64);
        let (column, row) = ((index % self.columns) as i64, (index / self.columns) as i64);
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
        .filter_map(move |(dx, dy)| {
            let (x, y) = (column + dx, row + dy);
            ((0..columns).contains(&x) && (0..rows).contains(&y)).then(|| {
                let apart = if dx != 0 && dy != 0 {
                    std::f32::consts::SQRT_2
                } else {
                    1.0
                };
                ((y * columns + x) as usize, apart)
            })
        })
    }
}

/// What the land under a grid is: which cells lie within the parent, which are liquid, and what
/// crossing each costs.
struct Ground {
    inside: Vec<bool>,
    liquid: Vec<bool>,
    cost: Vec<f32>,
    /// How high each cell's ground or liquid lies.
    height: Vec<f32>,
    /// What climbing a metre costs, in metres walked.
    climb: f32,
}

/// What a cell's land is like, looked at in `LOOKS_ACROSS` by `LOOKS_ACROSS` spots over it.
struct Looked {
    height: f64,
    /// How much of it lies under liquid.
    wet: f32,
    /// How far its highest spot lies above its lowest.
    range: f32,
}

impl Looked {
    fn at(land: &Land, grid: &Grid, index: usize, spacing: Meters) -> Looked {
        let middle = grid.middle(index);
        let step = grid.cell / f64::from(LOOKS_ACROSS);
        let (mut sum, mut wet, mut low, mut high) = (0.0, 0u32, f64::INFINITY, f64::NEG_INFINITY);
        for row in 0..LOOKS_ACROSS {
            for column in 0..LOOKS_ACROSS {
                let at = Pos::new(
                    middle.x + (f64::from(column) - f64::from(LOOKS_ACROSS - 1) / 2.0) * step,
                    middle.y + (f64::from(row) - f64::from(LOOKS_ACROSS - 1) / 2.0) * step,
                );
                let (height, under) = land.sample(at, spacing);
                sum += height;
                wet += u32::from(under);
                low = low.min(height);
                high = high.max(height);
            }
        }
        let looks = f64::from(LOOKS_ACROSS * LOOKS_ACROSS);
        Looked {
            height: sum / looks,
            wet: wet as f32 / looks as f32,
            range: (high - low) as f32,
        }
    }
}

impl Ground {
    fn of(land: &Land, grid: &Grid, ring: &[Pos<Meters>], scale: Scale) -> Ground {
        let inside = trace::rasterized(ring, grid);
        let spacing = Meters(grid.cell / f64::from(LOOKS_ACROSS * 2));
        let looked: Vec<Looked> = (0..grid.len())
            .into_par_iter()
            .map(|index| Looked::at(land, grid, index, spacing))
            .collect();
        let sampled: Vec<(f64, bool)> = looked
            .iter()
            .map(|looked| (looked.height, looked.wet >= 0.5))
            .collect();
        let belts = blurred(
            grid,
            &looked
                .iter()
                .map(|looked| looked.range)
                .collect::<Vec<f32>>(),
            BELT_CELLS,
        );
        let mut on_land: Vec<f32> = (0..grid.len())
            .filter(|&index| inside[index] && !sampled[index].1)
            .map(|index| belts[index])
            .collect();
        let (plain, peak) = if on_land.is_empty() {
            (0.0, 1.0)
        } else {
            let count = on_land.len();
            let at = |share: f64| ((count as f64 * share) as usize).min(count - 1);
            let plain = *on_land.select_nth_unstable_by(at(0.5), f32::total_cmp).1;
            let peak = *on_land.select_nth_unstable_by(at(0.97), f32::total_cmp).1;
            (plain, peak.max(plain + 1e-3))
        };
        let mut rises: Vec<f32> = (0..grid.len())
            .filter(|&index| inside[index] && !sampled[index].1)
            .flat_map(|index| {
                let here = sampled[index].0;
                grid.beside(index)
                    .filter(move |&(other, apart)| apart == 1.0 && other > index)
                    .map(move |(other, _)| (other, here))
            })
            .map(|(other, here)| (sampled[other].0 - here).abs() as f32)
            .filter(|rise| *rise > 0.0)
            .collect();
        let typical = if rises.is_empty() {
            1.0
        } else {
            let at = rises.len() / 2;
            let (_, typical, _) = rises.select_nth_unstable_by(at, f32::total_cmp);
            typical.max(1e-3)
        };
        let liquid_cost = match scale {
            Scale::Regional => LIQUID_COST,
            Scale::Local => NEAR_LIQUID_COST,
        };
        let cost = (0..grid.len())
            .map(|index| match (inside[index], sampled[index].1) {
                (false, _) => OUTSIDE_COST,
                (true, true) => liquid_cost,
                (true, false) => {
                    let rough = match scale {
                        Scale::Regional => BELT_COST * smoothstep(plain, peak, belts[index]),
                        Scale::Local => {
                            let slope = looked[index].range / grid.cell as f32;
                            CLIFF_COST * smoothstep(GENTLE, SHEER, slope)
                        }
                    };
                    1.0 + rough + (liquid_cost - 1.0) * looked[index].wet
                }
            })
            .collect();
        let climb = match scale {
            Scale::Regional => CLIMB * grid.cell as f32 / typical,
            Scale::Local => LOCAL_CLIMB,
        };
        Ground {
            inside,
            liquid: sampled.iter().map(|(_, wet)| *wet).collect(),
            cost,
            height: sampled.iter().map(|(height, _)| *height as f32).collect(),
            climb,
        }
    }

    fn land(&self, index: usize) -> bool {
        self.inside[index] && !self.liquid[index]
    }
}

/// The borders of siblings that cover `ring` between them, grown from their seeds, the land
/// shared as `balance` says; none for one that found no ground.
pub fn cover(
    land: &Land,
    ring: &[Pos<Meters>],
    seeds: &[Seeding],
    balance: Balance,
) -> Vec<Option<Vec<Pos<Meters>>>> {
    let (low, high) = extent(ring);
    let grid = Grid::over(low, high, CELLS_ACROSS);
    let ground = Ground::of(land, &grid, ring, Scale::Regional);
    let starts = starts(&grid, &ground, seeds);
    let distances: Vec<Vec<f32>> = starts
        .par_iter()
        .map(|&start| walked(&grid, &ground, start, f32::INFINITY))
        .collect();
    let offsets = match balance {
        Balance::Land => balanced(&grid, &ground, &distances),
        Balance::None => vec![0.0; seeds.len()],
    };
    let mut labels: Vec<i32> = (0..grid.len())
        .into_par_iter()
        .map(|index| nearest(&distances, &offsets, index))
        .collect();
    smoothed(&grid, &ground, &mut labels);
    for (label, &start) in starts.iter().enumerate() {
        keep_reached(&grid, &mut labels, label as i32, start);
    }
    fill_unlabelled(&grid, &mut labels);
    let rings = trace::rings(&labels, &grid, seeds.len());
    rings
        .into_iter()
        .map(|drawn| drawn.and_then(|drawn| within(&drawn, ring)))
        .collect()
}

/// The borders of siblings that each reach only as far as their reach from their spot, within
/// `ring`; a later sibling gives up what an earlier one already holds.
pub fn around(
    land: &Land,
    ring: &[Pos<Meters>],
    seeds: &[Seeding],
) -> Vec<Option<Vec<Pos<Meters>>>> {
    let (low, high) = extent(ring);
    let mut taken: Vec<Polygon<f64>> = Vec::new();
    seeds
        .iter()
        .map(|seed| {
            let at = seed
                .at
                .expect("a region with a reach is pinned at a spot to grow from");
            let reach = seed.reach.expect("a region with a reach").0;
            let from = Pos::new(
                (at.x - reach * 1.3).max(low.x),
                (at.y - reach * 1.3).max(low.y),
            );
            let to = Pos::new(
                (at.x + reach * 1.3).min(high.x),
                (at.y + reach * 1.3).min(high.y),
            );
            let grid = Grid::over(from, to, REACH_CELLS_ACROSS);
            let ground = Ground::of(land, &grid, ring, Scale::Local);
            let start = grid.index_at(at);
            let walked = walked(&grid, &ground, start, reach as f32);
            let mut labels: Vec<i32> = (0..grid.len())
                .map(|index| {
                    if ground.inside[index] && walked[index] <= reach as f32 {
                        0
                    } else {
                        -1
                    }
                })
                .collect();
            keep_reached(&grid, &mut labels, 0, start);
            let drawn = trace::rings(&labels, &grid, 1).pop().flatten()?;
            let mut shape = polygon(&within(&drawn, ring)?);
            for earlier in &taken {
                shape = largest(shape.difference(earlier))?;
            }
            taken.push(shape.clone());
            Some(points(&shape))
        })
        .collect()
}

/// Where each seed starts: its spot, or for one not pinned, the land cell inside the parent
/// farthest from every seed placed before it.
fn starts(grid: &Grid, ground: &Ground, seeds: &[Seeding]) -> Vec<usize> {
    let mut placed: Vec<usize> = seeds
        .iter()
        .filter_map(|seed| seed.at.map(|at| grid.index_at(at)))
        .collect();
    let candidates: Vec<usize> = {
        let land: Vec<usize> = (0..grid.len()).filter(|&at| ground.land(at)).collect();
        if land.is_empty() {
            (0..grid.len()).filter(|&at| ground.inside[at]).collect()
        } else {
            land
        }
    };
    seeds
        .iter()
        .map(|seed| match seed.at {
            Some(at) => grid.index_at(at),
            None => {
                let far = |index: usize| {
                    let here = grid.middle(index);
                    placed
                        .iter()
                        .map(|&other| (grid.middle(other) - here).length())
                        .fold(f64::INFINITY, f64::min)
                };
                let chosen = if placed.is_empty() {
                    middle_most(grid, &candidates)
                } else {
                    *candidates
                        .iter()
                        .max_by(|&&a, &&b| far(a).total_cmp(&far(b)).then(b.cmp(&a)))
                        .expect("ground inside the parent to grow on")
                };
                placed.push(chosen);
                chosen
            }
        })
        .collect()
}

fn middle_most(grid: &Grid, candidates: &[usize]) -> usize {
    let count = candidates.len() as f64;
    let (sx, sy) = candidates.iter().fold((0.0, 0.0), |(sx, sy), &at| {
        let middle = grid.middle(at);
        (sx + middle.x, sy + middle.y)
    });
    let centre = Pos::<Meters>::new(sx / count, sy / count);
    *candidates
        .iter()
        .min_by(|&&a, &&b| {
            (grid.middle(a) - centre)
                .length()
                .total_cmp(&(grid.middle(b) - centre).length())
        })
        .expect("ground inside the parent to grow on")
}

/// How much it costs to walk from `start` to every cell, no farther than `most`.
fn walked(grid: &Grid, ground: &Ground, start: usize, most: f32) -> Vec<f32> {
    let (cost, height) = (&ground.cost, &ground.height);
    let mut best = vec![f32::INFINITY; grid.len()];
    let mut queue = BinaryHeap::new();
    best[start] = 0.0;
    queue.push(Reverse((Ordered(0.0), start)));
    let cell = grid.cell as f32;
    while let Some(Reverse((Ordered(so_far), at))) = queue.pop() {
        if so_far > best[at] {
            continue;
        }
        for (next, apart) in grid.beside(at) {
            let step = (cost[at] + cost[next]) / 2.0 * apart * cell
                + ground.climb * (height[at] - height[next]).abs();
            let reached = so_far + step;
            if reached < best[next] && reached <= most {
                best[next] = reached;
                queue.push(Reverse((Ordered(reached), next)));
            }
        }
    }
    best
}

#[derive(Clone, Copy, PartialEq)]
struct Ordered(f32);

impl Eq for Ordered {}

impl PartialOrd for Ordered {
    fn partial_cmp(&self, other: &Ordered) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Ordered {
    fn cmp(&self, other: &Ordered) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

fn nearest(distances: &[Vec<f32>], offsets: &[f32], index: usize) -> i32 {
    let mut best = (f32::INFINITY, -1);
    for (label, walked) in distances.iter().enumerate() {
        let here = walked[index] + offsets[label];
        if here < best.0 {
            best = (here, label as i32);
        }
    }
    best.1
}

/// What each seed's distances are raised by so every sibling holds about as much of the
/// parent's land as each other.
fn balanced(grid: &Grid, ground: &Ground, distances: &[Vec<f32>]) -> Vec<f32> {
    let count = distances.len();
    let mut offsets = vec![0.0f32; count];
    if count < 2 {
        return offsets;
    }
    let land: Vec<usize> = (0..grid.len()).filter(|&at| ground.land(at)).collect();
    if land.is_empty() {
        return offsets;
    }
    let reach = land
        .iter()
        .map(|&at| {
            (0..count)
                .map(|k| distances[k][at])
                .fold(f32::INFINITY, f32::min)
        })
        .filter(|walked| walked.is_finite())
        .fold(0.0, f32::max);
    let fair = land.len() as f32 / count as f32;
    let mut step = reach * 0.1;
    for _ in 0..BALANCE_ROUNDS {
        let mut held = vec![0usize; count];
        let labels: Vec<i32> = land
            .par_iter()
            .map(|&at| nearest(distances, &offsets, at))
            .collect();
        for label in labels.into_iter().filter(|&label| label >= 0) {
            held[label as usize] += 1;
        }
        for (offset, held) in offsets.iter_mut().zip(&held) {
            *offset += step * (*held as f32 / fair - 1.0);
        }
        step *= 0.97;
    }
    offsets
}

/// Gives every cell inside the parent the label most of the cells round it hold, a few times
/// over, so a border runs as the land leads it and not in a stair of single cells.
fn smoothed(grid: &Grid, ground: &Ground, labels: &mut [i32]) {
    for _ in 0..2 {
        let before = labels.to_vec();
        labels
            .par_iter_mut()
            .enumerate()
            .for_each(|(index, label)| {
                if !ground.inside[index] {
                    return;
                }
                let mut counts: Vec<(i32, u32)> = vec![(before[index], 1)];
                for (other, _) in grid.beside(index) {
                    match counts.iter_mut().find(|(seen, _)| *seen == before[other]) {
                        Some((_, count)) => *count += 1,
                        None => counts.push((before[other], 1)),
                    }
                }
                let (most, count) = counts
                    .iter()
                    .copied()
                    .max_by_key(|&(seen, count)| (count, Reverse(seen)))
                    .expect("the cell's own label");
                if count >= 5 {
                    *label = most;
                }
            });
    }
}

/// Leaves `label` only on the cells joined to `start` through cells of it.
fn keep_reached(grid: &Grid, labels: &mut [i32], label: i32, start: usize) {
    let start = if labels[start] == label {
        start
    } else {
        match (0..grid.len()).find(|&at| labels[at] == label) {
            Some(at) => at,
            None => return,
        }
    };
    let mut reached = vec![false; grid.len()];
    let mut queue = VecDeque::from([start]);
    reached[start] = true;
    while let Some(at) = queue.pop_front() {
        for (next, apart) in grid.beside(at) {
            if apart == 1.0 && !reached[next] && labels[next] == label {
                reached[next] = true;
                queue.push_back(next);
            }
        }
    }
    for (at, held) in labels.iter_mut().enumerate() {
        if *held == label && !reached[at] {
            *held = -1;
        }
    }
}

/// Gives each cell with no label the label of the nearest labelled cell round it.
fn fill_unlabelled(grid: &Grid, labels: &mut [i32]) {
    let mut queue: VecDeque<usize> = (0..grid.len()).filter(|&at| labels[at] >= 0).collect();
    while let Some(at) = queue.pop_front() {
        for (next, apart) in grid.beside(at) {
            if apart == 1.0 && labels[next] < 0 {
                labels[next] = labels[at];
                queue.push_back(next);
            }
        }
    }
}

fn extent(ring: &[Pos<Meters>]) -> (Pos<Meters>, Pos<Meters>) {
    ring.iter().fold(
        (
            Pos::new(f64::INFINITY, f64::INFINITY),
            Pos::new(f64::NEG_INFINITY, f64::NEG_INFINITY),
        ),
        |(low, high), at| {
            (
                Pos::new(low.x.min(at.x), low.y.min(at.y)),
                Pos::new(high.x.max(at.x), high.y.max(at.y)),
            )
        },
    )
}

/// `drawn` cut to `ring`: the largest piece of it that lies within.
fn within(drawn: &[Pos<Meters>], ring: &[Pos<Meters>]) -> Option<Vec<Pos<Meters>>> {
    largest(polygon(drawn).intersection(&polygon(ring))).map(|shape| points(&shape))
}

fn largest(pieces: MultiPolygon<f64>) -> Option<Polygon<f64>> {
    pieces
        .into_iter()
        .filter(|piece| piece.unsigned_area() > 0.0)
        .max_by(|a, b| a.unsigned_area().total_cmp(&b.unsigned_area()))
}

fn polygon(ring: &[Pos<Meters>]) -> Polygon<f64> {
    let coords: Vec<Coord<f64>> = ring.iter().map(|at| Coord { x: at.x, y: at.y }).collect();
    Polygon::new(LineString::new(coords), Vec::new())
}

fn points(shape: &Polygon<f64>) -> Vec<Pos<Meters>> {
    let mut ring: Vec<Pos<Meters>> = shape
        .exterior()
        .points()
        .map(|point| Pos::new(point.x(), point.y()))
        .collect();
    if ring.len() > 1 && ring.first() == ring.last() {
        ring.pop();
    }
    ring
}
