//! Reading a ground a point at a time. There are two doors to it and no other: at hand, for a
//! frame, which makes do with what memory has, and whole, off the frame, which works out what
//! memory lacks. The type is the same behind both, so what reads through one is written once.

use std::sync::Arc;

use super::blocks::{BLOCK_MARGIN, BLOCK_SHIFT, Block, BlockKey};
use super::grid::Stretch;
use super::values::{AirWarmth, GroundHeight, Level, LiquidLevel, RainShare, Value};
use super::{GroundGrid, SAMPLES_PER_METER, TILE_SHIFT, TileKey};
use crate::core::math::Pos;
use crate::core::units::{CellPos, Celsius, Degrees, GROUND_ORIGIN, GridDims, GridSize, Meters};

/// A ground read a point at a time, by the door its reader took: at hand ([`GroundGrid::at_hand`])
/// or whole ([`GroundGrid::whole`]). Whoever takes one leaves which it is to the one who reads.
pub struct GroundReads<'g, T: Value> {
    ground: &'g GroundGrid<T>,
    at_hand: bool,
}

/// Heights read a point at a time.
pub type HeightReads<'g> = GroundReads<'g, GroundHeight>;
/// A liquid's surface read a point at a time.
pub type LiquidReads<'g> = GroundReads<'g, LiquidLevel>;

impl<T: Value> Clone for GroundReads<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Value> Copy for GroundReads<'_, T> {}

impl<'g, T: Value> GroundReads<'g, T> {
    pub(super) fn new(ground: &'g GroundGrid<T>, at_hand: bool) -> GroundReads<'g, T> {
        GroundReads { ground, at_hand }
    }

    /// The ground read.
    pub fn grid(self) -> &'g GroundGrid<T> {
        self.ground
    }

    /// Whether a read at `at` no finer than `spacing` tells the ground as it is there: always of
    /// ground read whole, and read at hand where memory has it, which is noted as missed else.
    pub fn knows(self, at: Pos<Meters>, spacing: Meters) -> bool {
        if !self.at_hand {
            return true;
        }
        let level = self.level_within(spacing);
        let step = TileKey::spacing(level).0;
        let (last_column, last_row) = self.ground.last_at(level);
        let column = (((at.x - GROUND_ORIGIN.x) / step).max(0.0) as u32).min(last_column);
        let row = (((at.y - GROUND_ORIGIN.y) / step).max(0.0) as u32).min(last_row);
        let (key, ..) = BlockKey::holding::<T>(level, (column, row), self.ground.blocks_at(level));
        self.ground.value_in_memory(level, column, row).is_some() || self.block_of(key).is_some()
    }

    /// The coarsest level whose values lie no farther apart than `spacing`.
    fn level_within(self, spacing: Meters) -> u8 {
        (0..=self.ground.top())
            .rev()
            .find(|&level| TileKey::spacing(level).0 <= spacing.0)
            .unwrap_or(0)
    }

