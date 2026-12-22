//! Where liquid lies on the land: the sea over what lies below its level, rivers along the valleys
//! the rain gathers into, cut down into the land as deep as their liquid runs strong, and lakes in
//! the hollows the land holds once the rivers are cut. Liquid is laid only where the ground holds
//! it: no dry sample beside a liquid lies under its surface, since the levels made finer carry a
//! surface on to the next dry sample and would stand it there as a wall.

use std::collections::{BTreeMap, BinaryHeap};

use noise::{Fbm, MultiFractal, NoiseFn, Perlin};
use radix_heap::RadixHeapMap;
use rayon::prelude::*;

use super::raise::past_share;
use super::{Field, Kept, SeededLand};
use crate::systems::liquid::LiquidId;

/// Which of the land's liquids lies on a sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Which {
    Sea,
    River,
    Lake,
}

impl Which {
    pub(super) const ALL: [Which; 3] = [Which::Sea, Which::River, Which::Lake];
}

/// The liquid `land` lays as `which`, none where it lays none.
pub(super) fn id_of(land: &SeededLand, which: Which) -> Option<LiquidId> {
    match which {
        Which::Sea => land.sea.map(|sea| sea.liquid),
        Which::River => land.rivers.map(|rivers| rivers.liquid),
        Which::Lake => land.lakes.map(|lakes| lakes.liquid),
    }
}

/// On each sample, the liquid over it, its surface's height and which liquid it is, and how many
/// square kilometres of land drain through it.
pub(super) struct Liquids {
    lying: Vec<Option<(f32, Which)>>,
    drains: Vec<f32>,
}

impl Liquids {
    pub(super) fn at(&self, at: usize) -> Option<(f64, Which)> {
        self.lying[at].map(|(surface, which)| (f64::from(surface), which))
    }

    pub(super) fn drains(&self, at: usize) -> f64 {
        f64::from(self.drains[at])
    }
}

/// Lays `land`'s liquids on `heights`, cutting its rivers into them, wherever `kept` keeps nothing;
/// `roughened` is the share of the height two samples lie apart by which the levels made finer
/// lift or lower the ground between them.
/// A river runs over the still liquid it stands higher than, a lake it is about to enter or the
/// sea over a bed cut under its level; lower than that, it has run into it.
pub(super) fn lay(heights: &mut Field, land: &SeededLand, kept: &Kept, roughened: f64) -> Liquids {
    let sea = land.sea.map(|sea| Sea::of(heights, kept, sea.level.0));
    let sea = sea.as_ref();
    let in_sea = |heights: &Field, at: usize| sea.is_some_and(|sea| sea.over(heights, kept, at));
    let into_sea = |heights: &Field, at: usize| in_sea(heights, at).then_some(heights.values[at]);
    let drained =
        |heights: &Field| Drained::of(heights, |at| kept.liquid(at).or(into_sea(heights, at)));
    if let Some(rivers) = land.rivers {
        let to_the_sea = Drained::of(heights, |at| into_sea(heights, at));
        breach(heights, &to_the_sea, sea, rivers.deepest.0, kept);
    }
    let breached = drained(heights);
    let square_km = heights.spacing * heights.spacing / 1.0e6;
    let drains: Vec<f32> = breached
        .gathered()
        .into_iter()
        .map(|samples| (samples * square_km) as f32)
        .collect();
    let planned = land.rivers.map(|rivers| {
        let down_to = breached.down_to(|at| {
            let hollow = breached.level[at] > heights.values[at];
            standing(heights, kept, sea, at).or(hollow.then_some(breached.level[at]))
        });
        let runoff = Runoff {
            drained: &breached,
            down_to: &down_to,
            drains: &drains,
        };
        cut_rivers(heights, &runoff, rivers, sea, kept, roughened)
    });
    let river = |at: usize| planned.as_ref().and_then(|planned| planned[at]);
    let lakes = land.lakes.map(|lakes| {
        let stands = Field {
            columns: heights.columns,
            rows: heights.rows,
            spacing: heights.spacing,
            values: (0..heights.len())
                .map(|at| river(at).unwrap_or(heights.values[at]))
                .collect(),
        };
        lake_levels(&stands, &drained(&stands).level, lakes.deeper_than.0)
    });
    let still: Vec<Option<(f64, Which)>> = (0..heights.len())
        .into_par_iter()
        .map(|at| {
            let over = |still: f64| river(at).is_none_or(|river| river <= still);
            if let Some(sea) = sea.filter(|sea| in_sea(heights, at) && over(sea.level)) {
                return Some((sea.level, Which::Sea));
            }
            let lake = lakes.as_ref().and_then(|lakes| lakes[at]);
            lake.filter(|lake| over(*lake))
                .map(|level| (level, Which::Lake))
        })
        .collect();
    let rivers = planned.map(|planned| banked(heights, &breached, planned, &still, kept));
    let lying = still
        .into_iter()
        .enumerate()
        .map(|(at, still)| {
            let river = rivers.as_ref().and_then(|rivers| rivers[at]);
            still
                .or(river.map(|river| (river, Which::River)))
                .map(|(surface, which)| (surface as f32, which))
        })
        .collect();
    Liquids { lying, drains }
}

