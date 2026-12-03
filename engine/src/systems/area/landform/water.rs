//! Where water lies on the land: the sea over what lies below its level, rivers along the valleys
//! the rain gathers into, cut down into the land as deep as their water runs strong, and lakes in
//! the hollows the land holds.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};

use rayon::prelude::*;

use super::{Field, Kept, LandDef};
use crate::systems::water::WaterId;

/// Which of the land's waters lies on a sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Which {
    Sea,
    River,
    Lake,
}

impl Which {
    pub(super) const ALL: [Which; 3] = [Which::Sea, Which::River, Which::Lake];
}

/// The water `land` lays as `which`, none where it lays none.
pub(super) fn id_of(land: &LandDef, which: Which) -> Option<WaterId> {
    match which {
        Which::Sea => land.sea.map(|sea| sea.water),
        Which::River => land.rivers.map(|rivers| rivers.water),
        Which::Lake => land.lakes.map(|lakes| lakes.water),
    }
}

/// On each sample, the water over it, its surface's height and which water it is, and how many
/// square kilometres of land drain through it.
pub(super) struct Waters {
    lying: Vec<Option<(f32, Which)>>,
    drains: Vec<f32>,
}

impl Waters {
    pub(super) fn at(&self, at: usize) -> Option<(f64, Which)> {
        self.lying[at].map(|(surface, which)| (f64::from(surface), which))
    }

    pub(super) fn drains(&self, at: usize) -> f64 {
        f64::from(self.drains[at])
    }
}

/// Lays `land`'s waters on `heights`, cutting its rivers into them, wherever `kept` keeps nothing.
pub(super) fn lay(heights: &mut Field, land: &LandDef, kept: &Kept) -> Waters {
    let sea = land.sea.map(|sea| sea.level.0);
    let in_sea = |height: f64| sea.is_some_and(|sea| height < sea);
    if let Some(rivers) = land.rivers {
        for _ in 0..BREACH_ROUNDS {
            let filled = filled(heights, |at| in_sea(heights.values[at]) || kept.wet(at));
            breach(heights, &filled, rivers.deepest.0, kept);
        }
    }
    let filled = filled(heights, |at| in_sea(heights.values[at]) || kept.wet(at));
    let square_km = heights.spacing * heights.spacing / 1.0e6;
    let drains: Vec<f32> = flow(&filled)
        .into_iter()
        .map(|samples| (samples * square_km) as f32)
        .collect();
    let rivers = land
        .rivers
        .map(|rivers| cut_rivers(heights, &drains, rivers, sea, kept))
        .unwrap_or_default();
    let lakes = land.lakes.map(|lakes| lakes.deeper_than.0);
    let lying = (0..heights.len())
        .into_par_iter()
        .map(|at| {
            let height = heights.values[at];
            if let Some(sea) = sea.filter(|_| in_sea(height)) {
                return Some((sea as f32, Which::Sea));
            }
            let lake = lakes
                .filter(|&deeper_than| filled.values[at] - height > deeper_than)
                .map(|_| filled.values[at]);
            let river = rivers
                .get(at)
                .copied()
                .flatten()
                .map(|depth| height + depth);
            match (lake, river) {
                (Some(lake), Some(river)) if river > lake => Some((river as f32, Which::River)),
                (Some(lake), _) => Some((lake as f32, Which::Lake)),
                (None, Some(river)) => Some((river as f32, Which::River)),
                (None, None) => None,
            }
        })
        .collect();
    Waters { lying, drains }
}

/// The land with every hollow filled to where water would spill out of it, draining off its edges
/// and into the samples `drain` holds for (Barnes, Lehman and Mulla's priority flood), each filled
/// sample a hair above the one it drains to, so water runs off all of it. A sample the flood
/// raises fills from the one it spills from at once, ahead of the lowest still open, so the
/// hollows fill without passing through the queue by height (their improved variant).
fn filled(heights: &Field, drain: impl Fn(usize) -> bool + Sync) -> Field {
    let mut filled = Field {
        columns: heights.columns,
        rows: heights.rows,
        spacing: heights.spacing,
        values: heights.values.clone(),
    };
    let key = |height: f64| Reverse((height * 1000.0).round() as i64);
    let mut done: Vec<bool> = (0..filled.len())
        .into_par_iter()
        .map(|at| filled.on_edge(at) || drain(at))
        .collect();
    let mut open: BinaryHeap<_> = done
        .iter()
        .enumerate()
        .filter(|(_, done)| **done)
        .map(|(at, _)| (key(filled.values[at]), at))
        .collect();
    let mut pit = VecDeque::new();
    while let Some(at) = pit.pop_front().or_else(|| open.pop().map(|(_, at)| at)) {
        for beside in filled.neighbours(at) {
            if done[beside] {
                continue;
            }
            done[beside] = true;
            let spill = filled.values[at] + SPILL;
            if filled.values[beside] <= spill {
                filled.values[beside] = spill;
                pit.push_back(beside);
            } else {
                open.push((key(filled.values[beside]), beside));
            }
        }
    }
    filled
}

