//! Which way liquid runs: how its surface falls along itself, read across the steps its levels
//! are kept in and round the bends of its banks, so the gentlest river tells its way downstream.

use bevy::math::Vec2;

use crate::core::units::Meters;

/// How the liquid of a lattice of points falls, read once for the whole lattice and asked of each
/// point.
pub struct LiquidFalls {
    cells: Cells,
    /// How many points across a cell is.
    side: usize,
    /// How each wet cell falls, none on dry ground; empty where no liquid of the lattice falls.
    falls: Vec<Option<Vec2>>,
    /// Which cells lie near enough to a step for their liquid to fall at all.
    near: Vec<bool>,
}

impl LiquidFalls {
    /// Reads how the liquid falls on a lattice `columns` across. `levels` say of each point, row
    /// by row, how high the liquid stands there, in metres, none on dry ground; the points lie
    /// `spacing` apart. A level is kept in steps, so a gentle river stands as a flight of flat
    /// reaches: its surface is taken to slope evenly along each reach, the way the liquid runs
    /// through it, from the step above it down to the step below, sought as far along the liquid
    /// as [`FALL_REACH`] and never across dry ground. A river so falls evenly along its whole
    /// run, along its banks, and still liquid doesn't fall at all.
    pub fn read(levels: &[Option<f64>], columns: usize, spacing: Meters) -> LiquidFalls {
        let rows = levels.len().checked_div(columns).unwrap_or(0);
        let side = fall_cell(spacing);
        let cells = Cells {
            across: columns.div_ceil(side),
            down: rows.div_ceil(side),
        };
        let (lowest, highest) = levels
            .iter()
            .flatten()
            .fold((f64::MAX, f64::MIN), |(lowest, highest), level| {
                (lowest.min(*level), highest.max(*level))
            });
        if highest - lowest <= SAME_REACH {
            return LiquidFalls::still(cells, side);
        }
        let stands: Vec<Option<f64>> = if side == 1 {
            levels.to_vec()
        } else {
            (0..cells.across * cells.down)
                .map(|at| {
                    let (first_column, first_row) =
                        (at % cells.across * side, at / cells.across * side);
                    // A cell stands as high as its highest point, never between two reaches.
                    (first_row..(first_row + side).min(rows))
                        .flat_map(|row| {
                            (first_column..(first_column + side).min(columns))
                                .filter_map(move |column| levels[row * columns + column])
                        })
                        .reduce(f64::max)
                })
                .collect()
        };
        let stepping = cells.stepping(&stands);
        if stepping.is_empty() {
            return LiquidFalls::still(cells, side);
        }
        // Liquid falls only where a reach ends in a step, as far round it as the evening spreads
        // the slope: everywhere else it stands level, and its cells are left as they are.
        let near = cells.near(&stepping, fall_reach(spacing) + FALL_EVENED + 1);
        let reach = fall_reach(spacing) as u32 * STRAIGHT;
        let below = cells.steps(&stands, &stepping, reach, |here, there| here - there);
        let above = cells.steps(&stands, &stepping, reach, |here, there| there - here);
        let falling: Vec<(usize, f64)> = (0..stands.len())
            .filter(|&at| near[at])
            .filter_map(|at| Some((at, stands[at]?)))
            .collect();
        let mut sloped = stands;
        for &(at, level) in &falling {
            let (to_below, to_above) = (
                below.get(at).map_or(reach, |step| step.away),
                above.get(at).map_or(reach, |step| step.away),
            );
            if let Some(rise) = above.get(at).or(below.get(at)).map(|step| step.high) {
                sloped[at] = Some(level + rise * to_below as f64 / (to_below + to_above) as f64);
            }
        }
        for _ in 0..FALL_EVENED {
            let evened: Vec<f64> = falling
                .iter()
                .map(|&(at, _)| {
                    let here = sloped[at].expect("a wet cell");
                    let (sum, count) = STRAIGHT_AROUND
                        .into_iter()
                        .filter_map(|way| sloped[cells.toward(at, way)?])
                        .fold((here, 1.0), |(sum, count), level| {
                            (sum + level, count + 1.0)
                        });
                    sum / count
                })
                .collect();
            for (&(at, _), level) in falling.iter().zip(evened) {
                sloped[at] = Some(level);
            }
        }
        let cell = spacing.0 * side as f64;
        let mut falls: Vec<Option<Vec2>> = sloped
            .iter()
            .map(|level| level.map(|_| Vec2::ZERO))
            .collect();
        for &(at, _) in &falling {
            falls[at] = {
                let here = sloped[at].expect("a wet cell");
                let held =
                    |way: (isize, isize)| cells.toward(at, way).and_then(|there| sloped[there]);
                let along = |ahead: (isize, isize), behind: (isize, isize)| match (
                    held(ahead),
                    held(behind),
                ) {
                    (Some(ahead), Some(behind)) => (behind - ahead) / (2.0 * cell),
                    (Some(ahead), None) => (here - ahead) / cell,
                    (None, Some(behind)) => (behind - here) / cell,
                    (None, None) => 0.0,
                };
                Some(Vec2::new(
                    along((1, 0), (-1, 0)) as f32,
                    along((0, 1), (0, -1)) as f32,
                ))
            };
        }
        LiquidFalls {
            cells,
            side,
            falls,
            near,
        }
    }