/// Lifts the beds of the liquids `land` lays shoals in where their shoals lie: of each such
/// liquid's samples, the share its shoals' noise runs highest over, each toward a top under the
/// liquid's surface by no more than the shoals' rise, the nearer the higher among them the noise
/// runs, evenly from the rise to the surface, and by no more than that rise over the bed: so only
/// liquid already shallow holds banks near its surface, never a deep bed a tower. The liquid stands
/// as it stood and over every sample it stood over, so a river a sample wide runs on through its
/// shoals.
pub(super) fn shoal(heights: &mut Field, liquids: &Liquids, land: &SeededLand, kept: &Kept) {
    let liquids_shoals = [
        (Which::River, land.rivers.and_then(|rivers| rivers.shoals)),
        (Which::Lake, land.lakes.and_then(|lakes| lakes.shoals)),
    ];
    for (offset, (which, shoals)) in (0u32..).zip(liquids_shoals) {
        let Some(shoals) = shoals else {
            continue;
        };
        let noise = Fbm::<Perlin>::new(land.seed.wrapping_add(SHOAL_SEEDS + offset))
            .set_octaves(SHOAL_OCTAVES)
            .set_frequency(1.0 / shoals.across.0);
        let lying: Vec<(usize, f64, f64)> = (0..heights.len())
            .into_par_iter()
            .filter(|&at| !kept.shapes(at))
            .filter_map(|at| {
                let (surface, lies) = liquids.at(at)?;
                let (column, row) = (at % heights.columns, at / heights.columns);
                let place = [
                    column as f64 * heights.spacing,
                    row as f64 * heights.spacing,
                ];
                (lies == which).then(|| (at, surface, noise.get(place)))
            })
            .collect();
        let drawn: Vec<f64> = lying.iter().map(|&(_, _, drawn)| drawn).collect();
        let threshold = past_share(&drawn, f64::from(shoals.share));
        let mut picked: Vec<(usize, f64, f64)> = lying
            .into_iter()
            .filter(|&(_, _, drawn)| drawn > threshold)
            .collect();
        picked.sort_by(|a, b| a.2.total_cmp(&b.2));
        let count = picked.len() as f64;
        for (rank, (at, surface, _)) in picked.into_iter().enumerate() {
            let up = (rank + 1) as f64 / count;
            let bed = heights.values[at];
            let shoal = (surface - shoals.rise.0 * (1.0 - up)).min(bed + shoals.rise.0);
            heights.values[at] = bed.max(shoal);
        }
    }
}

/// The level of the lake over each sample, none where no lake lies. `stands` is the land with
/// every river at its surface, so a lake stands level with the river that leaves it: a hollow of
/// it that lies deeper than `deeper_than` at its deepest holds a lake, over all of it, its
/// shallows too, at the one `level` it spills at. The ground beside a lake then stands at its
/// surface or over it, and its shore is where its ground comes up through it.
fn lake_levels(stands: &Field, level: &[f64], deeper_than: f64) -> Vec<Option<f64>> {
    hollow_depths(stands, level)
        .into_iter()
        .zip(level)
        .map(|(deepest, level)| (deepest > deeper_than).then_some(*level))
        .collect()
}

