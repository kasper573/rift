//! Weather wearing the land down: rain washing its slopes into its valleys, and frost bringing
//! down what stands steeper than loose ground rests.

use super::{Field, LandDef};
use crate::core::math::Rng;
use crate::core::units::Degrees;

/// Wears `land` as rain does, by drops that each run downhill from a place of their own, picking
/// up what they can carry where they speed up and dropping it where they slow or reach the sea, so
/// slopes gully and valleys fill with what washed off them (after Beyer, 2015).
pub(super) fn by_rain(land: &mut Field, design: &LandDef) {
    if land.columns < 3 || land.rows < 3 {
        return;
    }
    let mut rng = Rng::new(u64::from(design.seed));
    let sea = design.sea.map(|sea| sea.level.0);
    let (last_x, last_y) = ((land.columns - 2) as f64, (land.rows - 2) as f64);
    let drops = (f64::from(design.wear.rain) * land.len() as f64) as usize;
    for _ in 0..drops {
        let mut x = f64::from(rng.rand_float()) * last_x;
        let mut y = f64::from(rng.rand_float()) * last_y;
        let (mut dx, mut dy) = (0.0f64, 0.0f64);
        let (mut speed, mut water, mut carried) = (1.0f64, 1.0f64, 0.0f64);
        for _ in 0..DROP_STEPS {
            let (height, rise_x, rise_y) = land.gradient(x, y);
            if sea.is_some_and(|sea| height < sea) {
                land.spread(x, y, carried);
                break;
            }
            dx = dx * DROP_INERTIA - rise_x * (1.0 - DROP_INERTIA);
            dy = dy * DROP_INERTIA - rise_y * (1.0 - DROP_INERTIA);
            let length = dx.hypot(dy);
            if length < 1e-9 {
                land.spread(x, y, carried);
                break;
            }
            let (from_x, from_y) = (x, y);
            x += dx / length;
            y += dy / length;
            if x < 0.0 || y < 0.0 || x >= last_x || y >= last_y {
                break;
            }
            let (next, _, _) = land.gradient(x, y);
            let fall = next - height;
            let slope = (-fall / land.spacing).max(DROP_LEAST_SLOPE);
            let capacity = slope * speed * water * DROP_CAPACITY * land.spacing;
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
            water *= 1.0 - DROP_EVAPORATES;
        }
    }
}

/// Wears `land` as frost does: wherever a slope stands steeper than `rest`, some of its top slides
/// to its foot, round after round, leaving scree slopes under the cliffs; but for the walls magic
/// holds, the samples `held` holds.
pub(super) fn by_frost(land: &mut Field, rest: Degrees, held: &[bool]) {
    let most = land.spacing * f64::from(rest.0).to_radians().tan();
    let columns = land.columns;
    for _ in 0..FROST_ROUNDS {
        for row in 1..land.rows.saturating_sub(1) {
            for column in 1..columns - 1 {
                let at = row * columns + column;
                if held[at] {
                    continue;
                }
                for beside in [at - 1, at + 1, at - columns, at + columns] {
                    if held[beside] {
                        continue;
                    }
                    let drop = land.values[at] - land.values[beside];
                    if drop > most {
                        let moved = (drop - most) * FROST_MOVES;
                        land.values[at] -= moved;
                        land.values[beside] += moved;
                    }
                }
            }
        }
    }
}

impl Field {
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
/// step to the next, how much it can carry for its speed, its water and the slope it runs down (in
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
/// How many rounds frost wears the land in, and how much of the drop past rest slides each time.
const FROST_ROUNDS: usize = 6;
const FROST_MOVES: f64 = 0.25;
