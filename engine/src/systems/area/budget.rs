use std::collections::HashMap;

use super::checks::module_pointer;
use super::lighting::MAX_LIGHTS;
use super::prop::MAX_PROPS;
use super::standing::Area;
use super::{Flattened, LaidModule, StoodLight, StrewnProp};
use crate::core::content::RowCheck;
use crate::core::ground::{GroundSize, TILE_SIDE};
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::{GROUND_ORIGIN, Meters};

/// Whether the props and lights `modules` stand in `area` keep within their budgets, every block of
/// its ground held to its share, naming what brings a block over it.
pub(super) fn check_budgets(area: &Area, modules: &[Flattened], check: &mut RowCheck) {
    let size = area.ground_size();
    let mut lit = BlockBudget::new(size, MAX_LIGHTS);
    let mut propped = BlockBudget::new(size, MAX_PROPS);
    let mut refuse = |placed: &Flattened, over: Option<usize>, what: &str, per_tile: usize| {
        let Some(over) = over else {
            return;
        };
        let side = TILE_SIDE.0 * f64::from(BUDGET_BLOCK);
        check.error(
            module_pointer(placed, ""),
            match what {
                "lights" => "too many lights",
                _ => "too many props",
            },
            format!("{over} {what} on a {side} m square of ground"),
            format!(
                "at most {per_tile} {what} a {} m tile of ground on average over each {side} m \
                 square, {} in all",
                TILE_SIDE.0,
                BlockBudget::most(per_tile),
            ),
        );
    };
    for (placed, key) in modules.iter().zip(&area.modules) {
        let over = match &placed.module {
            LaidModule::Prop(prop) => propped.add(prop.at),
            LaidModule::Strewn(_) => {
                let strewn = area.parts.brought::<StrewnProp>(*key).iter();
                strewn.filter_map(|strewn| propped.add(strewn.0.at)).last()
            }
            _ => continue,
        };
        refuse(placed, over, "props", MAX_PROPS);
    }
    let mut lights = area.parts.every::<StoodLight>();
    lights.sort_by_key(|(_, lit)| lit.from);
    for (by, lit_by) in lights {
        let by = area.place_of(by.node).expect("what shines is placed");
        refuse(
            &modules[by as usize],
            lit.add(lit_by.light.at),
            "lights",
            MAX_LIGHTS,
        );
    }
}

/// How many tiles a side the blocks of an area's ground are that its budgets of props and lights
/// hold over on average: as much ground as a view takes in at once, so a dense thicket or a lit
/// square stands beside a bare field.
pub const BUDGET_BLOCK: u32 = 8;

/// The lights that stand on a block of an area's ground, against the most the block may hold.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockLights {
    /// The ground the block covers.
    pub ground: Rect<Meters>,
    /// Where each light on it stands.
    pub lights: Vec<Pos<Meters>>,
    pub most: usize,
}

impl BlockLights {
    pub fn over(&self) -> bool {
        self.lights.len() > self.most
    }
}

impl Area {
    /// The lights on the block of ground `at` lies on, as the load counts them against its
    /// budget.
    pub fn lights_on_block(&self, at: Pos<Meters>) -> BlockLights {
        let size = self.ground_size();
        let block = BlockBudget::block_at(size, at);
        let ground = BlockBudget::ground_of(size, block);
        let lights = self.parts.near::<StoodLight>(ground).into_iter();
        BlockLights {
            ground,
            lights: (lights.map(|(_, lit)| lit.light.at))
                .filter(|&at| BlockBudget::block_at(size, at) == block)
                .collect(),
            most: BlockBudget::most(MAX_LIGHTS),
        }
    }
}

/// What an area stands, counted by the block of [`BUDGET_BLOCK`] tiles a side it stands on, held
/// to `per_tile` a tile of each block on average.
struct BlockBudget {
    size: GroundSize,
    per_tile: usize,
    counts: HashMap<(u32, u32), usize>,
}

impl BlockBudget {
    fn new(size: GroundSize, per_tile: usize) -> BlockBudget {
        BlockBudget {
            size,
            per_tile,
            counts: HashMap::new(),
        }
    }

    /// The most a block holds at `per_tile` a tile.
    fn most(per_tile: usize) -> usize {
        per_tile * (BUDGET_BLOCK * BUDGET_BLOCK) as usize
    }

    /// Counts one more standing at `at`: how many its block holds, where that is first more than
    /// the block may hold.
    fn add(&mut self, at: Pos<Meters>) -> Option<usize> {
        let count = self
            .counts
            .entry(BlockBudget::block_at(self.size, at))
            .or_insert(0);
        *count += 1;
        (*count == BlockBudget::most(self.per_tile) + 1).then_some(*count)
    }

    /// The block of a ground of `size` that `at` lies on, by its column and row.
    fn block_at(size: GroundSize, at: Pos<Meters>) -> (u32, u32) {
        let tile = size.tile_at(at);
        (tile.column / BUDGET_BLOCK, tile.row / BUDGET_BLOCK)
    }

    /// The ground a block of a ground of `size` covers.
    fn ground_of(size: GroundSize, (column, row): (u32, u32)) -> Rect<Meters> {
        let side = TILE_SIDE.0 * f64::from(BUDGET_BLOCK);
        let whole = Rect::new(
            Pos::new(
                GROUND_ORIGIN.x + f64::from(column) * side,
                GROUND_ORIGIN.y + f64::from(row) * side,
            ),
            Size::new(side, side),
        );
        whole.intersection(&size.bounds()).unwrap_or(whole)
    }
}