/// The surface of the river over each sample once its banks hold it, none where none runs;
/// `planned` is where each would lie. In one pass down every river, the ground beside it that
/// holds no liquid (neither a river, nor `still` liquid, nor anything `kept`) is lifted to its
/// surface wherever it lies lower, a valley side cut too low or a bed left dry, so no river is
/// left without banks and none runs dry for want of them. Ground `kept` is never lifted: beside
/// such ground lying lower a river is held to its height, and where that leaves it next to no
/// liquid it runs none, its bed filled to the rivers beside it.
fn banked(
    heights: &mut Field,
    drained: &Drained,
    planned: Vec<Option<f64>>,
    still: &[Option<(f64, Which)>],
    kept: &Kept,
) -> Vec<Option<f64>> {
    let mut rivers = planned;
    for at in drained.downstream_first() {
        let Some(planned) = rivers[at] else {
            continue;
        };
        let kept_beside = heights
            .neighbours(at)
            .filter(|&beside| kept.holds(beside) && !kept.wet(beside))
            .map(|beside| heights.values[beside])
            .fold(f64::INFINITY, f64::min);
        let surface = planned.min(kept_beside);
        if surface - heights.values[at] < RIVER_LEAST {
            rivers[at] = None;
            heights.values[at] = heights
                .neighbours(at)
                .filter_map(|beside| rivers[beside])
                .fold(heights.values[at], f64::max);
            continue;
        }
        rivers[at] = Some(surface);
        for beside in heights.neighbours(at) {
            if rivers[beside].is_none() && still[beside].is_none() && !kept.holds(beside) {
                heights.values[beside] = heights.values[beside].max(surface);
            }
        }
    }
    rivers
}

/// Drains every hollow of `heights` no deeper than `most` as a river would, by the canyon it cuts
/// through the hollow's rim: each sample of the hollow holds every sample it drains through
/// under it, on down the way its liquid takes, until the land lies lower by itself. So a canyon
/// follows the valley the hollow spills into, never straight for the nearest low ground, and
/// cuts no deeper than the hollow was; and the hollows within a hollow drain with it. Deeper
/// hollows hold their lakes, and so does what lies under the liquid its way runs down to, a
/// deeper hollow's lake, the `sea` or liquid `kept`: no canyon drains under the liquid it ends in.
/// What `kept` keeps is never cut, and drains nothing through the land: the land is `drained` to
/// the sea by itself here, and only what still runs to kept liquid once it is ends there, where
/// a land that takes kept liquid for its way out sends whole rivers to it.
fn breach(heights: &mut Field, drained: &Drained, sea: Option<&Sea>, most: f64, kept: &Kept) {
    let deepest = hollow_depths(heights, &drained.level);
    let down_to = drained.down_to(|at| {
        let lake = (deepest[at] > most).then_some(drained.level[at]);
        standing(heights, kept, sea, at).or(lake)
    });
    let mut under = vec![f64::INFINITY; heights.len()];
    let mut cut = Vec::new();
    for at in drained.downstream_first().rev() {
        let ground = heights.values[at];
        let drains =
            deepest[at] > 0.0 && deepest[at] <= most && ground >= down_to[at] && !kept.holds(at);
        let level = if drains {
            under[at].min(ground)
        } else {
            under[at]
        };
        if level > ground {
            continue;
        }
        if !kept.holds(at) {
            heights.values[at] = level;
            cut.push(at);
        }
        if let Some(to) = drained.to(at) {
            under[to] = under[to].min(level);
        }
    }
    for at in cut {
        let floor = heights.values[at];
        let corners = drained.to(at).and_then(|to| heights.corners(at, to));
        if let Some(corner) = open_corner(heights, corners, floor, kept) {
            heights.values[corner] = floor;
        }
    }
}

