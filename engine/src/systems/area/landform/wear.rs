//! Weather wearing the land down: rain washing its slopes into its valleys, and frost bringing
//! down what stands steeper than loose ground rests.

use rayon::prelude::*;

use super::{Field, SeededLand};
use crate::core::math::Rng;
use crate::core::units::Degrees;

/// Wears `land` as rain does, by drops that each run downhill from a place of their own, picking
/// up what they can carry where they speed up and dropping it where they slow or reach the sea, so
/// slopes gully and valleys fill with what washed off them (after Beyer, 2015). The drops fall
/// block by block, each block's from its own seed, and blocks too far apart for their drops to
/// meet fall at once, so the land wears alike however many threads wear it.
pub(super) fn by_rain(land: &mut Field, design: &SeededLand) {
    if land.columns < 3 || land.rows < 3 {
        return;
    }
    let sea = design.sea.map(|sea| sea.level.0);
    let rain = f64::from(design.wear.rain);
    let (last_x, last_y) = (land.columns - 2, land.rows - 2);
    let (blocks_x, blocks_y) = (last_x.div_ceil(RAIN_BLOCK), last_y.div_ceil(RAIN_BLOCK));
    for colour in 0..4 {
        let worn: Vec<(usize, usize, Field)> = (0..blocks_x * blocks_y)
            .into_par_iter()
            .filter(|block| (block % blocks_x) % 2 + 2 * ((block / blocks_x) % 2) == colour)
            .map(|block| {
                let (from_x, from_y) = (
                    (block % blocks_x) * RAIN_BLOCK,
                    (block / blocks_x) * RAIN_BLOCK,
                );
                let (to_x, to_y) = (
                    (from_x + RAIN_BLOCK).min(last_x),
                    (from_y + RAIN_BLOCK).min(last_y),
                );
                let (left, top) = (
                    from_x.saturating_sub(DROP_REACH),
                    from_y.saturating_sub(DROP_REACH),
                );
                let mut window = land.window(
                    left,
                    top,
                    (to_x + DROP_REACH).min(land.columns),
                    (to_y + DROP_REACH).min(land.rows),
                );
                let mut rng = Rng::new((u64::from(design.seed) << 32) | block as u64);
                let drops = (rain * ((to_x - from_x) * (to_y - from_y)) as f64) as usize;
                for _ in 0..drops {
                    let x = (from_x - left) as f64
                        + f64::from(rng.rand_float()) * (to_x - from_x) as f64;
                    let y = (from_y - top) as f64
                        + f64::from(rng.rand_float()) * (to_y - from_y) as f64;
                    drop_from(&mut window, x, y, sea);
                }
                (left, top, window)
            })
            .collect();
        for (left, top, window) in worn {
            land.put(left, top, &window);
        }
    }
}

/// Runs one raindrop down `land` from `(x, y)`, in samples from its first, wearing what it runs
/// over until it dries up, stops, reaches the sea or runs off the land.
fn drop_from(land: &mut Field, mut x: f64, mut y: f64, sea: Option<f64>) {
    let (last_x, last_y) = ((land.columns - 2) as f64, (land.rows - 2) as f64);
    let (mut dx, mut dy) = (0.0f64, 0.0f64);
    let (mut speed, mut liquid, mut carried) = (1.0f64, 1.0f64, 0.0f64);
    for _ in 0..DROP_STEPS {
        let (height, rise_x, rise_y) = land.gradient(x, y);
        if sea.is_some_and(|sea| height < sea) {
            land.spread(x, y, carried);
            return;
        }
        dx = dx * DROP_INERTIA - rise_x * (1.0 - DROP_INERTIA);
        dy = dy * DROP_INERTIA - rise_y * (1.0 - DROP_INERTIA);
        let length = dx.hypot(dy);
        if length < 1e-9 {
            land.spread(x, y, carried);
            return;
        }
        let (from_x, from_y) = (x, y);
        x += dx / length;
        y += dy / length;
        if x < 0.0 || y < 0.0 || x >= last_x || y >= last_y {
            return;
        }
        let (next, _, _) = land.gradient(x, y);
        let fall = next - height;
        let slope = (-fall / land.spacing).max(DROP_LEAST_SLOPE);
        let capacity = slope * speed * liquid * DROP_CAPACITY * land.spacing;
        if fall > 0.0 || carried > capacity {
            let dropped = if fall > 0.0 {
                fall.min(carried)
            } else {
                (carried - capacity) * DROP_DEPOSITS
            };
            carried -= dropped;
            land.spread(from_x, from_y, dropped);
        } else {
            let taken = ((capacity - carried) * DROP_ERODES).min(-fall);
            carried += taken;
            land.spread(from_x, from_y, -taken);
        }
        speed = (speed * speed + fall.abs() / land.spacing * DROP_GRAVITY).sqrt();
        liquid *= 1.0 - DROP_EVAPORATES;
    }
}

