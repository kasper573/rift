//! Where a ray meets a grid of heights: the ray flies over the grid's blocks from the largest down,
//! passing over every block it stays above, and is met with the ground exactly in the cells it
//! comes down to. A block wider than the finest level's is a block of a coarser level, so a ray
//! across the whole ground passes over a few blocks, however large the ground.

use bevy::math::DVec3;

use super::blocks::BLOCK_SHIFT;
use super::{GroundReader, GroundReads, Level, SAMPLES_PER_METER, TILE_PIXELS};
use crate::core::units::GROUND_ORIGIN;

impl<T: Level> GroundReads<'_, T> {
    /// How far along the ray from `origin` heading `direction` it first lies at or under the
    /// heights, as [`GroundReads::height_at`] reads them between the samples, from `from` to `to`
    /// along it. Past the grid's edge the heights carry on as they stand at the edge.
    pub fn first_under(self, origin: DVec3, direction: DVec3, from: f64, to: f64) -> Option<f64> {
        self.first_under_as_told(origin, direction, (from, to), f64::INFINITY)
    }

    /// [`GroundReads::first_under`] against the heights read no finer than a view tells them from
    /// the ray's origin: so far along the ray that a metre across is `told` wide, the ground is
    /// met between the samples of the coarsest level that lie no farther apart than a width of
    /// one. A ray from far off then reads the ground its view draws, and makes none finer.
    pub fn first_under_as_told(
        self,
        origin: DVec3,
        direction: DVec3,
        (from, to): (f64, f64),
        told: f64,
    ) -> Option<f64> {
        if from.is_nan() || to.is_nan() || from > to {
            return None;
        }
        let per_metre = SAMPLES_PER_METER as f64;
        let ray = SampleRay {
            origin: DVec3::new(
                (origin.x - GROUND_ORIGIN.x) * per_metre,
                origin.y,
                (origin.z - GROUND_ORIGIN.y) * per_metre,
            ),
            direction: DVec3::new(
                direction.x * per_metre,
                direction.y,
                direction.z * per_metre,
            ),
        };
        let finest_tile = TILE_PIXELS.trailing_zeros();
        let top = finest_tile + u32::from(self.grid().top());
        let across = direction.length() * per_metre / told;
        let mut reader = self.reader();
        let mut level = top;
        let mut t = from;
        let mut node = ray.node(t, level);
        loop {
            let (exit_x, exit_z) = ray.exits(node, level);
            let exit = exit_x.min(exit_z).min(to).max(t);
            let met = (t * across)
                .log2()
                .floor()
                .clamp(0.0, f64::from(self.grid().top())) as u32;
            if level <= met {
                let hit = if level == 0 {
                    let (columns, rows) = self.grid().samples();
                    let last = (columns.saturating_sub(1), rows.saturating_sub(1));
                    let height = |column, row| reader.sample(column, row).0;
                    cell_hit(height, (0, last), &ray, node, (t, exit))
                } else {
                    let height = |column, row| {
                        f64::from(self.value_at(level as u8, column, row).millimeters()) / 1000.0
                    };
                    cell_hit(
                        height,
                        (level, self.grid().last_at(level as u8)),
                        &ray,
                        node,
                        (t, exit),
                    )
                };
                if hit.is_some() {
                    return hit;
                }
            } else if ray.lowest(t, exit) <= self.block_highest(&mut reader, node, level) {
                level -= 1;
                node = ray.child(t, level, node);
                continue;
            }
            if exit >= to {
                return None;
            }
            t = exit;
            let before = node;
            if exit_x <= exit_z {
                node.0 += ray.direction.x.signum() as i64;
            } else {
                node.1 += ray.direction.z.signum() as i64;
            }
            let mut left = before;
            while level < top && (left.0 >> 1, left.1 >> 1) != (node.0 >> 1, node.1 >> 1) {
                left = (left.0 >> 1, left.1 >> 1);
                node = (node.0 >> 1, node.1 >> 1);
                level += 1;
            }
        }
    }

    /// At least as high as the samples of the block `node` at `level` reach, in metres: exactly,
    /// as `reader` reads them, for a block no wider than a block of the finest level, and as the
    /// coarser level whose block it is bounds it for a wider one.
    fn block_highest(self, reader: &mut GroundReader<'_, T>, node: (i64, i64), level: u32) -> f64 {
        if level > BLOCK_SHIFT {
            return self.highest_over(level - BLOCK_SHIFT, node);
        }
        let side = 1i64 << level;
        let sample = |at: i64, count: u32| at.clamp(0, i64::from(count.saturating_sub(1))) as u32;
        let (columns, rows) = self.grid().samples();
        let low = (sample(node.0 * side, columns), sample(node.1 * side, rows));
        let high = (
            sample(node.0 * side + side, columns),
            sample(node.1 * side + side, rows),
        );
        f64::from(reader.highest_in(low, high).millimeters()) / 1000.0
    }
}