/// The one of `corners`, the two samples beside a step liquid takes across a corner, to open for
/// it at `floor`, the level it steps down from: the lower, of those `kept` doesn't keep; none
/// where the step crosses no corner, or one of them lies no higher than the floor already. Made
/// finer, the ground between two samples that touch at a corner takes after the two beside them
/// as much as after them, so a canyon or a river stepping between walls stands dammed at every
/// such step, a chain of pits, unless one of the two is opened for it.
fn open_corner(
    heights: &Field,
    corners: Option<[usize; 2]>,
    floor: f64,
    kept: &Kept,
) -> Option<usize> {
    let corners = corners?;
    if corners
        .iter()
        .any(|&corner| heights.values[corner] <= floor)
    {
        return None;
    }
    corners
        .into_iter()
        .filter(|&corner| !kept.holds(corner))
        .min_by(|&a, &b| heights.values[a].total_cmp(&heights.values[b]))
}

/// The level of the liquid standing over a sample whatever the land round it does: liquid `kept`
/// there, or the `sea` over ground under its level.
fn standing(heights: &Field, kept: &Kept, sea: Option<&Sea>, at: usize) -> Option<f64> {
    kept.liquid(at).or(sea
        .filter(|sea| sea.over(heights, kept, at))
        .map(|sea| sea.level))
}

/// The land's sea: its `level`, and which of the samples the kept ground shapes it reaches.
struct Sea {
    level: f64,
    reaches: Vec<bool>,
}

impl Sea {
    /// The sea at `level` over `heights`: it lies over the land's own ground under its level,
    /// and from there over the ground under it that it reaches where the `kept` ground shapes
    /// the land, the ground kept and the land blended into it. A pit the area digs under the
    /// sea's level inland lies apart from it, as the bed of whatever liquid the land lays round
    /// it.
    fn of(heights: &Field, kept: &Kept, level: f64) -> Sea {
        let under = |at: usize| heights.values[at] < level;
        let mut reaches = vec![false; heights.len()];
        let mut frontier: Vec<usize> = (0..heights.len())
            .filter(|&at| under(at) && !kept.shapes(at))
            .collect();
        for &at in &frontier {
            reaches[at] = true;
        }
        while let Some(at) = frontier.pop() {
            for beside in heights.neighbours(at) {
                if !reaches[beside] && under(beside) {
                    reaches[beside] = true;
                    frontier.push(beside);
                }
            }
        }
        Sea { level, reaches }
    }

    /// Whether the sea lies over a sample: the land's own ground under its level, as low as it
    /// lies now, or ground the kept ground shapes under it that the sea reaches.
    fn over(&self, heights: &Field, kept: &Kept, at: usize) -> bool {
        heights.values[at] < self.level && (!kept.shapes(at) || self.reaches[at])
    }
}