    /// `other` read by the same door.
    pub fn beside<U: Value>(self, other: &GroundGrid<U>) -> GroundReads<'_, U> {
        GroundReads::new(other, self.at_hand)
    }

    /// The finest value at `(column, row)`, the nearest one past the edge.
    pub fn index(self, column: u32, row: u32) -> T {
        let (column, row) = self.ground.clamp(column, row);
        self.value_at(0, column, row)
    }

    /// The value of `level` at its `(column, row)`, the nearest within the level.
    pub fn value_at(self, level: u8, column: u32, row: u32) -> T {
        self.hold_to_asked(level, column, row);
        let (key, x, y) =
            BlockKey::holding::<T>(level, (column, row), self.ground.blocks_at(level));
        match self.block_of(key) {
            Some(block) => block.at(x, y),
            None => self.value_above(level, column, row),
        }
    }

    /// The `columns` × `rows` values of `level` from `first`, row by row, which may begin before the
    /// level does: each the nearest within the level. Read whole, what no file says is made anew from
    /// the top level down.
    pub fn block_at(self, level: u8, first: (i64, i64), columns: u32, rows: u32) -> Vec<T> {
        if self.at_hand {
            return self.values_at_hand(Stretch {
                level,
                first,
                columns,
                rows,
            });
        }
        self.ground.block_at(level, first, columns, rows)
    }

    /// The values [`GroundReads::block_at`] reads, through the blocks kept at hand: what one reader
    /// works out of the ground the next finds there.
    pub fn block_kept(self, level: u8, first: (i64, i64), columns: u32, rows: u32) -> Vec<T> {
        if self.at_hand {
            return self.values_at_hand(Stretch {
                level,
                first,
                columns,
                rows,
            });
        }
        self.ground.block_kept(level, first, columns, rows)
    }

    /// The `columns` × `rows` finest values from `first`, row by row, which may begin before the
    /// grid does: each as [`GroundReads::index`] gives it, the nearest past every edge.
    pub fn block(self, first: (i64, i64), columns: u32, rows: u32) -> Vec<T> {
        if columns == 0 || rows == 0 {
            return Vec::new();
        }
        let (last_column, last_row) = self.ground.last();
        let clamp = |at: i64, last: u32| at.clamp(0, i64::from(last)) as u32;
        let xs: Vec<u32> = (0..columns)
            .map(|column| clamp(first.0 + i64::from(column), last_column))
            .collect();
        let ys: Vec<u32> = (0..rows)
            .map(|row| clamp(first.1 + i64::from(row), last_row))
            .collect();
        let (from, to) = ((xs[0], ys[0]), (xs[xs.len() - 1], ys[ys.len() - 1]));
        let read = self.block_at(
            0,
            (i64::from(from.0), i64::from(from.1)),
            to.0 - from.0 + 1,
            to.1 - from.1 + 1,
        );
        let across = (to.0 - from.0 + 1) as usize;
        let mut values = Vec::with_capacity((columns * rows) as usize);
        for &y in &ys {
            let row = (y - from.1) as usize * across;
            values.extend(xs.iter().map(|&x| read[row + (x - from.0) as usize]));
        }
        values
    }

    pub(super) fn values_at_hand(self, stretch: Stretch) -> Vec<T> {
        let mut reader = GroundReads::new(self.ground, true).reader();
        let (last_x, last_y) = self.ground.last_at(stretch.level);
        let along = |first: i64, count: u32, last: u32| {
            (0..count).map(move |at| (first + i64::from(at)).clamp(0, i64::from(last)) as u32)
        };
        let mut values = Vec::with_capacity(stretch.columns as usize * stretch.rows as usize);
        for row in along(stretch.first.1, stretch.rows, last_y) {
            for column in along(stretch.first.0, stretch.columns, last_x) {
                values.push(reader.value_at(stretch.level, column, row));
            }
        }
        values
    }

    /// A reader of values near one another, for many reads at once.
    pub fn reader(self) -> GroundReader<'g, T> {
        GroundReader {
            ground: self,
            held: None,
            blocks: self.ground.blocks_at(0),
            makes_do: false,
        }
    }
}

