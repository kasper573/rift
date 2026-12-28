use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use imbl::OrdMap;

use super::broken::{Judged, ModuleRule, Thorough};
use super::group::Flattened;
use super::laid_scene::{AreaModules, ModuleKey};
use super::lighting::MAX_LIGHTS;
use super::prop::MAX_PROPS;
use super::standing::Area;
use super::{LaidModule, StoodLight, StrewnProp};
use crate::core::content::RowCheck;
use crate::core::ground::{GroundSize, TILE_SIDE};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{Asking, HeldParts, Laying, SceneField, ScenePart, Untold};
use crate::core::units::{GROUND_ORIGIN, Meters};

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
    /// The lights on the block of ground `at` lies on, as they are counted against its budget.
    pub fn lights_on_block(&self, at: Pos<Meters>) -> BlockLights {
        let size = self.ground_size();
        let block = Block::at(size, at);
        let ground = block.ground(size);
        let lights = self.parts.near::<StoodLight>(ground).into_iter();
        BlockLights {
            ground,
            lights: (lights.map(|(_, lit)| lit.light.at))
                .filter(|&at| Block::at(size, at) == block)
                .collect(),
            most: Budgeted::Light.most(),
        }
    }
}

/// What the ground of an area holds only so many of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Budgeted {
    Prop,
    Light,
}

impl Budgeted {
    fn per_tile(self) -> usize {
        match self {
            Budgeted::Prop => MAX_PROPS,
            Budgeted::Light => MAX_LIGHTS,
        }
    }

    /// The most a block holds.
    fn most(self) -> usize {
        self.per_tile() * (BUDGET_BLOCK * BUDGET_BLOCK) as usize
    }
}

/// A square of [`BUDGET_BLOCK`] tiles a side of an area's ground, by its column and row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Block(u32, u32);

impl Block {
    const SIDE: Meters = Meters(TILE_SIDE.0 * BUDGET_BLOCK as f64);

    fn at(size: GroundSize, at: Pos<Meters>) -> Block {
        let tile = size.tile_at(at);
        Block(tile.column / BUDGET_BLOCK, tile.row / BUDGET_BLOCK)
    }

    fn whole(self) -> Rect<Meters> {
        let Block(column, row) = self;
        let corner = Pos::new(
            GROUND_ORIGIN.x + f64::from(column) * Block::SIDE.0,
            GROUND_ORIGIN.y + f64::from(row) * Block::SIDE.0,
        );
        Rect::new(corner, Size::new(Block::SIDE.0, Block::SIDE.0))
    }

    /// The ground it covers of a ground of `size`.
    fn ground(self, size: GroundSize) -> Rect<Meters> {
        let whole = self.whole();
        whole.intersection(&size.bounds()).unwrap_or(whole)
    }

    /// The spot what is counted on it goes by, which no other block shares.
    fn middle(self) -> Rect<Meters> {
        Rect::new(self.whole().center(), Size::zero())
    }

    /// The block whose middle is at `spot`, on the ground or past its end.
    fn around(spot: Rect<Meters>) -> Block {
        let nth = |from: f64, at: f64| ((at - from) / Block::SIDE.0).floor() as u32;
        let at = spot.origin;
        Block(nth(GROUND_ORIGIN.x, at.x), nth(GROUND_ORIGIN.y, at.y))
    }
}

/// How many props or lights a module stands on a block.
#[derive(PartialEq)]
pub(super) struct OnBlock {
    what: Budgeted,
    block: Block,
    count: usize,
}