/// Cuts the rivers into `heights` wherever the land a sample drains passes what a river gathers,
/// and returns the surface each would lie at, none where no river runs. A river is laid by its
/// surface. Where the land stands high over the liquid it runs down to (the sea, a lake, liquid
/// `kept`) its bed lies its whole cut under the land, deeper the more it drains: canyons where a
/// big river crosses high ground. The lower the land lies over that liquid the less of its cut it
/// cuts, and never to that liquid's level, so it crosses a lowland in a shallow valley rather than
/// level with the sea far inland. Where land beside it that holds no liquid lies lower, it is cut
/// down to that. And its surface falls all its way: never under the surface it runs to as the
/// land is `drained`, so rivers meet level, and a river meets a lake or the sea level too. Its
/// bed lies as deep under its surface as its liquid runs, in a valley that widens up its sides;
/// nothing `kept` is cut, and no river runs over it. Where it steps across a corner it runs
/// through one of the two samples beside the step as well, at the level it steps down from (see
/// [`open_corner`]). The ground beside a river is cut to a valley floor low enough over its
/// surface that the levels made finer, which lift the ground between two samples by up to
/// `roughened` of how far they lie apart in height, leave the river [`RIVER_KEEPS`] of its depth
/// all along: under banks standing high over it they would dam it into pools. The floor rises as
/// much again over the samples beyond those ([`FLOOR_REACH`]).
fn cut_rivers(
    heights: &mut Field,
    runoff: &Runoff,
    rivers: super::Rivers,
    sea: Option<&Sea>,
    kept: &Kept,
    roughened: f64,
) -> Vec<Option<f64>> {
    let Runoff {
        drained,
        down_to,
        drains,
    } = *runoff;
    let (columns, rows, spacing) = (heights.columns as i64, heights.rows as i64, heights.spacing);
    let gathers = f64::from(rivers.gathers.0);
    let in_sea = |at: usize| sea.is_some_and(|sea| sea.over(heights, kept, at));
    let strength = |at: usize| (f64::from(drains[at]) / gathers).ln() + 1.0;
    let depth = |at: usize| rivers.depth.0 * strength(at);
    let runs: Vec<bool> = (0..heights.len())
        .into_par_iter()
        .map(|at| f64::from(drains[at]) >= gathers && !in_sea(at) && !kept.holds(at))
        .collect();
    let downstream_first: Vec<usize> = drained.downstream_first().filter(|&at| runs[at]).collect();

    let mut surfaces = vec![None; heights.len()];
    for &at in &downstream_first {
        let ground = heights.values[at];
        let over = ground - down_to[at];
        let own = if over > 0.0 {
            let cut = (rivers.cuts.0 * strength(at)).min(rivers.deepest.0) - depth(at);
            down_to[at] + over * (-cut.max(0.0) / over).exp()
        } else {
            ground
        };
        let banks = heights
            .neighbours(at)
            .filter(|&beside| {
                let ground = heights.values[beside];
                !runs[beside]
                    && !in_sea(beside)
                    && !kept.wet(beside)
                    && drained.level[beside] <= ground
            })
            .map(|beside| heights.values[beside])
            .fold(f64::INFINITY, f64::min);
        let runs_to = drained.to(at).map_or(f64::NEG_INFINITY, |to| {
            surfaces[to].unwrap_or(down_to[to].max(heights.values[to]))
        });
        surfaces[at] = Some(own.min(banks).max(runs_to));
    }
    let mut opened = BTreeMap::new();
    for &at in &downstream_first {
        let corners = drained.to(at).and_then(|to| heights.corners(at, to));
        let holds_liquid = |corner: usize| {
            let ground = heights.values[corner];
            surfaces[corner].is_some()
                || in_sea(corner)
                || kept.wet(corner)
                || drained.level[corner] > ground
        };
        if corners.is_some_and(|corners| corners.into_iter().any(holds_liquid)) {
            continue;
        }
        if let Some(corner) = open_corner(heights, corners, f64::NEG_INFINITY, kept) {
            surfaces[corner] = surfaces[at];
            opened.insert(corner, at);
        }
    }

    let runs_deep = |at: usize| depth(opened.get(&at).copied().unwrap_or(at));
    let bed = |heights: &Field, at: usize| {
        let surface: Option<f64> = surfaces[at];
        surface.map(|surface| heights.values[at].min(surface - runs_deep(at)))
    };
    let mut cut = vec![0.0f64; heights.len()];
    let floor_rises = (RIVER_KEEPS / roughened - 1.0).max(0.0);
    for &at in downstream_first.iter().chain(opened.keys()) {
        let (column, row) = (at as i64 % columns, at as i64 / columns);
        if let Some(surface) = surfaces[at].filter(|_| floor_rises.is_finite()) {
            let rises = floor_rises * runs_deep(at);
            for dy in -FLOOR_REACH..=FLOOR_REACH {
                for dx in -FLOOR_REACH..=FLOOR_REACH {
                    let (x, y) = (column + dx, row + dy);
                    if x < 0 || y < 0 || x >= columns || y >= rows {
                        continue;
                    }
                    let there = (y * columns + x) as usize;
                    if surfaces[there].is_none() {
                        let floor = surface + rises * dx.abs().max(dy.abs()) as f64;
                        cut[there] = cut[there].max(heights.values[there] - floor);
                    }
                }
            }
        }
        let deepest = bed(heights, at).map_or(0.0, |bed| heights.values[at] - bed);
        if deepest <= 0.0 {
            continue;
        }
        let reach = (deepest / spacing * VALLEY_WIDENS).ceil().max(1.0) as i64;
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
    for (at, cut) in cut.iter().enumerate() {
        if let Some(bed) = bed(heights, at) {
            heights.values[at] = bed;
        } else if !kept.holds(at) {
            let floor = sea.map_or(f64::MIN, |sea| sea.level.min(heights.values[at]));
            heights.values[at] = (heights.values[at] - cut).max(floor);
        }
    }
    surfaces
}

/// How the land.s liquid runs off it, which its rivers are laid along: how the land is `drained`,
/// the level of the liquid each sample's liquid runs `down_to`, and how many square kilometres of
/// land each sample `drains`.
#[derive(Clone, Copy)]
struct Runoff<'a> {
    drained: &'a Drained,
    down_to: &'a [f64],
    drains: &'a [f32],
}

