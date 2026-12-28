use std::collections::{HashMap, HashSet};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::area_def::AreaDef;
use super::checks::module_pointer;
use super::lighting::MAX_LIGHTS;
use super::prop::MAX_PROPS;
use super::recheck::Rechecked;
use super::shaped::AreaBefore;
use super::standing::Area;
use super::{AreaId, Flattened, LaidModule, ModuleKey, StoodLight, recheck};
use crate::core::content::{Content, FileHashes, RowCheck};
use crate::core::derived;
use crate::core::derived::DerivedKey;
use crate::core::ground::{GroundSize, TILE_SIDE};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::PartsChange;
use crate::core::units::{GROUND_ORIGIN, Meters};

/// Whether the props and lights `modules` stand in `area` keep within their budgets, every block
/// of its ground held to its share, and how many of each every block holds. Where the load
/// before counted them and held the area to its rules, they are counted from its counts: what
/// went and what came since taken from and added to them, so a change costs what it changes;
/// only a block that came to hold more than its share is counted whole, to name what a count of
/// the whole area names.
pub(super) fn check_budgets(
    content: &Content,
    (id, area): (AreaId, &Area),
    modules: &[Flattened],
    (again, before): (&Rechecked, Option<&AreaBefore>),
    check: &mut RowCheck,
) -> BudgetCounts {
    if let (Rechecked::Near { scene, ground }, Some(before)) = (again, before)
        && let Some(counted) = before.counted(id.path(content))
    {
        let now = (content, area, modules);
        let (counts, over) = counted.changed_by(now, (scene, ground), before);
        if !over.is_empty() {
            let over = Rechecked::Near {
                scene: over,
                ground: Vec::new(),
            };
            count_budgets(area, modules, &over, check);
        }
        return counts;
    }
    count_budgets(area, modules, &Rechecked::Whole, check)
}