impl ScenePart<AreaModules> for OnBlock {
    fn of(module: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<OnBlock> {
        if !asking.setting::<Thorough>().0 {
            return Vec::new();
        }
        let size = asking.setting::<Judged>().size;
        let placed = match &module.module {
            LaidModule::Prop(prop) => Some(prop.at),
            _ => None,
        };
        let strewn = asking.own::<StrewnProp>().iter();
        let props = placed.into_iter().chain(strewn.map(|strewn| strewn.0.at));
        let lights = asking.own::<StoodLight>().iter().map(|lit| lit.light.at);
        let props = props.map(|at| (Budgeted::Prop, at));
        let lights = lights.map(|at| (Budgeted::Light, at));
        let mut counts: BTreeMap<(Budgeted, Block), usize> = BTreeMap::new();
        for (what, at) in props.chain(lights) {
            *counts.entry((what, Block::at(size, at))).or_default() += 1;
        }
        let counts = counts.into_iter();
        counts
            .map(|((what, block), count)| OnBlock { what, block, count })
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.block.middle())
    }
}

/// The blocks of an area's ground that hold more than they may.
#[derive(PartialEq)]
pub(super) struct BlocksOver {
    counted: Untold<HeldParts<AreaModules, OnBlock>>,
    over: OrdMap<(Budgeted, Block), Over>,
}

#[derive(Clone, PartialEq)]
struct Over {
    held: usize,
    /// The module that takes the block over, in the scene's order.
    by: ModuleKey,
}

impl SceneField<AreaModules> for BlocksOver {
    fn after(before: Option<&BlocksOver>, laying: &Laying<AreaModules>) -> BlocksOver {
        let counted = laying.held::<OnBlock>();
        let blocks: BTreeSet<Block> = match before {
            Some(before) => {
                let apart = counted.apart_from(&before.counted.0).into_iter();
                apart.map(Block::around).collect()
            }
            None => (laying.every::<OnBlock>().into_iter())
                .map(|(_, on)| on.block)
                .collect(),
        };
        let mut over = before.map_or_else(OrdMap::new, |before| before.over.clone());
        for block in blocks {
            let on_block = laying.near::<OnBlock>(block.middle());
            for what in [Budgeted::Prop, Budgeted::Light] {
                let counted = on_block.iter().filter(|(_, on)| on.what == what);
                let (mut held, mut by) = (0, None);
                for (key, on) in counted {
                    held += on.count;
                    if held > what.most() {
                        by.get_or_insert(key.node);
                    }
                }
                match by {
                    Some(by) => _ = over.insert((what, block), Over { held, by }),
                    None => _ = over.remove(&(what, block)),
                }
            }
        }
        BlocksOver {
            counted: Untold(counted),
            over,
        }
    }

    fn apart(&self, was: &BlocksOver) -> Vec<Rect<Meters>> {
        let blocks: BTreeSet<&(Budgeted, Block)> =
            self.over.keys().chain(was.over.keys()).collect();
        let apart = blocks
            .into_iter()
            .filter(|&block| self.over.get(block) != was.over.get(block));
        apart.map(|(_, block)| block.middle()).collect()
    }
}

/// Every block of an area's ground holds its share of props and lights at most.
#[derive(PartialEq)]
pub(super) struct WithinBudget;

impl ModuleRule for WithinBudget {
    fn hold(_: &Flattened, asking: &Asking<AreaModules>, check: &mut RowCheck) {
        for on in asking.own::<OnBlock>() {
            let blocks = asking.field::<BlocksOver>(on.block.middle());
            let over = blocks.over.get(&(on.what, on.block));
            let Some(over) = over.filter(|over| Some(over.by) == asking.node()) else {
                continue;
            };
            let (rule, what) = match on.what {
                Budgeted::Prop => ("too many props", "props"),
                Budgeted::Light => ("too many lights", "lights"),
            };
            let side = Block::SIDE.0;
            check.error(
                "",
                rule,
                format!("{} {what} on a {side} m square of ground", over.held),
                format!(
                    "at most {} {what} a {} m tile of ground on average over each {side} m \
                     square, {} in all",
                    on.what.per_tile(),
                    TILE_SIDE.0,
                    on.what.most(),
                ),
            );
        }
    }
}