impl<T: Level> GroundReads<'_, T> {
    /// The steepest slope between neighbouring samples under each metre cell of the `size` cells
    /// from `origin`, row by row.
    pub fn steepest_in(self, origin: CellPos, size: GridSize) -> Vec<Degrees> {
        let samples = self.block(
            (
                i64::from(origin.x.max(0)) * i64::from(SAMPLES_PER_METER),
                i64::from(origin.y.max(0)) * i64::from(SAMPLES_PER_METER),
            ),
            size.width * SAMPLES_PER_METER + 1,
            size.height * SAMPLES_PER_METER + 1,
        );
        let columns = size.width * SAMPLES_PER_METER + 1;
        let step = 1.0 / f64::from(SAMPLES_PER_METER);
        let height = |column: u32, row: u32| {
            f64::from(samples[(row * columns + column) as usize].millimeters()) / 1000.0
        };
        size.cells()
            .map(|cell| {
                let (column, row) = (
                    cell.x as u32 * SAMPLES_PER_METER,
                    cell.y as u32 * SAMPLES_PER_METER,
                );
                let mut steepest = 0.0f64;
                for dy in 0..=SAMPLES_PER_METER {
                    for dx in 0..=SAMPLES_PER_METER {
                        let here = height(column + dx, row + dy);
                        if dx < SAMPLES_PER_METER {
                            let rise = (height(column + dx + 1, row + dy) - here).abs();
                            steepest = steepest.max(rise / step);
                        }
                        if dy < SAMPLES_PER_METER {
                            let rise = (height(column + dx, row + dy + 1) - here).abs();
                            steepest = steepest.max(rise / step);
                        }
                    }
                }
                Degrees(steepest.atan().to_degrees() as f32)
            })
            .collect()
    }

    /// Sample `(column, row)`, the nearest past the edge.
    pub fn sample(self, column: u32, row: u32) -> Meters {
        millimeters(self.index(column, row))
    }

    /// The height at `at`, between the samples around it.
    pub fn height_at(self, at: Pos<Meters>) -> Meters {
        self.reader().height_at(at)
    }

    /// The height at `at`, between the samples around it at the coarsest level whose samples lie
    /// no farther apart than `spacing`: what a reader that needs no finer detail reads, making no
    /// finer tile.
    pub fn height_at_spacing(self, at: Pos<Meters>, spacing: Meters) -> Meters {
        let level = self.level_within(spacing);
        let step = TileKey::spacing(level).0;
        let (last_column, last_row) = self.ground.last_at(level);
        let x = ((at.x - GROUND_ORIGIN.x) / step).max(0.0);
        let y = ((at.y - GROUND_ORIGIN.y) / step).max(0.0);
        let (column, row) = (x.floor(), y.floor());
        let (u, v) = (x - column, y - row);
        let height = |column: f64, row: f64| {
            let value = self.value_at(
                level,
                (column as u32).min(last_column),
                (row as u32).min(last_row),
            );
            f64::from(value.millimeters())
        };
        let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
        Meters(
            lerp(
                lerp(height(column, row), height(column + 1.0, row), u),
                lerp(
                    height(column, row + 1.0),
                    height(column + 1.0, row + 1.0),
                    u,
                ),
                v,
            ) / 1000.0,
        )
    }

    /// At least as high, in metres, as the ground stands anywhere over the block of `level` at
    /// `(column, row)`, the nearest block past the edge: the highest the level holds there and
    /// around it, and as much again as finer levels may make of it. Without bound where a finer
    /// level says anything under the block's tile, which the level alone doesn't tell, and past
    /// the coarsest level.
    pub(super) fn highest_over(self, level: u32, (column, row): (i64, i64)) -> f64 {
        let Some(level) = u8::try_from(level)
            .ok()
            .filter(|level| *level <= self.ground.top())
        else {
            return f64::INFINITY;
        };
        let (across, down) = self.ground.blocks_at(level);
        let block = |at: i64, count: u32| at.clamp(0, i64::from(count) - 1) as u32;
        let key = BlockKey {
            level,
            column: block(column, across),
            row: block(row, down),
        };
        let tile_shift = TILE_SHIFT - BLOCK_SHIFT;
        if level > 0
            && self.ground.is_over_said(TileKey {
                level,
                column: key.column >> tile_shift,
                row: key.row >> tile_shift,
            })
        {
            return f64::INFINITY;
        }
        let (lowest, highest) = match self.block_of(key) {
            Some(block) => block.extremes_around(),
            None => {
                let (column, row) = key.first();
                let around = BLOCK_MARGIN;
                let end = Block::<T>::SIDE - 1 + around;
                let (low, high) = self.within(
                    level,
                    (column.saturating_sub(around), row.saturating_sub(around)),
                    (column + end, row + end),
                );
                self.extremes_above(level, low, high)
            }
        };
        let (lowest, highest) = (
            f64::from(lowest.millimeters()),
            f64::from(highest.millimeters()),
        );
        let finer = if level == 0 {
            0.0
        } else {
            let relief = self.ground.relief();
            let detail = f64::from(relief.detail) / 500.0;
            let roughness = f64::from(relief.roughness) / 1000.0;
            let spacing = TileKey::spacing(level).0 * 1000.0;
            (highest - lowest) * (MADE_OVERSHOOT + detail)
                + roughness * spacing * ROUGH_LEVELS * (1.0 + MADE_OVERSHOOT + detail)
        };
        (highest + finer) / 1000.0
    }

    /// The values from `low` to `high` of `level` cut to the ground, `low` no further than `high`.
    fn within(self, level: u8, low: (u32, u32), high: (u32, u32)) -> ((u32, u32), (u32, u32)) {
        let (last_column, last_row) = match level {
            0 => self.ground.last(),
            _ => self.ground.last_at(level),
        };
        let high = (high.0.min(last_column), high.1.min(last_row));
        ((low.0.min(high.0), low.1.min(high.1)), high)
    }

    fn sample_space(self, at: Pos<Meters>) -> (f64, f64) {
        let (last_column, last_row) = self.ground.last();
        let x = ((at.x - GROUND_ORIGIN.x) * f64::from(SAMPLES_PER_METER))
            .clamp(0.0, f64::from(last_column));
        let y = ((at.y - GROUND_ORIGIN.y) * f64::from(SAMPLES_PER_METER))
            .clamp(0.0, f64::from(last_row));
        (x, y)
    }
}