    /// How the liquid falls at the point `column`, `row` of the lattice, in metres a metre toward
    /// east and south. A dry point beside the liquid falls as the liquid next to it.
    pub fn at(&self, column: usize, row: usize) -> Vec2 {
        if self.falls.is_empty() {
            return Vec2::ZERO;
        }
        let among = (Vec2::new(column as f32, row as f32) + 0.5) / self.side as f32 - 0.5;
        let first = among.floor();
        let share = among - first;
        let (fall, weight) = [(0, 0), (1, 0), (0, 1), (1, 1)]
            .into_iter()
            .filter_map(|(right, below)| {
                let cell = self
                    .cells
                    .at(first.x as isize + right, first.y as isize + below)?;
                let weight = (if right == 1 { share.x } else { 1.0 - share.x })
                    * (if below == 1 { share.y } else { 1.0 - share.y });
                Some((self.falls[cell]? * weight, weight))
            })
            .fold((Vec2::ZERO, 0.0), |(fall, weight), (held, share)| {
                (fall + held, weight + share)
            });
        if weight > 0.0 {
            fall / weight
        } else {
            Vec2::ZERO
        }
    }

    /// How the liquid falls at each of `columns` × `rows` points of the lattice from `first`,
    /// row by row, as [`LiquidFalls::at`] tells each.
    pub fn block(&self, first: (usize, usize), columns: usize, rows: usize) -> Vec<Vec2> {
        let mut falls = vec![Vec2::ZERO; columns * rows];
        if self.falls.is_empty() {
            return falls;
        }
        // A point reads the cells whose middles lie round it, so only those beside a cell near a
        // step may fall.
        let mut read = vec![false; falls.len()];
        let side = self.side;
        for cell in (0..self.near.len()).filter(|&cell| self.near[cell]) {
            let (column, row) = (cell % self.cells.across, cell / self.cells.across);
            let span = |at: usize, first: usize, count: usize| {
                let to = ((at + 2) * side).saturating_sub(first).min(count);
                (at.saturating_sub(1) * side).saturating_sub(first).min(to)..to
            };
            for y in span(row, first.1, rows) {
                read[y * columns..(y + 1) * columns][span(column, first.0, columns)].fill(true);
            }
        }
        for (at, fall) in falls.iter_mut().enumerate() {
            if read[at] {
                *fall = self.at(first.0 + at % columns, first.1 + at / columns);
            }
        }
        falls
    }

    /// Liquid that falls nowhere.
    fn still(cells: Cells, side: usize) -> LiquidFalls {
        LiquidFalls {
            cells,
            side,
            falls: Vec::new(),
            near: Vec::new(),
        }
    }
}