/// Counts the props and lights `modules` stand in `area` block by block, each strewn patch that
/// strews a block held to the rules `again` strewn over all of its ground for it, and refuses
/// what brings a block over its share. A block none of them reaches counts fewer than it holds.
fn count_budgets(
    area: &Area,
    modules: &[Flattened],
    again: &Rechecked,
    check: &mut RowCheck,
) -> BudgetCounts {
    let size = area.ground_size();
    let block = Meters(TILE_SIDE.0 * f64::from(BUDGET_BLOCK));
    let mut lit = BlockBudget::new(size, MAX_LIGHTS);
    let mut propped = BlockBudget::new(size, MAX_PROPS);
    let strewn: Vec<Vec<Pos<Meters>>> = modules
        .par_iter()
        .map(|placed| match &placed.module {
            LaidModule::Strewn(strewn) if again.reaches(strewn.bounds(), block) => strewn
                .expand(&area.strew_clearing)
                .map(|strewn| strewn.at)
                .collect(),
            _ => Vec::new(),
        })
        .collect();
    let mut refuse = |placed: &Flattened, over: Option<usize>, what: &str, per_tile: usize| {
        let Some(over) = over else {
            return;
        };
        let side = block.0;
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
    for (placed, strewn) in modules.iter().zip(&strewn) {
        let over = match &placed.module {
            LaidModule::Prop(prop) => propped.add(prop.at),
            LaidModule::Strewn(_) => strewn.iter().filter_map(|&at| propped.add(at)).last(),
            _ => continue,
        };
        refuse(placed, over, "props", MAX_PROPS);
    }
    let places: HashMap<ModuleKey, usize> = (area.parts.nodes().into_iter().zip(0..))
        .map(|((module, _), place)| (module, place))
        .collect();
    let mut lights = area.parts.every::<StoodLight>();
    lights.sort_by_key(|(_, lit)| lit.from);
    for (by, lit_by) in lights {
        refuse(
            &modules[places[&by.node]],
            lit.add(lit_by.light.at),
            "lights",
            MAX_LIGHTS,
        );
    }
    BudgetCounts {
        props: propped.counts,
        lights: lit.counts,
    }
}

/// How many props and lights each block of an area's ground holds, as a thorough load counted
/// them.
#[derive(Clone, Debug, Default)]
pub struct BudgetCounts {
    pub(super) props: HashMap<(u32, u32), usize>,
    pub(super) lights: HashMap<(u32, u32), usize>,
}

/// The counts of an area as the derived store keeps them: every block that holds anything.
#[derive(Serialize, Deserialize)]
struct KeptBudgetCounts {
    props: Vec<((u32, u32), usize)>,
    lights: Vec<((u32, u32), usize)>,
}

impl BudgetCounts {
    /// Keeps the counts of the area `id` in the derived store, under what `content`'s files read
    /// as: whatever load comes after a load of the same files, in this run or a later one,
    /// counts from them.
    pub(super) fn keep(&self, content: &Content, id: AreaId) {
        let (Some(store), Some(key)) = (derived::store(), counts_key(content, id.path(content)))
        else {
            return;
        };
        let kept = KeptBudgetCounts {
            props: self
                .props
                .iter()
                .map(|(&block, &held)| (block, held))
                .collect(),
            lights: self
                .lights
                .iter()
                .map(|(&block, &held)| (block, held))
                .collect(),
        };
        if let Ok(bytes) = serde_json::to_vec(&kept) {
            store.write(&key, &bytes);
        }
    }

    /// The counts the derived store keeps of the area at `path` as `content`'s files read.
    pub(super) fn kept(content: &Content, path: &str) -> Option<BudgetCounts> {
        let bytes = derived::store()?.read(&counts_key(content, path)?)?;
        let kept: KeptBudgetCounts = serde_json::from_slice(&bytes).ok()?;
        Some(BudgetCounts {
            props: kept.props.into_iter().collect(),
            lights: kept.lights.into_iter().collect(),
        })
    }

    /// These counts, of the area as it was `before`, as the area and its modules `now` change
    /// them: by the modules gone and come where its `scene` differs, and by what each patch
    /// left as it was strews otherwise where the `ground` differs or the ground its props keep
    /// clear of does. With them, the blocks that now hold more than their share.
    fn changed_by(
        &self,
        (content, area, modules): (&Content, &Area, &[Flattened]),
        (scene, ground): (&[Rect<Meters>], &[Rect<Meters>]),
        before: &AreaBefore,
    ) -> (BudgetCounts, Vec<Rect<Meters>>) {
        let size = area.ground_size();
        let (now, was) = (&area.strew_clearing, &before.area.strew_clearing);
        let (gone, come) = if scene.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            recheck::modules_apart((before.content, before.modules), (content, modules))
        };
        let mut shifts: Vec<(Counted, Pos<Meters>, bool)> = Vec::new();
        let apart = [
            (&gone, before.modules, was, false),
            (&come, modules, now, true),
        ];
        for (places, modules, clearing, more) in apart {
            for placed in places.iter().map(|&place| &modules[place]) {
                match &placed.module {
                    LaidModule::Prop(prop) => shifts.push((Counted::Prop, prop.at, more)),
                    LaidModule::Strewn(strewn) => shifts.extend(
                        strewn
                            .expand(clearing)
                            .map(|strewn| (Counted::Prop, strewn.at, more)),
                    ),
                    _ => {}
                }
            }
        }
        let change = PartsChange::between(Some(&before.area.parts), &area.parts);
        for (lights, more) in [
            (change.went::<StoodLight>(), false),
            (change.came::<StoodLight>(), true),
        ] {
            shifts.extend((lights.iter()).map(|(_, lit)| (Counted::Light, lit.light.at, more)));
        }
        let mut stretches = ground.to_vec();
        if !scene.is_empty() {
            stretches.extend(now.changes_from(was));
        }
        if !stretches.is_empty() {
            let come: HashSet<usize> = come.into_iter().collect();
            let strewn_otherwise: Vec<(Pos<Meters>, bool)> = modules
                .par_iter()
                .enumerate()
                .filter(|(place, _)| !come.contains(place))
                .flat_map_iter(|(_, placed)| {
                    let LaidModule::Strewn(strewn) = &placed.module else {
                        return Vec::new();
                    };
                    let mix = &strewn.scatter;
                    let reach = mix
                        .props
                        .iter()
                        .filter_map(|&prop| now.strewn_footprint(prop)?.reach())
                        .map(|reach| reach.0 * f64::from(mix.size.max))
                        .fold(0.0, f64::max);
                    let bounds = strewn.bounds();
                    let near: Vec<Rect<Meters>> = stretches
                        .iter()
                        .map(|stretch| stretch.inflate(reach, reach))
                        .filter(|stretch| stretch.intersects(&bounds))
                        .collect();
                    if near.is_empty() {
                        return Vec::new();
                    }
                    let within = |at| near.iter().any(|stretch| stretch.contains(at));
                    strewn.grows_otherwise(within, now, was).collect()
                })
                .collect();
            shifts.extend(
                strewn_otherwise
                    .into_iter()
                    .map(|(at, more)| (Counted::Prop, at, more)),
            );
        }
        let mut counts = self.clone();
        let mut touched: HashSet<(u32, u32)> = HashSet::new();
        for (counted, at, more) in shifts {
            let block = BlockBudget::block_at(size, at);
            let held = match counted {
                Counted::Prop => &mut counts.props,
                Counted::Light => &mut counts.lights,
            }
            .entry(block)
            .or_insert(0);
            *held = if more {
                *held + 1
            } else {
                held.saturating_sub(1)
            };
            touched.insert(block);
        }
        let holds = |held: &HashMap<(u32, u32), usize>, block| held.get(block).copied();
        let over = touched
            .iter()
            .filter(|block| {
                holds(&counts.props, block) > Some(BlockBudget::most(MAX_PROPS))
                    || holds(&counts.lights, block) > Some(BlockBudget::most(MAX_LIGHTS))
            })
            .map(|&block| BlockBudget::ground_of(size, block))
            .collect();
        (counts, over)
    }
}

/// What the counts of the area at `path` are kept under: every file of `content` they may rest
/// on as it reads, which is every file but those of other areas. None where the load hashed no
/// files.
fn counts_key(content: &Content, path: &str) -> Option<DerivedKey> {
    let hashes = &content.try_built::<FileHashes>()?.0;
    let others: Vec<String> = content
        .ids::<AreaDef>()
        .map(|area| area.path(content))
        .filter(|area| *area != path)
        .map(|area| format!("{area}/"))
        .collect();
    let rests_on = hashes
        .iter()
        .filter(|(file, _)| !others.iter().any(|other| file.starts_with(other)))
        .flat_map(|(file, hash)| [file.as_bytes(), hash.hash.as_bytes()]);
    Some(DerivedKey::of(
        "area budget counts",
        [path.as_bytes()].into_iter().chain(rests_on),
    ))
}

/// What a block's budgets count.
#[derive(Clone, Copy)]
enum Counted {
    Prop,
    Light,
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
