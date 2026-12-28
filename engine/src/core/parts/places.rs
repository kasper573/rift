use std::sync::Arc;

use imbl::OrdMap;

use crate::core::math::{Pos, Rect};
use crate::core::units::Meters;

/// Things found by the ground they cover. One that is put in or taken out costs only itself, and a
/// copy shares all that it holds with what it was copied from.
///
/// Each is filed under the cells of the size that fits it, at most four of them, so one as wide as
/// the world is found as fast as a pebble.
#[derive(Clone)]
pub struct Places<T> {
    cells: OrdMap<PlaceCell, Arc<[T]>>,
}

/// A cell by how many times the finest side is doubled to make its own, its row and its column.
type PlaceCell = (u8, i32, i32);

const FINEST_SIDE: f64 = 4.0;
const COARSEST: u8 = 40;

impl<T> Default for Places<T> {
    fn default() -> Places<T> {
        Places {
            cells: OrdMap::new(),
        }
    }
}

impl<T: Copy + Ord> Places<T> {
    pub fn put(&mut self, thing: T, covers: Rect<Meters>) {
        for cell in filed_under(covers) {
            let filed = self.cells.entry(cell).or_default();
            if let Err(at) = filed.binary_search(&thing) {
                let (before, after) = filed.split_at(at);
                *filed = [before, &[thing], after].concat().into();
            }
        }
    }

    pub fn take(&mut self, thing: T, covers: Rect<Meters>) {
        for cell in filed_under(covers) {
            let Some(filed) = self.cells.get_mut(&cell) else {
                continue;
            };
            *filed = filed.iter().copied().filter(|&at| at != thing).collect();
            if filed.is_empty() {
                self.cells.remove(&cell);
            }
        }
    }

    /// Everything that may reach into `within`, each once and in order: all that does, and some a
    /// little outside it.
    pub fn within(&self, within: Rect<Meters>) -> Vec<T> {
        let mut found = Vec::new();
        let mut finest = self.cells.get_min().map(|((size, ..), _)| *size);
        while let Some(size) = finest {
            let (low, high) = (cell_at(size, within.min()), cell_at(size, within.max()));
            self.take_cells(low, high, &mut found);
            let coarser = (size + 1, i32::MIN, i32::MIN);
            finest = self.cells.range(coarser..).next().map(|(cell, _)| cell.0);
        }
        found.sort_unstable();
        found.dedup();
        found
    }

    /// Passes over the rows from `low` to `high` something is filed in, and of each only the cells
    /// between their columns.
    fn take_cells(&self, low: PlaceCell, high: PlaceCell, found: &mut Vec<T>) {
        let size = low.0;
        let mut from = low;
        'rows: while from <= high {
            for (&(_, row, column), filed) in self.cells.range(from..=high) {
                if column < low.2 {
                    from = (size, row, low.2);
                    continue 'rows;
                }
                if column > high.2 {
                    from = (size, row.saturating_add(1), low.2);
                    continue 'rows;
                }
                found.extend_from_slice(filed);
            }
            return;
        }
    }
}

fn filed_under(covers: Rect<Meters>) -> impl Iterator<Item = PlaceCell> {
    let widest = covers.size.width.max(covers.size.height);
    let fits = |size: &u8| widest <= FINEST_SIDE * f64::from(*size).exp2();
    let size = (0..COARSEST).find(fits).unwrap_or(COARSEST);
    let (low, high) = (cell_at(size, covers.min()), cell_at(size, covers.max()));
    (low.1..=high.1).flat_map(move |row| (low.2..=high.2).map(move |column| (size, row, column)))
}

fn cell_at(size: u8, at: Pos<Meters>) -> PlaceCell {
    let side = FINEST_SIDE * f64::from(size).exp2();
    let cell = |along: f64| {
        let cell = (along / side).floor();
        let cell = if size == COARSEST {
            cell.clamp(-1.0, 0.0)
        } else {
            cell
        };
        cell as i32
    };
    (size, cell(at.y), cell(at.x))
}
