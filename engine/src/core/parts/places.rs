use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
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
    /// How many of the cells are of each size.
    sizes: BTreeMap<u8, u32>,
}

/// A cell by its size, the finest first, its row and its column.
type PlaceCell = (u8, i32, i32);

const FINEST_SIDE: f64 = 8.0;
// Every size anything is filed under is looked through wherever something is asked for, and worlds ask
// many times a tick: few sizes far apart cost less than the more that is passed over in each cell.
const SIDE_GROWS: f64 = 4.0;
const COARSEST: u8 = 20;
/// How many cells of a size are looked up one by one: more are passed over in their order, which costs
/// as much to begin as looking a few of them up.
const LOOKED_UP: i64 = 16;

impl<T> Default for Places<T> {
    fn default() -> Places<T> {
        Places {
            cells: OrdMap::new(),
            sizes: BTreeMap::new(),
        }
    }
}

impl<T: Copy + Ord> Places<T> {
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn put(&mut self, thing: T, covers: Rect<Meters>) {
        for cell in filed_under(covers) {
            let filed = self.cells.entry(cell).or_default();
            if filed.is_empty() {
                *self.sizes.entry(cell.0).or_default() += 1;
            }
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
                if let Entry::Occupied(mut left) = self.sizes.entry(cell.0) {
                    *left.get_mut() -= 1;
                    if *left.get() == 0 {
                        left.remove();
                    }
                }
            }
        }
    }

    /// Everything that may reach into `within`, each once and in order: all that does, and some a
    /// little outside it.
    pub fn within(&self, within: Rect<Meters>) -> Vec<T> {
        let mut found = Vec::new();
        for &size in self.sizes.keys() {
            let (low, high) = (cell_at(size, within.min()), cell_at(size, within.max()));
            let across = |low: i32, high: i32| i64::from(high) - i64::from(low) + 1;
            if across(low.1, high.1).saturating_mul(across(low.2, high.2)) <= LOOKED_UP {
                let filed = cells_between(low, high).filter_map(|cell| self.cells.get(&cell));
                filed.for_each(|filed| found.extend_from_slice(filed));
            } else {
                self.take_cells(low, high, &mut found);
            }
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
    let fits = |size: &u8| widest <= side_of(*size);
    let size = (0..COARSEST).find(fits).unwrap_or(COARSEST);
    let (low, high) = (cell_at(size, covers.min()), cell_at(size, covers.max()));
    cells_between(low, high)
}

fn cells_between(low: PlaceCell, high: PlaceCell) -> impl Iterator<Item = PlaceCell> {
    (low.1..=high.1).flat_map(move |row| (low.2..=high.2).map(move |column| (low.0, row, column)))
}

fn cell_at(size: u8, at: Pos<Meters>) -> PlaceCell {
    let side = side_of(size);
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

fn side_of(size: u8) -> f64 {
    FINEST_SIDE * SIDE_GROWS.powi(size.into())
}