/// How many points round a block of the lattice the fall at the block's points is read from, the
/// points lying `spacing` apart: a block read with this margin falls as its neighbours do where
/// they meet.
pub fn fall_margin(spacing: Meters) -> usize {
    (fall_reach(spacing) + FALL_EVENED + 2) * fall_cell(spacing)
}

/// How far along the liquid the steps above and below a reach are sought.
const FALL_REACH: Meters = Meters(64.0);

/// How wide the cells are that the liquid is read in: a few across a brook.
const FALL_CELL: Meters = Meters(2.0);

/// How many times the sloped surface is evened out with the cells beside it, which rounds off
/// the corners the grid leaves in it.
const FALL_EVENED: usize = 6;

/// How much lower a cell must stand than the one beside it to lie on another reach, in metres:
/// more than rounding leaves between two cells of one reach.
const SAME_REACH: f64 = 1e-4;

/// What a step straight to the cell beside costs, and one cornerwise.
const STRAIGHT: u32 = 10;
const CORNERWISE: u32 = 14;

/// The ways to the cells straight beside a cell.
const STRAIGHT_AROUND: [(isize, isize); 4] = [(0, -1), (-1, 0), (1, 0), (0, 1)];

/// The ways to the cells round a cell, each with what the step costs.
const AROUND: [((isize, isize), u32); 8] = [
    ((-1, -1), CORNERWISE),
    ((0, -1), STRAIGHT),
    ((1, -1), CORNERWISE),
    ((-1, 0), STRAIGHT),
    ((1, 0), STRAIGHT),
    ((-1, 1), CORNERWISE),
    ((0, 1), STRAIGHT),
    ((1, 1), CORNERWISE),
];

/// How many points across a cell is where the points lie `spacing` apart.
fn fall_cell(spacing: Meters) -> usize {
    ((FALL_CELL.0 / spacing.0).round() as usize).max(1)
}

/// How many cells along the liquid a reach's steps are sought.
fn fall_reach(spacing: Meters) -> usize {
    (FALL_REACH.0 / (spacing.0 * fall_cell(spacing) as f64)).ceil() as usize
}

/// A step in the liquid's level as a cell on a reach knows it: how far along the reach it lies,
/// in the costs of the way there, and how high it is, in metres.
#[derive(Clone, Copy)]
struct Step {
    away: u32,
    high: f64,
}

/// The nearest step each cell's reach ends in, none for most: kept as zeroes for none, which
/// cost nothing to set aside for every cell.
struct Nearest {
    /// How far along the reach the step lies, one more, or none for 0.
    away: Vec<u32>,
    high: Vec<f64>,
}

impl Nearest {
    fn new(cells: usize) -> Nearest {
        Nearest {
            away: vec![0; cells],
            high: vec![0.0; cells],
        }
    }

    fn get(&self, at: usize) -> Option<Step> {
        self.away[at].checked_sub(1).map(|away| Step {
            away,
            high: self.high[at],
        })
    }

    fn set(&mut self, at: usize, step: Step) {
        self.away[at] = step.away + 1;
        self.high[at] = step.high;
    }
}

/// The cells the liquid is read in, row by row.
struct Cells {
    across: usize,
    down: usize,
}

impl Cells {
    fn at(&self, column: isize, row: isize) -> Option<usize> {
        (column >= 0 && row >= 0 && (column as usize) < self.across && (row as usize) < self.down)
            .then(|| row as usize * self.across + column as usize)
    }

    fn toward(&self, at: usize, way: (isize, isize)) -> Option<usize> {
        self.at(
            (at % self.across) as isize + way.0,
            (at / self.across) as isize + way.1,
        )
    }