/// Wears `land` as frost does: wherever a slope stands steeper than `rest`, some of its top slides
/// to its foot, round after round, leaving scree slopes under the cliffs; but for the walls magic
/// holds, the samples `held` holds. Each round wears every third row at once, as rows three apart
/// share no sample, so the land wears alike however many threads wear it.
pub(super) fn by_frost(land: &mut Field, rest: Degrees, held: &[bool]) {
    let most = land.spacing * f64::from(rest.0).to_radians().tan();
    let columns = land.columns;
    if columns < 3 || land.rows < 3 {
        return;
    }
    for _ in 0..FROST_ROUNDS {
        for first in 0..3 {
            land.values[first * columns..]
                .par_chunks_mut(3 * columns)
                .enumerate()
                .filter(|(_, rows)| rows.len() == 3 * columns)
                .for_each(|(index, rows)| {
                    let held = &held[(first + 3 * index) * columns..][..3 * columns];
                    for column in 1..columns - 1 {
                        let at = columns + column;
                        if held[at] {
                            continue;
                        }
                        for beside in [at - 1, at + 1, at - columns, at + columns] {
                            if held[beside] {
                                continue;
                            }
                            let drop = rows[at] - rows[beside];
                            if drop > most {
                                let moved = (drop - most) * FROST_MOVES;
                                rows[at] -= moved;
                                rows[beside] += moved;
                            }
                        }
                    }
                });
        }
    }
}

impl Field {
    /// A copy of the samples from `(left, top)` up to `(right, bottom)`.
    fn window(&self, left: usize, top: usize, right: usize, bottom: usize) -> Field {
        let columns = right - left;
        let mut values = Vec::with_capacity(columns * (bottom - top));
        for row in top..bottom {
            let start = row * self.columns + left;
            values.extend_from_slice(&self.values[start..start + columns]);
        }
        Field {
            columns,
            rows: bottom - top,
            spacing: self.spacing,
            values,
        }
    }

    /// Lays `window` over the samples from `(left, top)`.
    fn put(&mut self, left: usize, top: usize, window: &Field) {
        for (row, values) in window.values.chunks(window.columns).enumerate() {
            let start = (top + row) * self.columns + left;
            self.values[start..start + window.columns].copy_from_slice(values);
        }
    }

    /// The height at `(x, y)`, in samples from the first, between the four samples round it, and
    /// how much it rises for a sample along x and along y.
    fn gradient(&self, x: f64, y: f64) -> (f64, f64, f64) {
        let (column, row) = (x as usize, y as usize);
        let (u, v) = (x - column as f64, y - row as f64);
        let at = row * self.columns + column;
        let [a, b, c, d] =
            [at, at + 1, at + self.columns, at + self.columns + 1].map(|at| self.values[at]);
        (
            a * (1.0 - u) * (1.0 - v) + b * u * (1.0 - v) + c * (1.0 - u) * v + d * u * v,
            (b - a) * (1.0 - v) + (d - c) * v,
            (c - a) * (1.0 - u) + (d - b) * u,
        )
    }

    /// Raises the four samples round `(x, y)` by `amount` between them, each by as much as it
    /// lies near.
    fn spread(&mut self, x: f64, y: f64, amount: f64) {
        let (column, row) = (x as usize, y as usize);
        let (u, v) = (x - column as f64, y - row as f64);
        let at = row * self.columns + column;
        self.values[at] += amount * (1.0 - u) * (1.0 - v);
        self.values[at + 1] += amount * u * (1.0 - v);
        self.values[at + self.columns] += amount * (1.0 - u) * v;
        self.values[at + self.columns + 1] += amount * u * v;
    }
}

/// How a raindrop wears the land: how many steps it runs, how much of its heading it keeps from one
/// step to the next, how much it can carry for its speed, its liquid and the slope it runs down (in
/// samples' spacing, and the least slope that counts), how much of what it could still carry it
/// takes up in a step and of what it carries past that it drops, how fast falling speeds it up,
/// and how fast it dries up.
const DROP_STEPS: usize = 48;
const DROP_INERTIA: f64 = 0.3;
const DROP_CAPACITY: f64 = 4.0;
const DROP_LEAST_SLOPE: f64 = 0.01;
const DROP_ERODES: f64 = 0.3;
const DROP_DEPOSITS: f64 = 0.3;
const DROP_GRAVITY: f64 = 4.0;
const DROP_EVAPORATES: f64 = 0.02;
/// How far from where it falls a drop can wear the land: a sample a step, and the samples round
/// where it stops; and how wide a block of land the drops fall on at once, wider than two drops'
/// reach so the blocks one apart wear apart.
const DROP_REACH: usize = DROP_STEPS + 2;
const RAIN_BLOCK: usize = 128;
const _: () = assert!(RAIN_BLOCK > 2 * DROP_REACH);
/// How many rounds frost wears the land in, and how much of the drop past rest slides each time.
const FROST_ROUNDS: usize = 6;
const FROST_MOVES: f64 = 0.25;