impl GroundReads<'_, LiquidLevel> {
    /// How deep the liquid stands over `ground` at the middle of each metre cell of the `size`
    /// cells from `origin`, row by row, as [`GroundReads::depth_at`] tells it there: each middle
    /// lies on a sample.
    pub fn depths_in(
        self,
        ground: HeightReads<'_>,
        origin: CellPos,
        size: GridSize,
    ) -> Vec<Meters> {
        let sample = |at: i32| {
            i64::from(at.max(0)) * i64::from(SAMPLES_PER_METER) + i64::from(SAMPLES_PER_METER / 2)
        };
        let first = (sample(origin.x), sample(origin.y));
        let span = |cells: u32| cells.saturating_sub(1) * SAMPLES_PER_METER + 1;
        let (columns, rows) = (span(size.width), span(size.height));
        let liquid = self.block(first, columns, rows);
        let heights = ground.block(first, columns, rows);
        size.cells()
            .map(|cell| {
                let at = (cell.y as u32 * SAMPLES_PER_METER * columns
                    + cell.x as u32 * SAMPLES_PER_METER) as usize;
                let depth =
                    i64::from(liquid[at].millimeters()) - i64::from(heights[at].millimeters());
                Meters(depth.max(0) as f64 / 1000.0)
            })
            .collect()
    }

    /// How deep the liquid stands over `ground` at `at`: nothing where the ground is dry.
    pub fn depth_at(self, ground: HeightReads<'_>, at: Pos<Meters>) -> Meters {
        Meters((self.height_at(at).0 - ground.height_at(at).0).max(0.0))
    }

    /// How high the liquid's surface stands at `at` where it stands over `ground`: none where the
    /// ground is dry.
    pub fn surface_over(self, ground: HeightReads<'_>, at: Pos<Meters>) -> Option<Meters> {
        let surface = self.height_at(at);
        (surface.0 > ground.height_at(at).0).then_some(surface)
    }

    /// [`GroundReads::surface_over`] as the liquid and the ground lie at the coarsest level whose
    /// samples lie no farther apart than `spacing`, making no finer tile of either.
    pub fn surface_over_spacing(
        &self,
        ground: HeightReads<'_>,
        at: Pos<Meters>,
        spacing: Meters,
    ) -> Option<Meters> {
        let surface = self.height_at_spacing(at, spacing);
        (surface.0 > ground.height_at_spacing(at, spacing).0).then_some(surface)
    }
}

impl GroundReads<'_, u8> {
    /// The index named on most of each metre cell of the `size` cells from `origin`, row by row;
    /// of equals, the first.
    pub fn dominant_in(self, origin: CellPos, size: GridSize) -> Vec<u8> {
        let columns = size.width * SAMPLES_PER_METER;
        let pixels = self.block(
            (
                i64::from(origin.x.max(0)) * i64::from(SAMPLES_PER_METER),
                i64::from(origin.y.max(0)) * i64::from(SAMPLES_PER_METER),
            ),
            columns,
            size.height * SAMPLES_PER_METER,
        );
        size.cells()
            .map(|cell| {
                super::dominant_of(cell, |column, row| {
                    pixels[(row * columns + column) as usize]
                })
            })
            .collect()
    }

    /// The index at the half metre under `at`.
    pub fn at(self, at: Pos<Meters>) -> u8 {
        let (column, row) = self.ground.pixel_at(at);
        self.index(column, row)
    }
}