/// Where along the ray from `from` to `to` it first lies at or under the ground of the cell
/// `cell` of `level`, the heights there lying between its four corners as `height` reads the
/// level's values, the last of them at `last` across and down.
fn cell_hit(
    mut height: impl FnMut(u32, u32) -> f64,
    (level, last): (u32, (u32, u32)),
    ray: &SampleRay,
    cell: (i64, i64),
    (from, to): (f64, f64),
) -> Option<f64> {
    let value = |at: i64, last: u32| at.clamp(0, i64::from(last)) as u32;
    let (left, right) = (value(cell.0, last.0), value(cell.0 + 1, last.0));
    let (top, bottom) = (value(cell.1, last.1), value(cell.1 + 1, last.1));
    let corner = height(left, top);
    let along_x = height(right, top) - corner;
    let along_z = height(left, bottom) - corner;
    let twist = height(right, bottom) - corner - along_x - along_z;
    let side = (1u64 << level) as f64;
    let entry = ray.at(from);
    let (u, v) = (
        entry.x / side - cell.0 as f64,
        entry.z / side - cell.1 as f64,
    );
    let (du, dv, dy) = (
        ray.direction.x / side,
        ray.direction.z / side,
        ray.direction.y,
    );
    let above = entry.y - corner - along_x * u - along_z * v - twist * u * v;
    if above <= 0.0 {
        return Some(from);
    }
    let falling = dy - along_x * du - along_z * dv - twist * (u * dv + v * du);
    let bending = -twist * du * dv;
    let length = to - from;
    first_root(bending, falling, above)
        .filter(|&root| root <= length)
        .map(|root| from + root)
}

/// The ray in the grid's samples: across and down a sample at a time, heights in metres.
struct SampleRay {
    origin: DVec3,
    direction: DVec3,
}

impl SampleRay {
    fn at(&self, t: f64) -> DVec3 {
        self.origin + self.direction * t
    }

    /// The block at `level` the ray is in at `t`, taking a point on a block's edge to be in the
    /// block the ray heads into.
    fn node(&self, t: f64, level: u32) -> (i64, i64) {
        let point = self.at(t);
        let side = (1u64 << level) as f64;
        let along = |at: f64, heading: f64| {
            let blocks = at / side;
            if heading < 0.0 {
                blocks.ceil() as i64 - 1
            } else {
                blocks.floor() as i64
            }
        };
        (
            along(point.x, self.direction.x),
            along(point.z, self.direction.z),
        )
    }

    /// The block at `level` the ray is in at `t`, one of the four `parent` splits into.
    fn child(&self, t: f64, level: u32, parent: (i64, i64)) -> (i64, i64) {
        let (x, z) = self.node(t, level);
        (
            x.clamp(parent.0 * 2, parent.0 * 2 + 1),
            z.clamp(parent.1 * 2, parent.1 * 2 + 1),
        )
    }

    /// How far along the ray it leaves the block `node` at `level` across and down.
    fn exits(&self, node: (i64, i64), level: u32) -> (f64, f64) {
        let side = (1u64 << level) as f64;
        let exit = |block: i64, origin: f64, heading: f64| {
            if heading > 0.0 {
                ((block + 1) as f64 * side - origin) / heading
            } else if heading < 0.0 {
                (block as f64 * side - origin) / heading
            } else {
                f64::INFINITY
            }
        };
        (
            exit(node.0, self.origin.x, self.direction.x),
            exit(node.1, self.origin.z, self.direction.z),
        )
    }

    /// The lowest the ray lies between `from` and `to`.
    fn lowest(&self, from: f64, to: f64) -> f64 {
        self.at(from).y.min(self.at(to).y)
    }
}

/// The smallest root above nothing of `a s² + b s + c`, `c` above nothing.
fn first_root(a: f64, b: f64, c: f64) -> Option<f64> {
    if a.abs() < 1e-12 {
        return (b < 0.0).then(|| -c / b);
    }
    let discriminant = b * b - 4.0 * a * c;
    if discriminant < 0.0 {
        return None;
    }
    let q = -0.5 * (b + b.signum() * discriminant.sqrt());
    let roots = [q / a, if q == 0.0 { f64::INFINITY } else { c / q }];
    roots
        .into_iter()
        .filter(|root| *root >= 0.0)
        .min_by(f64::total_cmp)
}

// A ray's blocks split in four down to single cells, the tiles of every level among them.
const _: () = assert!(TILE_PIXELS.is_power_of_two());