    /// The cells whose liquid stands off the liquid of a cell beside them, by more than cells of
    /// one reach differ: where reaches end.
    fn stepping(&self, stands: &[Option<f64>]) -> Vec<usize> {
        (0..stands.len())
            .filter(|&at| {
                stands[at].is_some_and(|here| {
                    self.beside(at).any(|(there, _)| {
                        stands[there].is_some_and(|there| (there - here).abs() > SAME_REACH)
                    })
                })
            })
            .collect()
    }

    /// Which cells lie no more than `within` cells across or down from any of `cells`.
    fn near(&self, cells: &[usize], within: usize) -> Vec<bool> {
        let mut along_rows = vec![false; self.across * self.down];
        for &at in cells {
            let (column, row) = (at % self.across, at / self.across);
            let first = row * self.across + column.saturating_sub(within);
            let last = row * self.across + (column + within).min(self.across - 1);
            along_rows[first..=last].fill(true);
        }
        let mut near = vec![false; along_rows.len()];
        for column in 0..self.across {
            let at = |row: usize| row * self.across + column;
            let mut since: Option<usize> = None;
            for row in 0..self.down {
                since = if along_rows[at(row)] {
                    Some(0)
                } else {
                    since.map(|since| since + 1)
                };
                near[at(row)] = since.is_some_and(|since| since <= within);
            }
            since = None;
            for row in (0..self.down).rev() {
                since = if along_rows[at(row)] {
                    Some(0)
                } else {
                    since.map(|since| since + 1)
                };
                near[at(row)] |= since.is_some_and(|since| since <= within);
            }
        }
        near
    }

    /// The cells round `at`, each with what the step to it costs.
    fn beside(&self, at: usize) -> impl Iterator<Item = (usize, u32)> + '_ {
        let (column, row) = ((at % self.across) as isize, (at / self.across) as isize);
        AROUND
            .into_iter()
            .filter_map(move |(way, cost)| Some((self.at(column + way.0, row + way.1)?, cost)))
    }

    /// The nearest step each wet cell's reach ends in, no farther along the reach than `reach`:
    /// a step is where the liquid beside a cell stands `drop(here, there)` off it, by more than
    /// cells of one reach differ.
    fn steps(
        &self,
        stands: &[Option<f64>],
        stepping: &[usize],
        reach: u32,
        drop: impl Fn(f64, f64) -> f64,
    ) -> Nearest {
        let mut nearest = Nearest::new(stands.len());
        // Every step along the reach costs more than nothing, so the cells are taken up in order
        // of how far they lie, a list of them for each distance up to the reach, the nearer cell
        // of two as far first.
        let mut open: Vec<Vec<usize>> = vec![Vec::new(); reach as usize + 1];
        for &at in stepping {
            let Some(here) = &stands[at] else {
                continue;
            };
            let step = self
                .beside(at)
                .filter_map(|(there, cost)| Some((drop(*here, stands[there]?), cost)))
                .filter(|(high, _)| *high > SAME_REACH)
                .min_by_key(|(_, cost)| *cost);
            if let Some((high, cost)) = step {
                nearest.set(
                    at,
                    Step {
                        away: cost / 2,
                        high,
                    },
                );
                if let Some(open) = open.get_mut((cost / 2) as usize) {
                    open.push(at);
                }
            }
        }
        for away in 0..=reach {
            let mut taken = std::mem::take(&mut open[away as usize]);
            taken.sort_unstable();
            for at in taken {
                let Some(step) = nearest.get(at).filter(|step| step.away == away) else {
                    continue;
                };
                let Some(here) = stands[at] else {
                    continue;
                };
                for (there, cost) in self.beside(at) {
                    let on = away + cost;
                    let same =
                        stands[there].is_some_and(|level| (level - here).abs() <= SAME_REACH);
                    if !same
                        || on > reach
                        || nearest.get(there).is_some_and(|known| known.away <= on)
                    {
                        continue;
                    }
                    nearest.set(
                        there,
                        Step {
                            away: on,
                            high: step.high,
                        },
                    );
                    open[on as usize].push(there);
                }
            }
        }
        nearest
    }
}