impl GroundReads<'_, RainShare> {
    /// The share of the downpour at `at`, read at the coarsest level whose pixels lie no farther
    /// apart than `spacing`, so a reader that needs no finer share makes no finer tile.
    pub fn share_at(self, at: Pos<Meters>, spacing: Meters) -> f64 {
        if !self.ground.is_said() {
            return RainShare::ALL.share();
        }
        let level = self.level_within(spacing);
        let step = TileKey::spacing(level).0;
        let (last_column, last_row) = self.ground.last_at(level);
        let column = ((at.x - GROUND_ORIGIN.x) / step).floor().max(0.0) as u32;
        let row = ((at.y - GROUND_ORIGIN.y) / step).floor().max(0.0) as u32;
        self.value_at(level, column.min(last_column), row.min(last_row))
            .share()
    }
}

impl GroundReads<'_, AirWarmth> {
    /// How warm the air lies at the sea's level at `at`, read at the coarsest level whose pixels
    /// lie no farther apart than `spacing`, so a reader that needs no finer warmth makes no finer
    /// tile; none where the climate's own warmth holds.
    pub fn warmth_at(self, at: Pos<Meters>, spacing: Meters) -> Option<Celsius> {
        self.reader().warmth_at(at, spacing)
    }
}

/// Reads a grid's values as [`GroundReads::index`] does, keeping hold of the block it read last, so
/// reads that fall near one another look it up once.
pub struct GroundReader<'a, T: Value> {
    ground: GroundReads<'a, T>,
    held: Option<(BlockKey, Arc<Block<T>>)>,
    /// How many blocks the finest level is across and down.
    blocks: (u32, u32),
    makes_do: bool,
}

impl<T: Value> GroundReader<'_, T> {
    /// Whether any value it read so far is one of a level above, memory having no finer: what is
    /// worked out from its reads is to be worked out again once the ground is at hand.
    pub fn makes_do(&self) -> bool {
        self.makes_do
    }

    pub fn index(&mut self, column: u32, row: u32) -> T {
        let (column, row) = self.ground.ground.clamp(column, row);
        self.ground.hold_to_asked(0, column, row);
        let (key, x, y) = BlockKey::holding::<T>(0, (column, row), self.blocks);
        match self.block(key) {
            Some(block) => block.at(x, y),
            None => self.above(0, column, row),
        }
    }

    /// The value of `level` at `(column, row)`, as [`GroundReads::value_at`] reads it.
    pub fn value_at(&mut self, level: u8, column: u32, row: u32) -> T {
        self.ground.hold_to_asked(level, column, row);
        let blocks = self.ground.ground.blocks_at(level);
        let (key, x, y) = BlockKey::holding::<T>(level, (column, row), blocks);
        match self.block(key) {
            Some(block) => block.at(x, y),
            None => self.above(level, column, row),
        }
    }

    fn above(&mut self, level: u8, column: u32, row: u32) -> T {
        let is_told = (self.ground.ground)
            .value_in_memory(level, column, row)
            .is_some();
        self.makes_do |= !is_told;
        self.ground.value_above(level, column, row)
    }

    /// The block at `key`: none where a ground read at hand hasn't got it.
    fn block(&mut self, key: BlockKey) -> Option<&Block<T>> {
        if self.held.as_ref().is_none_or(|(held, _)| *held != key) {
            self.held = self.ground.block_of(key).map(|block| (key, block));
        }
        self.held.as_ref().map(|(_, block)| &**block)
    }
}