/// Drains every hollow of `heights` no deeper than `most` as a river would, by the canyon it cuts
/// through the hollow's rim (after Lindsay's least-cost breaching): from the hollow's lowest sample
/// along the way out that lies lowest, to the first sample lower than it outside the hollow, each
/// sample of the way cut a hair lower than the one before. Deeper hollows hold their lakes, and a
/// hollow with nothing lower past its rim, nowhere it could drain to, holds its lake too. `filled`
/// is the land filled as [`filled`] gives it; what `kept` keeps is never cut.
fn breach(heights: &mut Field, filled: &Field, most: f64, kept: &Kept) {
    let (hollow_of, count) = hollows(heights, filled);
    let mut bottoms: Vec<Option<usize>> = vec![None; count];
    for (at, hollow) in hollow_of.iter().enumerate() {
        if let Some(hollow) = *hollow {
            let bottom = &mut bottoms[hollow as usize];
            if bottom.is_none_or(|bottom| heights.values[at] < heights.values[bottom]) {
                *bottom = Some(at);
            }
        }
    }
    let bottoms = bottoms
        .into_iter()
        .enumerate()
        .filter_map(|(hollow, bottom)| bottom.map(|bottom| (hollow as u32, bottom)));
    for (hollow, bottom) in bottoms {
        let floor = heights.values[bottom];
        if filled.values[bottom] - floor > most {
            continue;
        }
        let Some(way) = way_out(heights, &hollow_of, hollow, bottom) else {
            continue;
        };
        let mut level = floor;
        for at in way {
            level -= SPILL;
            if heights.values[at] > level && !kept.holds(at) {
                heights.values[at] = level;
            }
        }
    }
}

/// Which hollow each sample lies in, numbered, none for samples that drain, and how many hollows
/// there are: the samples lying lower than where their water would spill, gathered where they
/// touch.
fn hollows(heights: &Field, filled: &Field) -> (Vec<Option<u32>>, usize) {
    let in_hollow = |at: usize| filled.values[at] - heights.values[at] > HOLLOW_LEAST;
    let mut hollow_of = vec![None; heights.len()];
    let mut count = 0u32;
    for start in 0..heights.len() {
        if hollow_of[start].is_some() || !in_hollow(start) {
            continue;
        }
        hollow_of[start] = Some(count);
        let mut open = vec![start];
        while let Some(at) = open.pop() {
            for beside in heights.neighbours(at) {
                if hollow_of[beside].is_none() && in_hollow(beside) {
                    hollow_of[beside] = Some(count);
                    open.push(beside);
                }
            }
        }
        count += 1;
    }
    (hollow_of, count as usize)
}

/// The way out of `hollow` from its lowest sample `bottom` that climbs least over the land, sample
/// by sample, to the first sample past the hollow lower than `bottom` or on the land's edge; none
/// where there is none.
fn way_out(
    heights: &Field,
    hollow_of: &[Option<u32>],
    hollow: u32,
    bottom: usize,
) -> Option<Vec<usize>> {
    use bevy::platform::collections::HashMap;
    let floor = heights.values[bottom];
    let cost_of = |at: usize| (heights.values[at] - floor).max(0.0) + WAY_LENGTH * heights.spacing;
    let key = |cost: f64| Reverse((cost * 1000.0).round() as i64);
    let mut came_from: HashMap<usize, usize> = HashMap::default();
    let mut best: HashMap<usize, f64> = HashMap::from_iter([(bottom, 0.0)]);
    let mut open = BinaryHeap::from([(key(0.0), bottom)]);
    while let Some((Reverse(_), at)) = open.pop() {
        let outside = hollow_of[at] != Some(hollow);
        if at != bottom && outside && (heights.values[at] < floor || heights.on_edge(at)) {
            let mut way = vec![at];
            let mut step = at;
            while let Some(&from) = came_from.get(&step) {
                if from == bottom {
                    break;
                }
                way.push(from);
                step = from;
            }
            way.reverse();
            return Some(way);
        }
        let here = best[&at];
        for beside in heights.neighbours(at) {
            let through = here + cost_of(beside);
            if best.get(&beside).is_none_or(|&known| through < known) {
                best.insert(beside, through);
                came_from.insert(beside, at);
                open.push((key(through), beside));
            }
        }
    }
    None
}