/// How deep the hollow each sample lies in lies at its deepest, nothing where it lies in none: a
/// hollow is the samples lying under the `level` their liquid would spill at, gathered where they
/// touch.
fn hollow_depths(heights: &Field, level: &[f64]) -> Vec<f64> {
    let depth = |at: usize| level[at] - heights.values[at];
    let mut deepest = vec![0.0; heights.len()];
    let mut seen = vec![false; heights.len()];
    let mut hollow = Vec::new();
    for start in 0..heights.len() {
        if seen[start] || depth(start) <= 0.0 {
            continue;
        }
        seen[start] = true;
        hollow.clear();
        hollow.push(start);
        let mut gathered = 0;
        while let Some(&at) = hollow.get(gathered) {
            gathered += 1;
            for beside in heights.neighbours(at) {
                if !seen[beside] && depth(beside) > 0.0 {
                    seen[beside] = true;
                    hollow.push(beside);
                }
            }
        }
        let deepest_here = hollow.iter().map(|&at| depth(at)).fold(0.0, f64::max);
        for &at in &hollow {
            deepest[at] = deepest_here;
        }
    }
    deepest
}

/// The land as its liquid drains off it: the sample each sample's liquid runs to, none for the
/// samples it leaves the land at, every sample in an order that has it after the one it runs to,
/// and the `level` liquid stands at over each sample before it runs on, its own height unless it
/// lies in a hollow.
struct Drained {
    downstream_first: Vec<u32>,
    runs_to: Vec<Option<u32>>,
    level: Vec<f64>,
}

impl Drained {
    /// How `heights` drain off their edges and into the samples `drain` gives a level for, the
    /// level of the liquid standing there: the land is flooded from there inward, its lowest
    /// sample yet reached first, and a sample drains to the one it was reached from (Barnes,
    /// Lehman and Mulla's priority flood, taking each sample by its own height as Soille's
    /// carving does). The flood passes a rim only once nothing lower is left to take, so a
    /// hollow's level is exactly the lowest pass out of it, and in a hollow a sample drains along
    /// the line the flood came down into it by, the lowest there is. Standing liquid takes its
    /// turn at its surface, not at the ground under it: taken at its floor, a lake would drain
    /// all the land round it that lies lower than its shore before that land's own way out.
    fn of(heights: &Field, drain: impl Fn(usize) -> Option<f64> + Sync) -> Drained {
        let mut level = heights.values.clone();
        let mut reached = vec![false; heights.len()];
        let roots: Vec<(usize, f64)> = (0..heights.len())
            .into_par_iter()
            .filter_map(|at| {
                let ground = heights.values[at];
                let stands = drain(at).or(heights.on_edge(at).then_some(ground))?;
                Some((at, stands.max(ground)))
            })
            .collect();
        for &(at, stands) in &roots {
            reached[at] = true;
            level[at] = stands;
        }
        // A root with only roots round it reaches nothing and nothing runs to it, so it takes no
        // turn in the flood: of the sea, that is all but its shore, and the queue holds only the
        // front the flood spreads from.
        let (front, enclosed): (Vec<_>, Vec<_>) = roots
            .into_par_iter()
            .partition(|&(at, _)| heights.neighbours(at).any(|beside| !reached[beside]));
        let mut downstream_first = Vec::with_capacity(heights.len());
        downstream_first.extend(enclosed.iter().map(|&(at, _)| at as u32));
        let mut open = FloodQueue::default();
        for (at, stands) in front {
            open.push(stands, at);
        }
        let mut runs_to = vec![None; heights.len()];
        while let Some(at) = open.pop() {
            downstream_first.push(at as u32);
            for beside in heights.neighbours(at) {
                if reached[beside] {
                    continue;
                }
                reached[beside] = true;
                runs_to[beside] = Some(at as u32);
                level[beside] = level[beside].max(level[at]);
                open.push(heights.values[beside], beside);
            }
        }
        Drained {
            downstream_first,
            runs_to,
            level,
        }
    }