impl<T: Level> GroundReader<'_, T> {
    /// The highest of the values from `low` to `high` of `level`, both included, those past the
    /// ground's edge at the edge.
    pub(super) fn highest_in(&mut self, level: u8, low: (u32, u32), high: (u32, u32)) -> T {
        let (low, high) = self.ground.within(level, low, high);
        let blocks = self.ground.ground.blocks_at(level);
        let highest =
            blocks_holding::<T>(level, low, high, blocks).map(|(key, from, to)| {
                match self.block(key) {
                    Some(block) => block.extremes_in(from, to).1,
                    None => {
                        let first = key.first();
                        let [low, high] = [from, to].map(|at| (first.0 + at.0, first.1 + at.1));
                        self.ground.extremes_above(level, low, high).1
                    }
                }
            });
        highest.max().unwrap_or(T::BLANK)
    }
}

impl<T: Level> GroundReader<'_, T> {
    /// Sample `(column, row)`, as [`GroundReads::sample`] reads it.
    pub fn sample(&mut self, column: u32, row: u32) -> Meters {
        millimeters(self.index(column, row))
    }

    /// The height at `at`, between the samples around it, as [`GroundReads::height_at`] reads it.
    pub fn height_at(&mut self, at: Pos<Meters>) -> Meters {
        let (x, y) = self.ground.sample_space(at);
        let (column, row) = (x.floor(), y.floor());
        let (u, v) = (x - column, y - row);
        let (column, row) = (column.max(0.0) as u32, row.max(0.0) as u32);
        let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
        let mut height = |column: u32, row: u32| f64::from(self.index(column, row).millimeters());
        let top_left = height(column, row);
        let top_right = height(column + 1, row);
        let bottom_left = height(column, row + 1);
        let bottom_right = height(column + 1, row + 1);
        Meters(
            lerp(
                lerp(top_left, top_right, u),
                lerp(bottom_left, bottom_right, u),
                v,
            ) / 1000.0,
        )
    }
}

impl GroundReader<'_, AirWarmth> {
    /// How warm the air lies at the sea's level at `at`, as [`GroundReads::warmth_at`] reads it.
    pub fn warmth_at(&mut self, at: Pos<Meters>, spacing: Meters) -> Option<Celsius> {
        if !self.ground.ground.is_said() {
            return None;
        }
        let level = self.ground.level_within(spacing);
        let step = TileKey::spacing(level).0;
        let (last_column, last_row) = self.ground.ground.last_at(level);
        let column = ((at.x - GROUND_ORIGIN.x) / step).floor().max(0.0) as u32;
        let row = ((at.y - GROUND_ORIGIN.y) / step).floor().max(0.0) as u32;
        self.value_at(level, column.min(last_column), row.min(last_row))
            .celsius()
    }
}

