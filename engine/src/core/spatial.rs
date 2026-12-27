//! Extents on the ground filed by the square cells each covers, so whatever asks what lies near a
//! point or within a box passes over only the cells there, however much lies elsewhere.

use crate::core::math::{Offset, Pos, Rect};
use crate::core::units::Meters;

#[derive(Clone, Debug)]
pub struct SpatialIndex {
    cell: Meters,
    /// Each extent's index under every cell it covers, ordered by cell, row by row, with the first
    /// cell it covers, so a query spanning several of its cells takes it once: each cell packed
    /// into one key that orders as the cells do.
    filed: Vec<(u64, u64, u32)>,
    /// The first and last cell any filed extent covers, so a query reaching none of them ends at
    /// once.
    bounds: Option<(Cell, Cell)>,
    /// The extents wider or taller than [`WIDEST_FILED`] cells, each with the first and last cell
    /// it covers, held apart rather than filed under every cell they cover: few of them, each
    /// asked of every query.
    wide: Vec<(Cell, Cell, u32)>,
}

/// The most cells along a side an extent is filed under.
const WIDEST_FILED: i32 = 16;

type Cell = (i32, i32);

impl SpatialIndex {
    pub fn new(cell: Meters) -> SpatialIndex {
        SpatialIndex {
            cell,
            filed: Vec::new(),
            bounds: None,
            wide: Vec::new(),
        }
    }

    /// Files `extents` anew, each by its place among them.
    pub fn refile(&mut self, extents: impl IntoIterator<Item = Rect<Meters>>) {
        let cell = self.cell;
        self.refile_spans(
            extents
                .into_iter()
                .map(|extent| (cell_of(cell, extent.min()), cell_of(cell, extent.max()))),
        );
    }

    /// Files `spots` anew, each by its place among them: extents of no size, each under one cell.
    pub fn refile_spots(&mut self, spots: impl IntoIterator<Item = Pos<Meters>>) {
        let cell = self.cell;
        self.refile_spans(spots.into_iter().map(|spot| {
            let at = cell_of(cell, spot);
            (at, at)
        }));
    }

    fn refile_spans(&mut self, spans: impl Iterator<Item = (Cell, Cell)>) {
        self.filed.clear();
        self.bounds = None;
        self.wide.clear();
        for (index, (first, last)) in spans.enumerate() {
            let holds_nothing = last.0 < first.0 || last.1 < first.1;
            if holds_nothing {
                continue;
            }
            let wide = |first: i32, last: i32| last >= first.saturating_add(WIDEST_FILED);
            if wide(first.0, last.0) || wide(first.1, last.1) {
                self.wide.push((first, last, index as u32));
                continue;
            }
            for row in first.0..=last.0 {
                for column in first.1..=last.1 {
                    self.filed
                        .push((packed((row, column)), packed(first), index as u32));
                }
            }
            self.widen(first, last);
        }
        self.sort_filed();
    }

    fn widen(&mut self, first: Cell, last: Cell) {
        self.bounds = Some(match self.bounds {
            None => (first, last),
            Some((low, high)) => (
                (low.0.min(first.0), low.1.min(first.1)),
                (high.0.max(last.0), high.1.max(last.1)),
            ),
        });
    }

    /// Orders what is filed by cell, row by row: however far apart the extents lie, the order
    /// costs only as much as there is filed.
    fn sort_filed(&mut self) {
        self.filed.sort_unstable_by_key(|&(cell, ..)| cell);
    }

    /// The indices of the extents that may lie within `within` of `from`, in no particular order:
    /// every one that does, and some a little farther.
    pub fn near(&self, from: Pos<Meters>, within: Meters) -> impl Iterator<Item = usize> + '_ {
        let reach = Offset::new(within.0, within.0);
        self.within(Rect::from_points([from - reach, from + reach]))
    }

    /// The indices of the extents that may reach into `reach`, each once, in no particular order:
    /// every one that does, and some a little outside it. It passes over only the rows of cells
    /// something is filed in, so a query costs what it finds, however wide.
    pub fn within(&self, reach: Rect<Meters>) -> impl Iterator<Item = usize> + '_ {
        let low = cell_of(self.cell, reach.min());
        let high = cell_of(self.cell, reach.max());
        let wide = self.wide.iter().filter_map(move |&(first, last, index)| {
            (first.0 <= high.0 && last.0 >= low.0 && first.1 <= high.1 && last.1 >= low.1)
                .then_some(index as usize)
        });
        self.filed_within(low, high).chain(wide)
    }

    /// The indices of the extents filed under the cells from `low` to `high`, each once.
    fn filed_within(&self, low: Cell, high: Cell) -> impl Iterator<Item = usize> + '_ {
        let (low, high, mut at) = match self.bounds {
            Some((first, last))
                if high.0 >= first.0 && low.0 <= last.0 && high.1 >= first.1 && low.1 <= last.1 =>
            {
                let low = (low.0.max(first.0), low.1.max(first.1));
                let high = (high.0.min(last.0), high.1.min(last.1));
                (low, high, self.first_from(low))
            }
            _ => ((0, 0), (0, 0), self.filed.len()),
        };
        std::iter::from_fn(move || {
            loop {
                let &(cell, first, index) = self.filed.get(at)?;
                let (cell, first) = (unpacked(cell), unpacked(first));
                if cell.0 > high.0 {
                    return None;
                }
                if cell.1 < low.1 {
                    at = self.first_from((cell.0, low.1));
                    continue;
                }
                if cell.1 > high.1 {
                    at = self.first_from((cell.0 + 1, low.1));
                    continue;
                }
                at += 1;
                if cell == (first.0.max(low.0), first.1.max(low.1)) {
                    return Some(index as usize);
                }
            }
        })
    }

    /// Where among what is filed the first under `cell` or after it lies.
    fn first_from(&self, cell: Cell) -> usize {
        let cell = packed(cell);
        self.filed.partition_point(|&(filed, ..)| filed < cell)
    }
}

/// `cell` as a key that orders as cells do, row by row.
fn packed((row, column): Cell) -> u64 {
    let flip = |at: i32| u64::from((at as u32) ^ 0x8000_0000);
    flip(row) << 32 | flip(column)
}

fn unpacked(key: u64) -> Cell {
    let flip = |half: u64| ((half as u32) ^ 0x8000_0000) as i32;
    (flip(key >> 32), flip(key & 0xFFFF_FFFF))
}

fn cell_of(cell: Meters, at: Pos<Meters>) -> Cell {
    (
        (at.y / cell.0).floor() as i32,
        (at.x / cell.0).floor() as i32,
    )
}