/// How many samples' rain runs through each sample, each running to its lowest neighbour on the
/// filled land.
fn flow(filled: &Field) -> Vec<f64> {
    let mut order: Vec<usize> = (0..filled.len()).collect();
    order.par_sort_unstable_by(|a, b| filled.values[*b].total_cmp(&filled.values[*a]));
    let mut flow = vec![1.0; filled.len()];
    for at in order {
        let lowest = filled
            .neighbours(at)
            .filter(|&beside| filled.values[beside] < filled.values[at])
            .min_by(|a, b| filled.values[*a].total_cmp(&filled.values[*b]));
        if let Some(lowest) = lowest {
            flow[lowest] += flow[at];
        }
    }
    flow
}

/// Cuts the rivers into `heights` wherever the land a sample drains passes what a river gathers,
/// each in a valley that widens up its sides, deeper the more it drains: canyons where a big
/// river crosses high ground. Never cuts below the sea, or into what `kept` keeps. Returns how
/// deep each sample's river runs over its bed, none where no river runs.
fn cut_rivers(
    heights: &mut Field,
    drains: &[f32],
    rivers: super::Rivers,
    sea: Option<f64>,
    kept: &Kept,
) -> Vec<Option<f64>> {
    let (columns, rows, spacing) = (heights.columns as i64, heights.rows as i64, heights.spacing);
    let gathers = f64::from(rivers.gathers.0);
    let mut cut = vec![0.0f64; heights.len()];
    let mut depth = vec![None; heights.len()];
    for at in 0..heights.len() {
        let drained = f64::from(drains[at]);
        if drained < gathers || sea.is_some_and(|sea| heights.values[at] < sea) {
            continue;
        }
        let strength = (drained / gathers).ln() + 1.0;
        depth[at] = Some(rivers.depth.0 * strength);
        let deepest = (rivers.cuts.0 * strength).min(rivers.deepest.0);
        let reach = (deepest / spacing * VALLEY_WIDENS).ceil().max(1.0) as i64;
        let (column, row) = (at as i64 % columns, at as i64 / columns);
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let (x, y) = (column + dx, row + dy);
                if x < 0 || y < 0 || x >= columns || y >= rows {
                    continue;
                }
                let off = ((dx * dx + dy * dy) as f64).sqrt() / (reach as f64 + 1.0);
                let wall = deepest * (1.0 - off).max(0.0).powf(VALLEY_WALL);
                let there = (y * columns + x) as usize;
                cut[there] = cut[there].max(wall);
            }
        }
    }
    for (at, cut) in cut.into_iter().enumerate() {
        if kept.holds(at) {
            continue;
        }
        let floor = sea.map_or(f64::MIN, |sea| sea.min(heights.values[at]));
        heights.values[at] = (heights.values[at] - cut).max(floor);
    }
    depth
}

/// How far above the sample it drains to a filled sample lies, so water runs off it, and how far
/// below where its water would spill a sample must lie to lie in a hollow rather than on a flat.
const SPILL: f64 = 1.0e-3;
const HOLLOW_LEAST: f64 = 0.1;
/// How many times hollows are drained, each round draining the hollows the last left within the
/// ones it drained, and how much a sample's length weighs on a way out against climbing a metre.
const BREACH_ROUNDS: usize = 3;
const WAY_LENGTH: f64 = 1.0e-3;
/// How far out a river's valley reaches for every metre it cuts down, in samples per sample, and
/// how its walls curve: past 1 they steepen near the river and flatten away from it.
const VALLEY_WIDENS: f64 = 2.5;
const VALLEY_WALL: f64 = 1.6;
