//! The values of the ground a process keeps at hand for whoever reads it a point at a time: a
//! block of a level's values as they finally read, said or made, worked out when a point of it
//! is first read. Every ground of the process keeps its blocks under one pool, aged together.

use super::values::Value;
use crate::core::aged::{Aged, Ages, Kept};
use crate::core::budget::{Held, Pool, Taken};
use crate::core::units::Bytes;

/// The blocks every ground of the process keeps between them.
pub static BLOCKS: Pool = Pool::new("ground blocks", Held::Memory);

pub static BLOCK_AGES: Ages = Ages::new(&BLOCKS);

/// The blocks of one ground at hand, shared by the copies of the ground that say the same.
pub(super) type Blocks<T> = Aged<BlockKey, Block<T>>;

pub(super) const BLOCK_SHIFT: u32 = 6;
/// Values along a block's side at every level, besides the seam samples share with the next.
pub(super) const BLOCK_PIXELS: u32 = 1 << BLOCK_SHIFT;

/// How many values past each edge a block knows the lowest and the highest of: as far as the
/// values a finer level makes inside it are made from.
pub(super) const BLOCK_MARGIN: u32 = 2;

/// One block of one level of a ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct BlockKey {
    pub(super) level: u8,
    pub(super) column: u32,
    pub(super) row: u32,
}

impl BlockKey {
    /// The block of `level` holding its value `(column, row)`, of a level `across` blocks wide
    /// and `down` high, and where in the block the value lies: past the last block, in the last.
    pub(super) fn holding<T: Value>(
        level: u8,
        (column, row): (u32, u32),
        (across, down): (u32, u32),
    ) -> (BlockKey, u32, u32) {
        let along = |at: u32, count: u32| {
            let block = (at >> BLOCK_SHIFT).min(count - 1);
            let local = (at - (block << BLOCK_SHIFT)).min(Block::<T>::SIDE - 1);
            (block, local)
        };
        let (column, x) = along(column, across);
        let (row, y) = along(row, down);
        (BlockKey { level, column, row }, x, y)
    }

    /// The first value of the level the block holds, across and down.
    pub(super) fn first(self) -> (u32, u32) {
        (self.column << BLOCK_SHIFT, self.row << BLOCK_SHIFT)
    }
}

/// A block's values row by row, with the lowest and the highest of them and of those around it.
pub(super) struct Block<T> {
    values: Values<T>,
    extremes: (T, T),
    around: (T, T),
    held: Taken,
}

enum Values<T> {
    All(T),
    Each(Box<[T]>),
}

impl<T: Value> Block<T> {
    /// Values along a block's side: one more for samples, whose blocks share their seams.
    pub(super) const SIDE: u32 = BLOCK_PIXELS + T::SAMPLED as u32;

    /// The block of the values `padded` holds: its own, row by row, within [`BLOCK_MARGIN`] more
    /// on every side.
    pub(super) fn of(padded: &[T]) -> Block<T> {
        let across = (Self::SIDE + 2 * BLOCK_MARGIN) as usize;
        let first = padded[0];
        let around = padded.iter().fold((first, first), |(low, high), &value| {
            (low.min(value), high.max(value))
        });
        let own = |y: usize| {
            let from = (y + BLOCK_MARGIN as usize) * across + BLOCK_MARGIN as usize;
            &padded[from..from + Self::SIDE as usize]
        };
        let corner = own(0)[0];
        let mut extremes = (corner, corner);
        for y in 0..Self::SIDE as usize {
            for &value in own(y) {
                extremes = (extremes.0.min(value), extremes.1.max(value));
            }
        }
        let values = if extremes.0 == extremes.1 {
            Values::All(corner)
        } else {
            Values::Each(
                (0..Self::SIDE as usize)
                    .flat_map(|y| own(y).iter().copied())
                    .collect(),
            )
        };
        let bytes = size_of::<Block<T>>()
            + match &values {
                Values::All(_) => 0,
                Values::Each(values) => values.len() * size_of::<T>(),
            };
        Block {
            values,
            extremes,
            around,
            held: BLOCKS.hold(bytes as u64),
        }
    }

    pub(super) fn at(&self, column: u32, row: u32) -> T {
        match &self.values {
            Values::All(value) => *value,
            Values::Each(values) => values[(row * Self::SIDE + column) as usize],
        }
    }

    /// The lowest and the highest of the block's values and of those within [`BLOCK_MARGIN`] of
    /// it.
    pub(super) fn extremes_around(&self) -> (T, T) {
        self.around
    }

    /// The lowest and the highest of the block's values from `low` to `high`, both included.
    pub(super) fn extremes_in(&self, low: (u32, u32), high: (u32, u32)) -> (T, T) {
        let last = Self::SIDE - 1;
        let high = (high.0.min(last), high.1.min(last));
        let low = (low.0.min(high.0), low.1.min(high.1));
        match &self.values {
            Values::All(value) => (*value, *value),
            Values::Each(_) if low == (0, 0) && high == (last, last) => self.extremes,
            Values::Each(values) => {
                let first = values[(low.1 * Self::SIDE + low.0) as usize];
                let rows = (low.1..=high.1).map(|row| {
                    let from = (row * Self::SIDE + low.0) as usize;
                    &values[from..=from + (high.0 - low.0) as usize]
                });
                rows.flatten()
                    .fold((first, first), |(lowest, highest), &value| {
                        (lowest.min(value), highest.max(value))
                    })
            }
        }
    }
}

impl<T: Value> Kept for Block<T> {
    fn bytes(&self) -> Bytes {
        self.held.bytes()
    }
}