    fn to(&self, at: usize) -> Option<usize> {
        self.runs_to[at].map(|to| to as usize)
    }

    fn downstream_first(&self) -> impl DoubleEndedIterator<Item = usize> {
        self.downstream_first.iter().map(|&at| at as usize)
    }

    /// The level of the liquid each sample's liquid runs down to: `stands` where liquid stands over
    /// a sample of its way, the sea, a lake or liquid kept, and the ground it leaves the land
    /// over where it meets none.
    fn down_to(&self, stands: impl Fn(usize) -> Option<f64>) -> Vec<f64> {
        let mut down_to = vec![0.0; self.level.len()];
        for at in self.downstream_first() {
            down_to[at] =
                stands(at).unwrap_or_else(|| self.to(at).map_or(self.level[at], |to| down_to[to]));
        }
        down_to
    }

    /// How many samples' rain runs through each sample.
    fn gathered(&self) -> Vec<f64> {
        let mut gathered = vec![1.0; self.level.len()];
        for at in self.downstream_first().rev() {
            if let Some(to) = self.to(at) {
                gathered[to] += gathered[at];
            }
        }
        gathered
    }
}

/// The samples a flood has reached and has yet to take, lowest first and of two alike the
/// later in the field, each ordered by its height exactly, since a height rounded to be ordered
/// would let a sample be taken ahead of a lower one. The flood mostly climbs, taking samples no
/// lower than the one before, which a radix heap queues cheaply; what it reaches lower than that,
/// down into a hollow, waits apart and is taken first.
#[derive(Default)]
struct FloodQueue {
    climbing: RadixHeapMap<u128, ()>,
    descending: BinaryHeap<u128>,
}

impl FloodQueue {
    fn push(&mut self, height: f64, at: usize) {
        let turn = turn_of(height, at);
        if self.climbing.top().is_some_and(|taken| turn > taken) {
            self.descending.push(turn);
        } else {
            self.climbing.push(turn, ());
        }
    }

    fn pop(&mut self) -> Option<usize> {
        let turn =
            (self.descending.pop()).or_else(|| self.climbing.pop().map(|(turn, ())| turn))?;
        Some(turn as u64 as usize)
    }
}

/// Where a sample `height` high at `at` takes its turn in a [`FloodQueue`], the greatest first.
fn turn_of(height: f64, at: usize) -> u128 {
    let bits = height.to_bits();
    let ascending = if bits >> 63 == 1 {
        !bits
    } else {
        bits | 1 << 63
    };
    (u128::from(!ascending) << 64) | at as u128
}

/// The least liquid a river runs: a river held lower than this over its bed runs dry.
const RIVER_LEAST: f64 = 0.05;
/// The share of its depth a river keeps wherever the levels made finer roughen its bed most.
const RIVER_KEEPS: f64 = 0.5;
/// How many samples out from a river its valley's floor reaches. The levels made finer lay the
/// ground between two samples by the four along their line, so a wall standing right beyond the
/// samples beside a river pulls the ground between the river and them under its liquid, which
/// then lies to them all round, in squares.
const FLOOR_REACH: i64 = 2;
/// How far out a river's valley reaches for every metre it cuts down, in samples per sample, and
/// how its walls curve: past 1 they steepen near the river and flatten away from it.
const VALLEY_WIDENS: f64 = 2.5;
const VALLEY_WALL: f64 = 1.6;

/// Where the noises that lay each liquid's shoals take their seeds from the land's, and how many
/// octaves each draws: enough that the shoals gather in stretches with ragged edges.
const SHOAL_SEEDS: u32 = 96;
const SHOAL_OCTAVES: usize = 4;