impl<T: Value> GroundReads<'_, T> {
    fn hold_to_asked(self, level: u8, column: u32, row: u32) {
        let at = (i64::from(column), i64::from(row));
        debug_assert!(
            self.ground.was_asked(level, at, 1, 1),
            "{at:?} was never asked for"
        );
    }

    /// The block at `key` as a read has it: worked out where it isn't in memory, but by a read at
    /// hand, which notes it as missed instead and has none.
    fn block_of(self, key: BlockKey) -> Option<Arc<Block<T>>> {
        if !self.at_hand {
            return Some(self.ground.block_of(key));
        }
        let block = self.block_over(key);
        if block.is_none() && key.level < self.ground.top() {
            self.ground.miss(key);
        }
        block
    }

    /// The block at `key` in memory, for a read at hand of it or of a finer level: only the
    /// coarsest level's is noted as missed, since every level under it falls back on it.
    fn block_over(self, key: BlockKey) -> Option<Arc<Block<T>>> {
        if key.level >= self.ground.top() {
            self.ground.top_in_memory(key)
        } else {
            self.ground.held_block(key)
        }
    }

    /// What a read at hand makes do with for the value `(column, row)` of `level`, whose block
    /// isn't in memory: the value itself where a tile in memory tells it, or else what the nearest
    /// level above has in memory nearest it, as a tile or a block; and what ground nothing says
    /// anything of reads as, where memory has nothing of it.
    fn value_above(self, level: u8, column: u32, row: u32) -> T {
        let (mut level, mut column, mut row) = (level, column, row);
        loop {
            if let Some(value) = self.ground.value_in_memory(level, column, row) {
                return value;
            }
            if level >= self.ground.top() {
                return T::BLANK;
            }
            (level, column, row) = (level + 1, column >> 1, row >> 1);
            let (key, x, y) =
                BlockKey::holding::<T>(level, (column, row), self.ground.blocks_at(level));
            if let Some(block) = self.block_over(key) {
                return block.at(x, y);
            }
        }
    }

    /// The lowest and the highest of the values from `low` to `high` of `level`, both included,
    /// where a block that holds them isn't in memory: of what [`GroundReads::value_above`] reads
    /// for each, no level's extremes past the values read, since one that holds a mountain
    /// anywhere would have flat land far from it stand as high.
    fn extremes_above(self, level: u8, low: (u32, u32), high: (u32, u32)) -> (T, T) {
        let (mut level, mut low, mut high) = (level, low, high);
        let mut found = None;
        loop {
            let (told, is_whole) = self.ground.extremes_in_memory(level, low, high);
            if let Some(told) = told {
                found = wider(found, told);
            }
            if let Some(found) = found.filter(|_| is_whole) {
                return found;
            }
            if level >= self.ground.top() {
                return wider(found, (T::BLANK, T::BLANK)).unwrap_or((T::BLANK, T::BLANK));
            }
            level += 1;
            low = (low.0 >> 1, low.1 >> 1);
            high = (high.0 >> 1, high.1 >> 1);
            let mut is_whole = true;
            for (key, from, to) in
                blocks_holding::<T>(level, low, high, self.ground.blocks_at(level))
            {
                match self.block_over(key) {
                    Some(block) => found = wider(found, block.extremes_in(from, to)),
                    None => is_whole = false,
                }
            }
            if let Some(found) = found.filter(|_| is_whole) {
                return found;
            }
        }
    }
}

/// The span from the lowest to the highest of `found` and `also`.
pub(super) fn wider<T: Value>(found: Option<(T, T)>, also: (T, T)) -> Option<(T, T)> {
    let (low, high) = found.unwrap_or(also);
    Some((low.min(also.0), high.max(also.1)))
}

/// The blocks of `level`, `across` wide and `down` high, that between them hold its values from
/// `low` to `high`, both included, each with where in it the first and the last of them lie.
fn blocks_holding<T: Value>(
    level: u8,
    low: (u32, u32),
    high: (u32, u32),
    (across, down): (u32, u32),
) -> impl Iterator<Item = (BlockKey, (u32, u32), (u32, u32))> {
    let first = |low: u32, count: u32| (low >> BLOCK_SHIFT).min(count - 1);
    let last = |low: u32, high: u32, count: u32| {
        // A block of samples holds the first of the next one too, so a span that ends on a seam
        // ends in the block before it.
        let ends_before = u32::from(T::SAMPLED && high > low);
        (high.saturating_sub(ends_before) >> BLOCK_SHIFT).min(count - 1)
    };
    let columns = first(low.0, across)..=last(low.0, high.0, across);
    let rows = first(low.1, down)..=last(low.1, high.1, down);
    rows.flat_map(move |row| {
        columns
            .clone()
            .map(move |column| BlockKey { level, column, row })
    })
    .map(move |key| {
        let from = key.first();
        let along = |at: u32, from: u32| (at.max(from) - from).min(Block::<T>::SIDE - 1);
        (
            key,
            (along(low.0, from.0), along(low.1, from.1)),
            (along(high.0, from.0), along(high.1, from.1)),
        )
    })
}

/// How far over the highest of the values it lies between a level made from them may rise, in
/// shares of how far those values differ, every finer level together: the four-point rule
/// overshoots by up to an eighth of it at each level, each level half as much as the one above.
const MADE_OVERSHOOT: f64 = 0.3;

/// How far over the values it lies between a level made from them may rise by the ground's
/// roughness, in shares of the roughness of how far apart those values lie, every finer level
/// together: each level lifts by up to the roughness of its own spacing, half the last's, and
/// what one lifts the next makes more of by its overshoot and detail.
const ROUGH_LEVELS: f64 = 2.0;

fn millimeters<T: Level>(value: T) -> Meters {
    Meters(f64::from(value.millimeters()) / 1000.0)
}
