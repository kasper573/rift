//! The props of an area's scenery and the copies its covers strew, as the GPU draws them from the
//! scenery's arena. Every chunk the sight reaches holds its props there, and the copies of every
//! piece of its covers the view shows from as near as the sight's eyes may come: those it tells
//! apart as they are strewn, short of those the GPU thins away at that distance however near the
//! eye comes, and of a crowd it doesn't tell apart as few as the grain leaves, each grown to cover
//! as much. A chunk is worked out off the frame from the area's content and its ground once the
//! ground under it has loaded, nearest the sight first, and sent to the GPU within the frame's
//! upload budget, standing in for what stood there until it does. A chunk the sight leaves past
//! what it keeps is let go.

use std::collections::VecDeque;
use std::sync::Arc;

use bevy::gltf::{Gltf, GltfMaterial};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{AsyncComputeTaskPool, Task};

use super::covers::CopyPiece;
use super::expand::{self, ChunkSpan, PaintChunk, SceneryChunk, SourcesByChunk};
use super::plan::{AHEAD, Detail, KEEP_SHARE, OFF_MIDDLE, Plan, Seen, Sight};
use super::props;
use super::{Shortfall, Shortfalls, Streaming, distance_to, ground_loaded};
use crate::core::assets;
use crate::core::content::load::FileHashes;
use crate::core::content::{Content, ImageRef};
use crate::core::ground::{Heightfield, LaidGround, PaintMap};
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::render::camera::Lens;
use crate::core::render::world::cover::{self, Place};
use crate::core::render::world::gpu::arena::{
    ChunkAnchor, ChunkPlace, DressedProp, InstanceArena, InstanceChange, InstanceChanges,
    InstanceRecord, ModelSize, PropModels,
};
use crate::core::render::world::gpu::atlas::TerrainAtlas;
use crate::core::render::world::gpu::canopy::{Canopy, CanopySpot, StandLook};
use crate::core::render::world::gpu::impostor::{
    self, AtlasKey, BakeMaterialKey, ImpostorFrame, ImpostorStore, LookBakeKey, LookFromAbove,
    WearBakeKey,
};
use crate::core::render::world::gpu::upload;
use crate::core::render::world::lod::GRAIN_PIXELS;
use crate::core::render::world::material::{self, MaterialLook, WorldMaterial};
use crate::core::units::{GROUND_ORIGIN, MeterSize, Meters};
use crate::core::vfx::shader::CompiledVfxShaders;
use crate::systems::area::prop::{PropDef, PropId, Scatter};
use crate::systems::area::{Area, AreaModule, PropPlacement, SnapSurfaces};

/// What a scenery holds in its arena: the lots standing there, by their keys, those being worked
/// out and those worked out waiting for room in a frame's budget, the models of every prop they
/// draw, held so they stay loaded while any of them stands, what they draw dressed in its
/// materials, and the lots standing for ground since sculpted or painted anew.
pub(super) struct Instances {
    arena: InstanceArena,
    copies: Arc<[CopyPiece]>,
    /// Every prop the area stands, placed or scattered: the far field keeps those of them whose
    /// models are wide enough to show, and the canopy shows the rest from above, so every one's
    /// model is wanted until its size and its look from above are known.
    area_props: Arc<[PropId]>,
    /// Which of the area's prop sources reach each chunk, for the lots worked out off the frame.
    filed: Arc<SourcesByChunk>,
    /// How big each area prop's model is, as far as the models have been prepared.
    sizes: HashMap<PropId, ModelSize>,
    /// What each area prop looks like from above, as far as the impostors have been baked or read.
    looks: HashMap<PropId, LookFromAbove>,
    /// The atlas each area prop is drawn from afar by, as far as their dress is known, wanted for
    /// its look from above.
    impostor_keys: HashMap<PropId, AtlasKey>,
    canopy: CanopyLaying,
    /// How many props the content holds: the arena draws the copies of a cover's pieces after
    /// them.
    props: u32,
    expanding: HashMap<u64, (Lot, Task<Expanded>)>,
    expanded: VecDeque<(u64, Lot, Expanded)>,
    models: HashMap<PropId, Handle<Gltf>>,
    dressed: HashSet<Drawn>,
    standing: HashMap<u64, Standing>,
    stale: HashSet<u64>,
    /// Counts each time the props standing change.
    props_revision: u64,
    wanted: Option<Wanted>,
}

/// The lots the latest plan wants, worked out once for it: whether every one of them stood fresh
/// and dressed when they were last gone over, with nothing standing changed since, so that a
/// plan wanting the same lots has nothing to stand; whether they stood so already for the plan
/// before; and whether what the plan doesn't keep has been let go of since.
struct Wanted {
    plan: Arc<Plan>,
    lots: Vec<Lot>,
    /// Whether every area prop's size was known when the lots were worked out: the far field
    /// reaches as far as the largest shows, so the lots are worked out again once they all are.
    sized: bool,
    stood: bool,
    carried: bool,
    cleared: bool,
}

impl Instances {
    /// What the arena of an area holding the content's props and strewing `copies` holds.
    pub(super) fn new(content: &Content, area: &Area, copies: Arc<[CopyPiece]>) -> Instances {
        Instances {
            arena: InstanceArena::default(),
            copies,
            area_props: area.prop_kinds.clone(),
            filed: area.sources_by_chunk.clone(),
            sizes: HashMap::default(),
            looks: HashMap::default(),
            impostor_keys: HashMap::default(),
            canopy: CanopyLaying::default(),
            props: content.table::<PropDef>().len() as u32,
            expanding: HashMap::default(),
            expanded: VecDeque::new(),
            models: HashMap::default(),
            dressed: HashSet::default(),
            standing: HashMap::default(),
            stale: HashSet::default(),
            props_revision: 0,
            wanted: None,
        }
    }

    /// How many props stand in the arena.
    pub(super) fn props(&self) -> u32 {
        self.counted(|lot| matches!(lot, Lot::Props(_)))
    }

    /// How many copies of its covers' pieces stand in the arena.
    pub(super) fn copies(&self) -> u32 {
        self.counted(|lot| matches!(lot, Lot::Copies(..)))
    }

    /// The place among the area's prop sources of the module standing the instance at
    /// `instance` among the arena's, none for a cover's copy.
    pub(super) fn source_of(&self, instance: u32) -> Option<u32> {
        let (key, local) = self.arena.chunk_of(instance)?;
        self.standing
            .get(&key)?
            .sources
            .get(local as usize)
            .copied()
            .flatten()
    }

    /// How many of the arena's instances, near and in the far field alike, stand for a module
    /// among the area's prop sources `stood` takes.
    pub(super) fn count_standing_for(&self, stood: impl Fn(u32) -> bool) -> usize {
        self.standing
            .values()
            .flat_map(|standing| &standing.sources)
            .filter(|source| source.is_some_and(&stood))
            .count()
    }

    /// Every instance among the arena's that a module among the area's prop sources `stood`
    /// takes stands near, where the module stands whole; the far field's are left out.
    pub(super) fn standing_for(&self, stood: impl Fn(u32) -> bool) -> Vec<u32> {
        self.standing
            .iter()
            .filter(|(_, standing)| !matches!(standing.lot, Lot::Far(..)))
            .filter_map(|(key, standing)| Some((self.arena.first_of(*key)?, standing)))
            .flat_map(|(first, standing)| {
                standing
                    .sources
                    .iter()
                    .enumerate()
                    .filter(|(_, source)| source.is_some_and(&stood))
                    .map(move |(at, _)| first + at as u32)
            })
            .collect()
    }

    /// Takes in the area's prop sources changed, the props they stood standing until what
    /// replaces them does: the lots of props on the stretches of its ground in `touched` stand
    /// anew, and every other lot keeps standing, each of its props standing for the source
    /// `moved` tells, by its place before.
    pub(super) fn sources_changed(
        &mut self,
        area: &Area,
        touched: &[Rect<Meters>],
        moved: impl Fn(u32) -> Option<u32>,
    ) {
        let ground = area.size.bounds();
        self.area_props = area.prop_kinds.clone();
        self.filed = area.sources_by_chunk.clone();
        let props = |lot: &Lot| matches!(lot, Lot::Props(_) | Lot::Far(..));
        self.expanding.retain(|_, (lot, _)| !props(lot));
        self.expanded.retain(|(_, lot, _)| !props(lot));
        for (key, standing) in &mut self.standing {
            if !props(&standing.lot) {
                continue;
            }
            for source in &mut standing.sources {
                *source = source.and_then(&moved);
            }
            let bounds = standing.lot.bounds(ground);
            if touched.iter().any(|stretch| stretch.intersects(&bounds)) {
                self.stale.insert(*key);
            }
        }
        self.props_revision += 1;
        self.canopy.sources_revision += 1;
        self.wanted = None;
    }

    /// A number that changes each time the props standing in the arena do.
    pub(super) fn props_revision(&self) -> u64 {
        self.props_revision
    }

    fn counted(&self, of: impl Fn(Lot) -> bool) -> u32 {
        self.standing
            .values()
            .filter(|standing| of(standing.lot))
            .map(|standing| standing.instances)
            .sum()
    }

    /// Works out anew what stands on the stretches of `ground` in `changed`, sculpted or painted
    /// anew, what stands there standing until what replaces it does.
    pub(super) fn ground_changed(&mut self, ground: Rect<Meters>, changed: &[Rect<Meters>]) {
        let touched = |lot: &Lot| {
            let bounds = lot.bounds(ground);
            changed.iter().any(|stretch| stretch.intersects(&bounds))
        };
        self.expanding.retain(|_, (lot, _)| !touched(lot));
        self.expanded.retain(|(_, lot, _)| !touched(lot));
        self.stale.extend(
            self.standing
                .iter()
                .filter(|(_, standing)| touched(&standing.lot))
                .map(|(key, _)| *key),
        );
        self.wanted = None;
    }
}

/// What a chunk of the arena holds: the props standing in a chunk of the ground, the copies its
/// covers strew there as a view shows them from as near as a detail, or the far field's props
/// over a tile of chunks, those wide enough to show from as far as a detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Lot {
    Props(SceneryChunk),
    Copies(SceneryChunk, Detail),
    Far(FarTile, Detail),
}

impl Lot {
    /// The ground the lot stands over.
    fn bounds(self, ground: Rect<Meters>) -> Rect<Meters> {
        match self {
            Lot::Props(chunk) | Lot::Copies(chunk, _) => chunk.bounds(ground),
            Lot::Far(tile, _) => tile.bounds(ground),
        }
    }

    /// Whether `other` stands over the same ground as this lot, at whatever detail.
    fn same_place(self, other: Lot) -> bool {
        match (self, other) {
            (Lot::Props(a), Lot::Props(b)) | (Lot::Copies(a, _), Lot::Copies(b, _)) => a == b,
            (Lot::Far(a, _), Lot::Far(b, _)) => a == b,
            _ => false,
        }
    }

    /// The two keys the lot may stand at in the arena: one for what stands, the other for what
    /// replaces it.
    fn keys(self) -> [u64; 2] {
        let (kind, index) = match self {
            Lot::Props(chunk) => (
                0,
                u64::from(chunk.row) << PLACE_BITS | u64::from(chunk.column),
            ),
            Lot::Copies(chunk, _) => (
                COPIES_KEY,
                u64::from(chunk.row) << PLACE_BITS | u64::from(chunk.column),
            ),
            Lot::Far(tile, _) => (
                FAR_KEY,
                u64::from(tile.level) << (2 * FAR_PLACE_BITS)
                    | u64::from(tile.row) << FAR_PLACE_BITS
                    | u64::from(tile.column),
            ),
        };
        [kind | index, kind | REPLACING_KEY | index]
    }

    /// How the arena stands the lot: near, or in the far field.
    fn place(self) -> ChunkPlace {
        match self {
            Lot::Props(_) | Lot::Copies(..) => ChunkPlace::Near,
            Lot::Far(..) => ChunkPlace::Far,
        }
    }

    /// Where the lot's instances are told from: the corner of the ground it stands over, the
    /// corner of its first chunk.
    fn anchor(self, ground: Rect<Meters>) -> ChunkAnchor {
        let (at, first) = match self {
            Lot::Props(chunk) | Lot::Copies(chunk, _) => (chunk.bounds(ground).origin, chunk),
            Lot::Far(tile, _) => (tile.bounds(ground).origin, tile.first_chunk()),
        };
        ChunkAnchor {
            at,
            cell: IVec2::new(first.column as i32, first.row as i32),
            side: SceneryChunk::SIDE,
        }
    }
}

/// A tile of the far field: `FAR_CHUNKS` chunks of the ground a side at the finest level, twice
/// as many each level up, by its level and its place among the tiles of that level across and
/// down from the ground's corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FarTile {
    level: u8,
    column: u32,
    row: u32,
}

impl FarTile {
    /// How far a tile of `level` reaches along each side.
    fn side(level: u8) -> f64 {
        SceneryChunk::SIDE.0 * f64::from(FAR_CHUNKS << level)
    }

    /// Every tile of `level` of `ground` that `rect` reaches into, row by row.
    fn within(
        ground: Rect<Meters>,
        level: u8,
        rect: Rect<Meters>,
    ) -> impl Iterator<Item = FarTile> {
        let side = FarTile::side(level);
        let across = (ground.size.width / side).ceil() as u32;
        let down = (ground.size.height / side).ceil() as u32;
        let first = |at: f64, origin: f64, count: u32| {
            (((at - origin) / side).floor() as i64).clamp(0, i64::from(count)) as u32
        };
        let past = |at: f64, origin: f64, count: u32| {
            ((((at - origin) / side).floor() as i64) + 1).clamp(0, i64::from(count)) as u32
        };
        let columns = first(rect.min_x(), ground.origin.x, across)
            ..past(rect.max_x(), ground.origin.x, across);
        let rows =
            first(rect.min_y(), ground.origin.y, down)..past(rect.max_y(), ground.origin.y, down);
        rows.flat_map(move |row| {
            columns
                .clone()
                .map(move |column| FarTile { level, column, row })
        })
    }

    fn bounds(self, ground: Rect<Meters>) -> Rect<Meters> {
        let side = FarTile::side(self.level);
        Rect::new(
            Pos::new(
                ground.origin.x + f64::from(self.column) * side,
                ground.origin.y + f64::from(self.row) * side,
            ),
            Size::new(side, side),
        )
    }

    /// The four tiles of the level below that make this one up.
    fn children(self) -> [FarTile; 4] {
        let level = self.level - 1;
        let (column, row) = (self.column * 2, self.row * 2);
        [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, y)| FarTile {
            level,
            column: column + x,
            row: row + y,
        })
    }

    /// The first chunk of the ground the tile covers.
    fn first_chunk(self) -> SceneryChunk {
        let chunks = FAR_CHUNKS << self.level;
        SceneryChunk {
            column: self.column * chunks,
            row: self.row * chunks,
        }
    }

    /// The chunks of `ground` the tile covers.
    fn chunks(self, ground: Rect<Meters>) -> ChunkSpan {
        let first = self.first_chunk();
        let chunks = FAR_CHUNKS << self.level;
        let across = across(ground);
        let down = (ground.size.height / SceneryChunk::SIDE.0).ceil() as u32;
        ChunkSpan {
            columns: first.column..(first.column + chunks).min(across),
            rows: first.row..(first.row + chunks).min(down),
        }
    }
}

const COPIES_KEY: u64 = 1 << 63;
const REPLACING_KEY: u64 = 1 << 62;
const FAR_KEY: u64 = 1 << 61;
/// The bits of a key the column of a lot's place takes, under its row's.
const PLACE_BITS: u32 = 30;
/// The bits of a far lot's key its tile's column and its row each take, under its level's.
const FAR_PLACE_BITS: u32 = 28;
/// The chunks a far tile of the finest level spans each way.
const FAR_CHUNKS: u32 = 8;
/// How wide a far tile is at the most, as a share of how far it lies from the eye: the far field
/// takes in coarser tiles the farther it reaches, so however far it reaches, it takes in a few
/// tiles for each doubling of the distance.
const FAR_TILE_SHARE: f64 = 0.5;

/// A lot standing in the arena, what it draws, how many instances it holds, and for a lot of
/// props the place among the area's prop sources of the module standing each, none for one since
/// changed while the lot stands until what replaces it does.
struct Standing {
    lot: Lot,
    drawn: HashSet<Drawn>,
    instances: u32,
    sources: Vec<Option<u32>>,
    /// The key of what stood at the lot's place before, drawn on until this lot is dressed, so
    /// the place is never bare while the models it needs load.
    replacing: Option<u64>,
}

/// What an instance in the arena is drawn as: a prop, or a copy strewn by a piece of the covers,
/// by its place among the scenery's copy pieces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Drawn {
    Prop(PropId),
    Copy(usize),
}

impl Drawn {
    /// The prop the arena draws it as: a prop by its place among the content's, a piece's copies
    /// after all of them.
    fn id(self, props: u32) -> u32 {
        match self {
            Drawn::Prop(prop) => prop.index() as u32,
            Drawn::Copy(piece) => props + piece as u32,
        }
    }
}

/// A lot worked out: its instances, what they are drawn as, and for a lot of props the place
/// among the area's prop sources of the module standing each, none for one a stand grows.
struct Expanded {
    records: Vec<InstanceRecord>,
    drawn: HashSet<Drawn>,
    sources: Vec<Option<u32>>,
}

/// How big each prop's model is, for the far field to keep the props wide enough to show: none
/// until every model of the area's props is prepared.
type Extents = Arc<HashMap<PropId, ModelSize>>;

/// A canopy worked out, with where it differs from the one laid before it when that is known.
type CanopyWorked = (Arc<Canopy>, Option<Vec<Rect<Meters>>>);

/// The canopy over the area's ground, as far as it has come: the canopy being worked out for a
/// revision of the prop sources, with where it differs from the one laid before, and the one
/// laid last, for the revision it was worked out for.
#[derive(Default)]
struct CanopyLaying {
    making: Option<(u64, Task<CanopyWorked>)>,
    laid: Option<(u64, Arc<Canopy>)>,
    /// Counts each time the area's prop sources change.
    sources_revision: u64,
}

/// Stands in the arena every lot the plan reaches, as far as the frame's budget goes: how many of
/// them don't stand yet, by the kind of lot.
pub(super) fn stand(
    world: &mut World,
    streaming: &mut Streaming,
    plan: &Arc<Plan>,
    root: Entity,
) -> Shortfalls {
    let ground = streaming.area.size.bounds();
    let extents = sizes(world, streaming);
    let sized = extents.is_some();
    let fresh_plan = streaming
        .instances
        .wanted
        .as_ref()
        .is_none_or(|wanted| !Arc::ptr_eq(&wanted.plan, plan) || wanted.sized != sized);
    if fresh_plan {
        let lots = wanted_lots(streaming, &plan.seen, ground);
        let stood = streaming
            .instances
            .wanted
            .take()
            .is_some_and(|before| before.stood && same_lots(&before.lots, &lots));
        streaming.instances.wanted = Some(Wanted {
            plan: plan.clone(),
            lots,
            sized,
            stood,
            carried: stood,
            cleared: false,
        });
    }
    let Some(wanted) = streaming.instances.wanted.as_mut() else {
        return Shortfalls::default();
    };
    if wanted.stood {
        return Shortfalls::default();
    }
    let wanted = std::mem::take(&mut wanted.lots);
    let shortfalls = stand_lots(world, streaming, plan, root, (&wanted, extents));
    let stood = ![shortfalls.props, shortfalls.copies, shortfalls.far]
        .into_iter()
        .any(Shortfall::any)
        && streaming
            .instances
            .standing
            .values()
            .all(|standing| standing.replacing.is_none());
    if let Some(kept) = streaming.instances.wanted.as_mut() {
        kept.lots = wanted;
        kept.stood = stood;
        kept.carried = false;
    }
    shortfalls
}

/// Whether `a` and `b` hold the same lots, in whatever order.
fn same_lots(a: &[Lot], b: &[Lot]) -> bool {
    a.len() == b.len() && {
        let held: HashSet<&Lot> = a.iter().collect();
        b.iter().all(|lot| held.contains(lot))
    }
}

/// Stands the lots of `wanted`, as much as a frame's budget allows, and how much of each part of
/// them has yet to stand.
fn stand_lots(
    world: &mut World,
    streaming: &mut Streaming,
    plan: &Plan,
    root: Entity,
    (wanted, extents): (&[Lot], Option<Extents>),
) -> Shortfalls {
    let ground = streaming.area.size.bounds();
    let wanted_at: HashMap<[u64; 2], Lot> = wanted.iter().map(|&lot| (lot.keys(), lot)).collect();
    let taken_in = streaming
        .sight
        .map(|sight| Reaches::of(&streaming.instances.copies, sight, sight.reach.0));
    let instances = &mut streaming.instances;
    instances
        .expanding
        .retain(|key, (lot, _)| wanted_at.get(&sibling_keys(*key)) == Some(lot));
    instances
        .expanded
        .retain(|(key, lot, _)| wanted_at.get(&sibling_keys(*key)) == Some(lot));
    let mut finished = Vec::new();
    instances
        .expanding
        .retain(|key, (lot, task)| match check_ready(task) {
            Some(expanded) => {
                finished.push((*key, *lot, expanded));
                false
            }
            None => true,
        });
    instances.expanded.extend(finished);
    send(world, streaming, root);
    dress(world, streaming, root);
    retire(world, streaming, root);
    let expanded_keys: HashSet<u64> = streaming
        .instances
        .expanded
        .iter()
        .map(|(key, ..)| *key)
        .collect();
    let mut shared = None;
    let mut shortfalls = Shortfalls::default();
    for &lot in wanted {
        let keys = lot.keys();
        let instances = &streaming.instances;
        let standing_as = |key: &u64| {
            instances
                .standing
                .get(key)
                .filter(|standing| standing.lot == lot)
        };
        let dressed = |standing: &Standing| {
            standing
                .drawn
                .iter()
                .all(|drawn| instances.dressed.contains(drawn))
        };
        let fresh = keys
            .iter()
            .filter(|key| !instances.stale.contains(*key))
            .find_map(standing_as);
        let shortfall = match lot {
            Lot::Props(_) => &mut shortfalls.props,
            Lot::Copies(..) => &mut shortfalls.copies,
            Lot::Far(..) => &mut shortfalls.far,
        };
        let standing_there = |key: &u64| {
            instances
                .standing
                .get(key)
                .filter(|standing| standing.lot.same_place(lot))
        };
        let short = if !taken_in.is_none_or(|reaches| reaches.take(lot, ground)) {
            &mut shortfall.ahead
        } else if keys.iter().filter_map(standing_as).any(dressed) {
            &mut shortfall.stale
        } else if keys.iter().filter_map(standing_there).any(dressed) {
            &mut shortfall.ahead
        } else {
            &mut shortfall.missing
        };
        if let Some(standing) = fresh {
            if !dressed(standing) {
                *short += 1;
            }
            continue;
        }
        *short += 1;
        let waiting = keys
            .iter()
            .any(|key| instances.expanding.contains_key(key) || expanded_keys.contains(key));
        if waiting || instances.expanding.len() >= EXPANDING_AT_ONCE {
            continue;
        }
        let extents = match lot {
            Lot::Far(..) => match &extents {
                Some(extents) => Some(extents.clone()),
                None => continue,
            },
            _ => {
                if !ground_loaded(streaming, lot.bounds(ground)) {
                    continue;
                }
                None
            }
        };
        let instances = &mut streaming.instances;
        let key = match keys
            .iter()
            .find(|key| !instances.standing.contains_key(*key))
        {
            Some(&free) => free,
            None => {
                let [first, replacing] = keys;
                let still_dressing = |key: &u64| {
                    instances
                        .standing
                        .get(key)
                        .is_some_and(|standing| standing.replacing.is_some())
                };
                let newer = if still_dressing(&first) {
                    first
                } else {
                    replacing
                };
                take_away(world, instances, root, newer);
                newer
            }
        };
        let shared = shared.get_or_insert_with(|| SharedGround {
            heights: Arc::new(streaming.heights.clone()),
            paint: Arc::new(streaming.paint.clone()),
        });
        let task = expansion(streaming, (&plan.seen, &*shared), ground, lot, extents);
        streaming
            .instances
            .expanding
            .insert(key, (lot, AsyncComputeTaskPool::get().spawn(task)));
    }
    shortfalls
}

/// Lets go of every lot standing past what the plan keeps, and of any being worked out there, and
/// of the dress of everything no lot left draws, and the model too unless it is one of the area's
/// own props: those are loaded and their impostors baked as the area is readied, and are kept
/// while it stands, so a walk back to one finds its model and its atlas rather than loading and
/// baking them again.
pub(super) fn clear(world: &mut World, streaming: &mut Streaming, plan: &Plan, root: Entity) {
    let mut carried = false;
    if let Some(wanted) = streaming.instances.wanted.as_mut()
        && wanted.stood
    {
        if wanted.cleared {
            return;
        }
        wanted.cleared = true;
        carried = wanted.carried;
    }
    let ground = streaming.area.size.bounds();
    let keep = plan.seen.reach.0 * KEEP_SHARE;
    let far_wanted: HashSet<FarTile> = streaming
        .instances
        .wanted
        .iter()
        .flat_map(|wanted| &wanted.lots)
        .filter_map(|lot| match lot {
            Lot::Far(tile, _) => Some(*tile),
            _ => None,
        })
        .collect();
    let largest = largest_extent(&streaming.instances);
    let heights = &streaming.heights;
    let kept = |lot: Lot| match lot {
        Lot::Far(tile, _) => far_wanted.contains(&tile),
        _ => {
            let bounds = lot.bounds(ground);
            distance_to(bounds, plan.seen.at()) <= keep
                && shown(largest, heights, &plan.seen, bounds, KEEP_SHARE)
        }
    };
    let instances = &mut streaming.instances;
    instances.expanding.retain(|_, (lot, _)| kept(*lot));
    instances.expanded.retain(|(_, lot, _)| kept(*lot));
    let gone: Vec<u64> = instances
        .standing
        .iter()
        .filter(|(_, standing)| !kept(standing.lot))
        .map(|(key, _)| *key)
        .collect();
    // Lots that stood as they did for the plan before, all of them swept after since, leave
    // nothing to sweep when none goes.
    if carried && gone.is_empty() {
        return;
    }
    for key in gone {
        take_away(world, instances, root, key);
    }
    let drawn: HashSet<Drawn> = instances
        .standing
        .values()
        .map(|standing| &standing.drawn)
        .chain(
            instances
                .expanded
                .iter()
                .map(|(.., expanded)| &expanded.drawn),
        )
        .flatten()
        .copied()
        .collect();
    let props: HashSet<PropId> = drawn
        .iter()
        .map(|drawn| prop_of(&instances.copies, *drawn))
        .collect();
    let Instances {
        models, area_props, ..
    } = &mut *instances;
    models.retain(|prop, _| props.contains(prop) || area_props.binary_search(prop).is_ok());
    let undressed: Vec<Drawn> = instances
        .dressed
        .extract_if(|dressed| !drawn.contains(dressed))
        .collect();
    let changes: Vec<InstanceChange> = undressed
        .into_iter()
        .map(|drawn| InstanceChange::Undressed {
            prop: drawn.id(instances.props),
        })
        .collect();
    changed(world, root, changes);
}

/// Lets the GPU go of everything the scenery under `root` held in its arena.
pub(super) fn drop_arena(world: &mut World, root: Entity) {
    changed(world, root, [InstanceChange::Dropped]);
}

/// The most lots being worked out at once.
const EXPANDING_AT_ONCE: usize = 64;

/// Every lot the sight takes in, nearest first: the props of every chunk within its reach, the
/// copies of every chunk within as far as the view shows any piece's, worked out for the detail
/// the nearest eye shows the chunk at, or the finest that thins nothing nearer than that, and
/// after them the far field: every tile of the ground not wholly within the reach and not wholly
/// past the horizon, worked out for the detail the nearest eye shows it at. With no horizon set,
/// the far field reaches as far as the lens still draws the largest prop the area stands.
fn wanted_lots(streaming: &Streaming, seen: &Seen, ground: Rect<Meters>) -> Vec<Lot> {
    let at = seen.at();
    let reach = seen.reach.0;
    let lens = seen.lens();
    let copies = &streaming.instances.copies;
    let largest = largest_extent(&streaming.instances);
    let horizon = seen
        .horizon
        .or_else(|| largest.map(|extent| lens.shown_within(extent)))
        .unwrap_or(seen.reach);
    let reaches = Reaches::of(
        copies,
        Sight {
            reach: seen.reach,
            horizon: Some(horizon),
            ..seen.sight
        },
        seen.sight.reach.0 - (OFF_MIDDLE + 2.0 * AHEAD),
    );
    let whole = seen.detail(whole_within(copies, lens).0);
    let shows = |bounds: Rect<Meters>| shown(largest, &streaming.heights, seen, bounds, 1.0);
    let around = Rect::new(
        at - Offset::new(reach, reach),
        Size::new(2.0 * reach, 2.0 * reach),
    );
    let mut wanted: Vec<(SceneryChunk, Lot)> = Vec::new();
    for chunk in SceneryChunk::within(ground, around) {
        let bounds = chunk.bounds(ground);
        if !reaches.props_over(bounds) || !shows(bounds) {
            continue;
        }
        wanted.push((chunk, Lot::Props(chunk)));
        if !copies.is_empty() && reaches.copies_over(bounds) {
            let (low, high) = super::held_heights(&streaming.heights, bounds);
            let detail = seen.detail(seen.over(bounds, low, high)).max(whole);
            wanted.push((chunk, Lot::Copies(chunk, detail)));
        }
    }
    wanted.sort_by(|(a, _), (b, _)| {
        let (a, b) = (
            seen.order(a.bounds(ground).center()),
            seen.order(b.bounds(ground).center()),
        );
        a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    let mut far: Vec<(f64, Lot)> = far_tiles(ground, reaches)
        .into_iter()
        .filter(|tile| shows(tile.bounds(ground)))
        .map(|tile| {
            let bounds = tile.bounds(ground);
            let (low, high) = super::held_heights(&streaming.heights, bounds);
            let detail = seen.detail(seen.over(bounds, low, high).max(reach));
            (distance_to(bounds, at), Lot::Far(tile, detail))
        })
        .collect();
    far.sort_by(|a, b| a.0.total_cmp(&b.0));
    wanted
        .into_iter()
        .map(|(_, lot)| lot)
        .chain(far.into_iter().map(|(_, lot)| lot))
        .collect()
}

/// Whether any eye of `seen` stands near enough to `bounds` on `heights` for a prop as large as
/// `largest` to show a pixel there, its reach stretched `share` times: what lies farther stands
/// for nothing. Until the props' sizes are known, everything may show.
fn shown(
    largest: Option<Meters>,
    heights: &Heightfield,
    seen: &Seen,
    bounds: Rect<Meters>,
    share: f64,
) -> bool {
    largest.is_none_or(|extent| {
        let (low, high) = super::held_heights(heights, bounds);
        seen.over(bounds, low, high) <= seen.lens().shown_within(extent).0 * share
    })
}

/// The extent of the largest of the area's props whose size is known.
fn largest_extent(instances: &Instances) -> Option<Meters> {
    instances
        .sizes
        .values()
        .map(|size| size.extent)
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

/// The tiles of the far field over `ground` that `reaches` takes in: from the coarsest level whose
/// tiles span the far field's reach, each split in four while it is wider than
/// [`FAR_TILE_SHARE`] of how far it lies from the eye, so they cover the far field once each.
fn far_tiles(ground: Rect<Meters>, reaches: Reaches) -> Vec<FarTile> {
    if !reaches.far.is_finite() {
        return Vec::new();
    }
    let horizon = Rect::new(reaches.at, Size::zero()).inflate(reaches.far, reaches.far);
    let mut top = 0u8;
    while FarTile::side(top) < 2.0 * reaches.far && top < MAX_FAR_LEVEL {
        top += 1;
    }
    let mut stack: Vec<FarTile> = FarTile::within(ground, top, horizon).collect();
    let mut tiles = Vec::new();
    while let Some(tile) = stack.pop() {
        let bounds = tile.bounds(ground);
        let past = bounds.min_x() >= ground.max_x() || bounds.min_y() >= ground.max_y();
        if past || !reaches.far_over(bounds) {
            continue;
        }
        let wide = FarTile::side(tile.level) > distance_to(bounds, reaches.at) * FAR_TILE_SHARE;
        if tile.level > 0 && wide {
            stack.extend(tile.children());
        } else {
            tiles.push(tile);
        }
    }
    tiles
}

/// The coarsest level of the far field's tiles, which spans a ground of any size in a few.
const MAX_FAR_LEVEL: u8 = 24;

/// How far around an eye at `at` the lots of each kind are taken in: props out to the reach,
/// copies as far as the view shows their blades, and far tiles out to the horizon where they
/// reach past `far_from`: the props' reach for the eye itself, and short of it by what the plan
/// looks ahead for a plan, so a tile's far field stands before its props lots leave the reach.
#[derive(Clone, Copy)]
struct Reaches {
    at: Pos<Meters>,
    props: f64,
    copies: f64,
    far: f64,
    far_from: f64,
}

impl Reaches {
    fn of(copies: &[CopyPiece], sight: Sight, far_from: f64) -> Reaches {
        let reach = sight.reach.0;
        Reaches {
            at: sight.at,
            props: reach,
            copies: copies
                .iter()
                .map(|piece| sight.lens.shown_within(piece.largest()).0)
                .fold(0.0, f64::max)
                .min(reach),
            far: sight.horizon.map_or(f64::INFINITY, |horizon| horizon.0),
            far_from,
        }
    }

    fn take(self, lot: Lot, ground: Rect<Meters>) -> bool {
        let bounds = lot.bounds(ground);
        match lot {
            Lot::Props(_) => self.props_over(bounds),
            Lot::Copies(..) => self.copies_over(bounds),
            Lot::Far(..) => self.far_over(bounds),
        }
    }

    fn props_over(self, bounds: Rect<Meters>) -> bool {
        distance_to(bounds, self.at) < self.props
    }

    fn copies_over(self, bounds: Rect<Meters>) -> bool {
        distance_to(bounds, self.at) < self.copies
    }

    fn far_over(self, bounds: Rect<Meters>) -> bool {
        distance_to(bounds, self.at) <= self.far && farthest_from(bounds, self.at) > self.far_from
    }
}

/// How far the farthest point of `bounds` lies from `at`.
fn farthest_from(bounds: Rect<Meters>, at: Pos<Meters>) -> f64 {
    [
        bounds.min(),
        bounds.max(),
        Pos::new(bounds.min_x(), bounds.max_y()),
        Pos::new(bounds.max_x(), bounds.min_y()),
    ]
    .into_iter()
    .map(|corner| corner.distance_to(at))
    .fold(0.0, f64::max)
}

/// Lays the canopy over the terrain's atlas as the area's props stand now, worked out off the
/// frame once every prop's size and look from above are known: how much of it has yet to be laid.
pub(super) fn lay_canopy(world: &mut World, streaming: &mut Streaming) -> Shortfall {
    if !world.contains_resource::<ImpostorStore>() {
        return Shortfall::default();
    }
    let instances = &mut streaming.instances;
    let wanted = instances.canopy.sources_revision;
    let finished = match &mut instances.canopy.making {
        Some((made_for, _)) if *made_for != wanted => Some(None),
        Some((_, task)) => check_ready(task).map(Some),
        None => None,
    };
    if let Some(made) = finished {
        instances.canopy.making = None;
        if let Some((canopy, changed)) = made {
            if let Some(mut atlas) = world.get_mut::<TerrainAtlas>(streaming.terrain) {
                atlas.cover(canopy.clone(), changed);
            }
            instances.canopy.laid = Some((wanted, canopy));
        }
    }
    let laid_for = instances
        .canopy
        .laid
        .as_ref()
        .map(|(revision, _)| *revision);
    let known = instances.sizes.len() == instances.area_props.len()
        && instances.looks.len() == instances.area_props.len();
    if laid_for != Some(wanted) && instances.canopy.making.is_none() && known {
        let area = streaming.area.clone();
        let sizes = instances.sizes.clone();
        let looks = instances.looks.clone();
        let before = instances.canopy.laid.as_ref().map(|(_, laid)| laid.clone());
        let task = AsyncComputeTaskPool::get().spawn(async move {
            let canopy = Canopy::new(
                canopy_spots(&area, &sizes, &looks),
                stand_looks(&area, &sizes, &looks),
            );
            let changed = before.and_then(|before| canopy.changed_from(&before));
            (Arc::new(canopy), changed)
        });
        instances.canopy.making = Some((wanted, task));
    }
    let (missing, stale) = world
        .get::<TerrainAtlas>(streaming.terrain)
        .map_or((0, 0), TerrainAtlas::uncovered);
    match laid_for {
        None => Shortfall {
            missing: missing.max(1),
            stale,
            ahead: 0,
        },
        Some(laid) => Shortfall {
            missing,
            stale: if laid == wanted { stale } else { stale.max(1) },
            ahead: 0,
        },
    }
}

/// What the props of `area` look like from above: the ground a placed prop hides is its look's
/// cover of the square framing its model's sphere, at its scale, where it stands; a scatter's
/// over its region, as many a square metre as it strews.
fn canopy_spots(
    area: &Area,
    sizes: &HashMap<PropId, ModelSize>,
    looks: &HashMap<PropId, LookFromAbove>,
) -> Vec<CanopySpot> {
    let hides = |prop: PropId| -> Option<Hiding> {
        let (size, look) = (sizes.get(&prop)?, looks.get(&prop)?);
        let framed = 2.0 * size.radius.0 as f32;
        Some(Hiding {
            ground: look.cover * framed * framed,
            color: Vec3::new(look.color.red, look.color.green, look.color.blue),
            extent: size.extent.0 as f32,
        })
    };
    area.prop_sources
        .iter()
        .filter_map(|module| match module {
            AreaModule::Prop(placed) => {
                let (size, look) = (sizes.get(&placed.prop)?, looks.get(&placed.prop)?);
                let scale = f64::from(placed.scale);
                let framed = 2.0 * size.radius.0 * scale;
                Some(CanopySpot {
                    region: Rect::new(
                        Pos::new(placed.at.x - framed / 2.0, placed.at.y - framed / 2.0),
                        Size::new(framed, framed),
                    ),
                    cover: look.cover,
                    color: Vec3::new(look.color.red, look.color.green, look.color.blue),
                    extent: Meters(size.extent.0 * scale),
                })
            }
            AreaModule::Scatter(scatter) => {
                let hiding = scattered_hiding(scatter, &hides)?;
                let (min, max) = (scatter.scale.min, scatter.scale.max);
                let mean_square = (min * min + min * max + max * max) / 3.0;
                Some(CanopySpot {
                    region: scatter.region,
                    cover: scatter.per_square_meter * hiding.ground * mean_square,
                    color: hiding.color,
                    extent: Meters(f64::from(hiding.extent * (min + max) / 2.0)),
                })
            }
            _ => None,
        })
        .collect()
}

/// What the stand of each of `area`'s terrains looks like from above, by the terrain's place: a
/// square metre painted by the terrain hides what its props do, as many a square metre as the
/// stand grows.
fn stand_looks(
    area: &Area,
    sizes: &HashMap<PropId, ModelSize>,
    looks: &HashMap<PropId, LookFromAbove>,
) -> Vec<Option<StandLook>> {
    let hides = |prop: PropId| -> Option<Hiding> {
        let (size, look) = (sizes.get(&prop)?, looks.get(&prop)?);
        let framed = 2.0 * size.radius.0 as f32;
        Some(Hiding {
            ground: look.cover * framed * framed,
            color: Vec3::new(look.color.red, look.color.green, look.color.blue),
            extent: size.extent.0 as f32,
        })
    };
    area.stands
        .slots()
        .iter()
        .map(|stand| {
            let stand = stand.as_ref()?;
            let hiding = props_hiding(&stand.props, &hides)?;
            let (min, max) = (stand.scale.min, stand.scale.max);
            let mean_square = (min * min + min * max + max * max) / 3.0;
            Some(StandLook {
                cover: stand.per_square_meter * hiding.ground * mean_square,
                color: hiding.color,
                extent: Meters(f64::from(hiding.extent * (min + max) / 2.0)),
            })
        })
        .collect()
}

/// The ground a prop hides from above at its model's size, its colour there, and how wide it is.
#[derive(Clone, Copy)]
struct Hiding {
    ground: f32,
    color: Vec3,
    extent: f32,
}

/// What `scatter`'s props hide from above, one of them on average: each weighs by the ground it
/// hides, as the scatter strews them alike.
fn scattered_hiding(
    scatter: &Scatter,
    hides: &impl Fn(PropId) -> Option<Hiding>,
) -> Option<Hiding> {
    props_hiding(&scatter.props, hides)
}

/// What one of `props` hides from above on average, each drawn alike: each weighs by the ground
/// it hides.
fn props_hiding(props: &[PropId], hides: &impl Fn(PropId) -> Option<Hiding>) -> Option<Hiding> {
    let hidings: Vec<Hiding> = props.iter().filter_map(|&prop| hides(prop)).collect();
    if hidings.is_empty() {
        return None;
    }
    let ground: f32 = hidings.iter().map(|hiding| hiding.ground).sum();
    let weight = ground.max(f32::EPSILON);
    Some(Hiding {
        ground: ground / hidings.len() as f32,
        color: hidings
            .iter()
            .map(|hiding| hiding.color * hiding.ground)
            .sum::<Vec3>()
            / weight,
        extent: hidings
            .iter()
            .map(|hiding| hiding.extent * hiding.ground)
            .sum::<f32>()
            / weight,
    })
}

/// How big each model of the area's props is, once every one has been prepared; until then the
/// ones whose size isn't known yet are wanted, and kept, so each is prepared once. Each model is
/// kept as well until its look from above is known, its impostor wanted for it once the model is
/// on the GPU and dressed.
fn sizes(world: &mut World, streaming: &mut Streaming) -> Option<Extents> {
    let looks_wanted = world.contains_resource::<ImpostorStore>();
    let area_props = streaming.instances.area_props.clone();
    for prop in area_props.iter().copied() {
        let instances = &streaming.instances;
        let known = instances.sizes.contains_key(&prop)
            && (!looks_wanted || instances.looks.contains_key(&prop));
        if known {
            continue;
        }
        let model = streaming
            .instances
            .models
            .entry(prop)
            .or_insert_with(|| {
                let path = prop.get(&streaming.content).model.path();
                let model = assets::model(world.resource::<AssetServer>(), path);
                if let Some(mut models) = world.get_resource_mut::<PropModels>() {
                    models.want(&model);
                }
                model
            })
            .clone();
        if let Some(size) = world
            .get_resource::<PropModels>()
            .and_then(|models| models.size(model.id()))
        {
            let def = prop.get(&streaming.content);
            let size = size.grown(props::overhang(&streaming.content, def));
            streaming.instances.sizes.insert(prop, size);
        }
        if !looks_wanted {
            continue;
        }
        let key = match streaming.instances.impostor_keys.get(&prop) {
            Some(key) => Some(*key),
            None => {
                let key = impostor_of(world, &streaming.content, prop, &model);
                if let Some(key) = key {
                    streaming.instances.impostor_keys.insert(prop, key);
                }
                key
            }
        };
        if let Some(key) = key
            && let Some(look) = world.resource::<ImpostorStore>().look_from_above(key)
        {
            streaming.instances.looks.insert(prop, look);
        }
    }
    let instances = &streaming.instances;
    (instances.sizes.len() == instances.area_props.len()).then(|| Arc::new(instances.sizes.clone()))
}

/// How near the eye every piece's copies stand as they are strewn: each told apart from the next,
/// and none so small the GPU thins it.
fn whole_within(copies: &[CopyPiece], lens: Lens) -> Meters {
    let showing = |pixels_per_meter: f32| lens.pixels_per_meter(Meters(1.0)) / pixels_per_meter;
    Meters(f64::from(
        copies
            .iter()
            .map(|piece| {
                let smallest = piece.extent.0 as f32 * piece.spread.size.0;
                let apart = GRAIN_PIXELS * piece.spread.per_square_meter.max(f32::EPSILON).sqrt();
                showing(GRAIN_PIXELS / smallest.max(f32::EPSILON)).min(showing(apart))
            })
            .fold(f32::INFINITY, f32::min),
    ))
}

/// The other key of the pair `key` belongs to, with `key` itself.
fn sibling_keys(key: u64) -> [u64; 2] {
    let first = key & !REPLACING_KEY;
    [first, first | REPLACING_KEY]
}

/// The work of laying out `lot` to stand at `key`, off the frame.
fn expansion(
    streaming: &Streaming,
    (seen, shared): (&Seen, &SharedGround),
    ground: Rect<Meters>,
    lot: Lot,
    extents: Option<Extents>,
) -> impl Future<Output = Expanded> + Send + 'static {
    let anchor = lot.anchor(ground).at;
    let area = streaming.area.clone();
    let filed = streaming.instances.filed.clone();
    let (heights, paint) = (shared.heights.clone(), shared.paint.clone());
    let copies = streaming.instances.copies.clone();
    let props = streaming.instances.props;
    let lens = seen.lens();
    async move {
        match lot {
            Lot::Props(chunk) => props_expanded(&area, &filed, (&heights, &paint), ground, chunk),
            Lot::Far(tile, detail) => far_expanded(
                &area,
                &filed,
                (&heights, &paint),
                ground,
                tile,
                &extents.unwrap_or_default(),
                f64::from(GRAIN_PIXELS / lens.pixels_per_meter(detail.distance())),
            ),
            Lot::Copies(chunk, detail) => {
                let ground = Ground {
                    laid: area.laid_on(&heights, &paint),
                    bounds: ground,
                };
                copies_expanded(&ground, &copies, props, chunk, (lens, detail), anchor)
            }
        }
    }
}

/// The ground as it stands when lots are set expanding, shared by every lot set expanding then:
/// each copy of the ground copies the whole table of its tiles.
struct SharedGround {
    heights: Arc<Heightfield>,
    paint: Arc<PaintMap>,
}

/// The props standing in `chunk` of `area`'s `ground` as the arena holds them, placed, scattered
/// and grown by its terrains' stands, each on the ground of `heights` under it.
fn props_expanded(
    area: &Area,
    filed: &SourcesByChunk,
    (heights, paint): (&Heightfield, &PaintMap),
    ground: Rect<Meters>,
    chunk: SceneryChunk,
) -> Expanded {
    let anchor = Lot::Props(chunk).anchor(ground).at;
    let placed: Vec<(Option<u32>, PropPlacement)> = filed
        .sourced_props_in(chunk)
        .into_iter()
        .map(|(source, placed)| (Some(source), placed))
        .chain(
            area.stands
                .props_in(
                    area.laid_on(heights, paint),
                    &area.scatter_clearing,
                    ground,
                    chunk,
                )
                .into_iter()
                .map(|placed| (None, placed)),
        )
        .collect();
    Expanded {
        drawn: placed
            .iter()
            .map(|(_, placed)| Drawn::Prop(placed.prop))
            .collect(),
        records: placed
            .iter()
            .map(|(_, placed)| prop_record(heights, &area.snap_surfaces, placed, anchor))
            .collect(),
        sources: placed.iter().map(|(source, _)| *source).collect(),
    }
}

/// The props of the far field standing in `tile` of `area`'s `ground` as the arena holds them:
/// those whose model, at the scale placed, spans at least `least` metres, each on the ground of
/// `heights` under it and carrying the index of the chunk it lies in. The terrains' stands grow
/// theirs only over the finest tiles, and only those growing at least `least` apart, as a crowd
/// shows apart in the picture: farther, and denser, the canopy over the ground shows them.
fn far_expanded(
    area: &Area,
    filed: &SourcesByChunk,
    (heights, paint): (&Heightfield, &PaintMap),
    ground: Rect<Meters>,
    tile: FarTile,
    extents: &HashMap<PropId, ModelSize>,
    least: f64,
) -> Expanded {
    let mut expanded = Expanded {
        records: Vec::new(),
        drawn: HashSet::default(),
        sources: Vec::new(),
    };
    let span = tile.chunks(ground);
    let anchor = tile.bounds(ground).origin;
    let sourced = filed
        .sourced_props_within(&span)
        .into_iter()
        .map(|(source, _, placed)| (Some(source), placed));
    let grown = (tile.level == 0 && !area.stands.is_empty())
        .then(|| {
            span.iter().flat_map(|chunk| {
                area.stands
                    .props_apart_in(
                        area.laid_on(heights, paint),
                        &area.scatter_clearing,
                        ground,
                        chunk,
                        least,
                    )
                    .into_iter()
                    .map(|placed| (None, placed))
            })
        })
        .into_iter()
        .flatten();
    for (source, placed) in sourced.chain(grown) {
        let Some(extent) = extents.get(&placed.prop).map(|size| size.extent.0) else {
            continue;
        };
        let record = prop_record(heights, &area.snap_surfaces, &placed, anchor);
        if !shown_from_afar(&record, extent, least) {
            continue;
        }
        expanded.drawn.insert(Drawn::Prop(placed.prop));
        expanded.records.push(record);
        expanded.sources.push(source);
    }
    expanded
}

/// Whether the GPU may draw `record`, `extent` across at its scale, anywhere at least as far off
/// the eye as the grain spans `least` metres: one smaller than the grain is drawn by its seed, as
/// one in as many as it would be grown to stand in for, so props thin out with distance rather
/// than end at the edge of a lot.
fn shown_from_afar(record: &InstanceRecord, extent: f64, least: f64) -> bool {
    let across = extent * f64::from(record.scale);
    if across >= least {
        return true;
    }
    let grown = least / across.max(f64::EPSILON);
    f64::from(record.seed >> 8) / f64::from(SEED_STEPS) < 1.0 / (grown * grown)
}

/// The ground copies are strewn over, and the bounds of all of it.
struct Ground<'a> {
    laid: LaidGround<'a>,
    bounds: Rect<Meters>,
}

/// The copies the pieces of `copies` strew in `chunk` of `ground` as a view through `lens` shows
/// them at `detail`, as the arena holds them after the content's `props`: of a piece the view
/// tells apart, every copy it strews short of those the GPU thins away there; of one it doesn't,
/// as few as the grain leaves, each grown to cover as much; and nothing of a piece too small to
/// show.
fn copies_expanded(
    ground: &Ground,
    copies: &[CopyPiece],
    props: u32,
    chunk: SceneryChunk,
    (lens, detail): (Lens, Detail),
    anchor: Pos<Meters>,
) -> Expanded {
    let bounds = chunk.bounds(ground.bounds);
    let pixels_per_meter = lens.pixels_per_meter(detail.distance());
    let mut records = Vec::new();
    let mut drawn = HashSet::default();
    for (index, piece) in copies.iter().enumerate() {
        let extent = piece.extent.0 as f32;
        if detail.distance().0 > lens.shown_within(piece.largest()).0 {
            continue;
        }
        let told_apart = piece.spread.told_apart(extent, pixels_per_meter);
        let spread = if told_apart {
            piece.spread
        } else {
            piece.spread.grained(extent, pixels_per_meter)
        };
        let before = records.len();
        for paint in paint_chunks(bounds) {
            let places = expand::strewn_in(ground.laid, piece.cover, &spread, paint);
            records.extend(
                places
                    .iter()
                    .filter(|place| !told_apart || kept(place, extent, pixels_per_meter))
                    .map(|place| copy_record(place, Drawn::Copy(index).id(props), anchor)),
            );
        }
        if records.len() > before {
            drawn.insert(Drawn::Copy(index));
        }
    }
    Expanded {
        records,
        drawn,
        sources: Vec::new(),
    }
}

/// Whether the GPU draws the copy at `place`, `extent` across at its size, anywhere as far off the
/// eye as a view at `pixels_per_meter` shows it or farther: one too small for the grain is kept by
/// its seed, as one in as many as it would be grown to stand in for.
fn kept(place: &Place, extent: f32, pixels_per_meter: f32) -> bool {
    let across = extent * place.scale * pixels_per_meter;
    if across >= GRAIN_PIXELS {
        return true;
    }
    let grown = GRAIN_PIXELS / across.max(f32::EPSILON);
    place.seed < 1.0 / (grown * grown)
}

/// The chunks of paint whose first cell lies in `bounds`, so every chunk of paint is strewn by
/// one chunk of the scenery alone.
fn paint_chunks(bounds: Rect<Meters>) -> impl Iterator<Item = PaintChunk> {
    let side = PaintChunk::SIDE.0;
    let first = |at: f64, origin: f64| ((at - origin) / side).ceil().max(0.0) as u32;
    let origin = GROUND_ORIGIN;
    let columns = first(bounds.min_x(), origin.x)..first(bounds.max_x(), origin.x);
    let rows = first(bounds.min_y(), origin.y)..first(bounds.max_y(), origin.y);
    rows.flat_map(move |row| {
        columns
            .clone()
            .map(move |column| PaintChunk { column, row })
    })
}

/// Sends the lots worked out to the arena, nearest first as they were asked for, as many as the
/// frame's budget holds, wanting the models of what they draw, each to take the place of what
/// stands at its pair's other key once it is dressed.
fn send(world: &mut World, streaming: &mut Streaming, root: Entity) {
    while let Some((_, _, expanded)) = streaming.instances.expanded.front() {
        let bytes = expanded.records.len() * InstanceRecord::BYTES as usize;
        if !upload::spend(world, bytes) {
            return;
        }
        let Some((key, lot, expanded)) = streaming.instances.expanded.pop_front() else {
            return;
        };
        let mut models_of = HashMap::new();
        for &drawn in &expanded.drawn {
            let prop = prop_of(&streaming.instances.copies, drawn);
            let model = streaming
                .instances
                .models
                .entry(prop)
                .or_insert_with(|| {
                    let path = prop.get(&streaming.content).model.path();
                    let model = assets::model(world.resource::<AssetServer>(), path);
                    if let Some(mut models) = world.get_resource_mut::<PropModels>() {
                        models.want(&model);
                    }
                    model
                })
                .id();
            models_of.insert(drawn.id(streaming.instances.props), model);
        }
        let instances = &mut streaming.instances;
        let anchor = lot.anchor(streaming.area.size.bounds());
        let placed = instances.arena.insert(
            key,
            &expanded.records,
            |prop| models_of[&prop],
            (lot.place(), anchor),
        );
        instances.stale.remove(&key);
        if matches!(lot, Lot::Props(_) | Lot::Far(..)) {
            instances.props_revision += 1;
        }
        let [first, replacing] = sibling_keys(key);
        let replaced = if key == first { replacing } else { first };
        instances.standing.insert(
            key,
            Standing {
                lot,
                drawn: expanded.drawn,
                instances: expanded.records.len() as u32,
                sources: expanded.sources,
                replacing: instances
                    .standing
                    .contains_key(&replaced)
                    .then_some(replaced),
            },
        );
        changed(world, root, placed);
    }
}

/// Lets go of what stood at a place once what replaces it there stands dressed.
fn retire(world: &mut World, streaming: &mut Streaming, root: Entity) {
    let instances = &streaming.instances;
    let retired: Vec<(u64, u64)> = instances
        .standing
        .iter()
        .filter(|(_, standing)| {
            standing
                .drawn
                .iter()
                .all(|drawn| instances.dressed.contains(drawn))
        })
        .filter_map(|(key, standing)| standing.replacing.map(|replaced| (*key, replaced)))
        .collect();
    let instances = &mut streaming.instances;
    for (key, replaced) in retired {
        take_away(world, instances, root, replaced);
        if let Some(standing) = instances.standing.get_mut(&key) {
            standing.replacing = None;
        }
    }
}

/// Lets go of what stands at `key` in the arena.
fn take_away(world: &mut World, instances: &mut Instances, root: Entity, key: u64) {
    instances.stale.remove(&key);
    if let Some(standing) = instances.standing.remove(&key) {
        if matches!(standing.lot, Lot::Props(_) | Lot::Far(..)) {
            instances.props_revision += 1;
        }
        changed(world, root, instances.arena.remove(key));
    }
}

/// Dresses everything the arena draws whose model is on the GPU, once every material it is drawn
/// in is ready: a prop each part of its model in the world material its glTF material and the
/// prop's looks give it, once every look's shader is compiled; a cover's copies each part in the
/// piece's material in the part's texture, once the texture has loaded.
fn dress(world: &mut World, streaming: &mut Streaming, root: Entity) {
    let instances = &streaming.instances;
    let undressed: Vec<Drawn> = instances
        .standing
        .values()
        .flat_map(|standing| &standing.drawn)
        .filter(|drawn| !instances.dressed.contains(*drawn))
        .copied()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    for drawn in undressed {
        let instances = &streaming.instances;
        let prop = prop_of(&instances.copies, drawn);
        let Some(model) = instances.models.get(&prop).cloned() else {
            continue;
        };
        let Some(parts) = world
            .get_resource::<PropModels>()
            .and_then(|models| models.parts(model.id()))
            .map(<[_]>::to_vec)
        else {
            continue;
        };
        let dressed = match drawn {
            Drawn::Prop(prop) => prop_dress(world, &streaming.content, prop, &model, &parts),
            Drawn::Copy(piece) => copy_dress(world, &instances.copies[piece], &parts),
        };
        let Some(dressed) = dressed else {
            continue;
        };
        streaming.instances.dressed.insert(drawn);
        let prop = drawn.id(streaming.instances.props);
        changed(
            world,
            root,
            [InstanceChange::Dressed {
                prop,
                dressed: Arc::new(dressed),
            }],
        );
    }
}

/// The atlas `prop` of `content` is drawn from far off, its impostor wanted, once its `model`
/// is on the GPU and can be dressed.
pub fn impostor_of(
    world: &mut World,
    content: &Content,
    prop: PropId,
    model: &Handle<Gltf>,
) -> Option<AtlasKey> {
    let parts = world
        .get_resource::<PropModels>()?
        .parts(model.id())?
        .to_vec();
    prop_dress(world, content, prop, model, &parts)?.impostor
}

/// How the arena draws `prop` of `content`, its `model` drawn in `parts`.
fn prop_dress(
    world: &mut World,
    content: &Content,
    prop: PropId,
    model: &Handle<Gltf>,
    parts: &[Option<Handle<GltfMaterial>>],
) -> Option<DressedProp> {
    let def = prop.get(content);
    let looks = props::compiled_looks(world, content, def)?;
    let names: HashMap<AssetId<GltfMaterial>, String> = world
        .resource::<Assets<Gltf>>()
        .get(model.id())
        .map(|loaded| {
            loaded
                .named_materials
                .iter()
                .map(|(name, material)| (material.id(), name.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let looks: Vec<Option<&MaterialLook>> = parts
        .iter()
        .map(|material| {
            material
                .as_ref()
                .and_then(|material| names.get(&material.id()))
                .and_then(|name| looks.iter().find(|look| look.material == *name))
        })
        .collect();
    let materials: Option<Vec<Handle<WorldMaterial>>> = parts
        .iter()
        .zip(&looks)
        .map(|(material, look)| material::part_material(world, model, material.as_ref(), *look))
        .collect();
    let materials = materials?;
    let overhang = props::overhang(content, def);
    let impostor = want_impostor(
        world, content, def, model, parts, &looks, &materials, overhang,
    );
    let translucency = looks
        .iter()
        .flatten()
        .map(|look| look.translucency)
        .fold(0.0, f32::max);
    let shadows = looks
        .iter()
        .map(|look| def.shadow && material::casts_shadow(*look, false))
        .collect();
    Some(DressedProp {
        materials: materials.into_iter().map(Handle::untyped).collect(),
        shadows,
        fades: def.fade,
        overhang,
        translucency,
        impostor,
    })
}

/// Wants the atlas of `model` dressed by `materials`, the world materials its parts are drawn in
/// under `looks`, framed `overhang` past the model: read from the file kept for a model made of
/// the same and dressed alike, else baked. The atlas's key.
#[allow(clippy::too_many_arguments)]
fn want_impostor(
    world: &mut World,
    content: &Content,
    def: &PropDef,
    model: &Handle<Gltf>,
    parts: &[Option<Handle<GltfMaterial>>],
    looks: &[Option<&MaterialLook>],
    materials: &[Handle<WorldMaterial>],
    overhang: Meters,
) -> Option<AtlasKey> {
    let path = model.path().cloned()?;
    let keys: Vec<BakeMaterialKey> = parts
        .iter()
        .zip(looks)
        .map(|(material, look)| {
            let label = match material {
                Some(material) => material
                    .path()
                    .and_then(|path| path.label())
                    .map(|label| format!("{label}/std")),
                None => Some(format!("{}/std", GltfAssetLabel::DefaultMaterial)),
            };
            let standard = label
                .and_then(|label| {
                    world
                        .resource::<AssetServer>()
                        .get_handle::<StandardMaterial>(path.clone().with_label(label))
                })
                .and_then(|handle| world.resource::<Assets<StandardMaterial>>().get(&handle));
            let look = look.and_then(|look| {
                let material = def.materials.get(&look.material)?.get(content);
                let hashes = content.built::<FileHashes>();
                let held = |picture: &Option<ImageRef>| {
                    let hash = hashes.0.get(picture.as_ref()?.as_str())?;
                    Some(hash.hash.clone())
                };
                let shader = match material.shader {
                    Some(shader) => {
                        let source = content.built::<CompiledVfxShaders>().0.get(&shader)?;
                        Some(blake3::hash(source.as_bytes()).to_hex().to_string())
                    }
                    None => None,
                };
                Some(LookBakeKey {
                    color: held(&material.color),
                    normal: held(&material.normal),
                    shader,
                    params: look.params.bits(),
                    translucency: look.translucency,
                    wear: material.wear.as_ref().map(|wear| WearBakeKey {
                        mask: held(&Some(wear.mask.clone())),
                        mottle: held(&Some(wear.mottle.clone())),
                        from: wear.colors.from.0,
                        to: wear.colors.to.0,
                    }),
                })
            });
            match standard {
                Some(standard) => BakeMaterialKey {
                    color: standard.base_color.to_linear().to_f32_array(),
                    texture: standard
                        .base_color_texture
                        .as_ref()
                        .and_then(|texture| texture.path())
                        .map(ToString::to_string),
                    cutoff: match standard.alpha_mode {
                        AlphaMode::Opaque => 0.0,
                        AlphaMode::Mask(cutoff) => cutoff,
                        _ => 0.5,
                    },
                    look,
                },
                None => BakeMaterialKey {
                    color: [1.0; 4],
                    texture: None,
                    cutoff: 0.0,
                    look,
                },
            }
        })
        .collect();
    let model_hash = content
        .built::<FileHashes>()
        .0
        .get(def.model.as_str())
        .map(|hash| hash.hash.as_str())
        .unwrap_or_default();
    let key = impostor::atlas_key(model_hash, overhang, &keys);
    let bounds = world
        .get_resource::<PropModels>()
        .and_then(|models| models.bounds(model.id()));
    if let Some(bounds) = bounds
        && world.contains_resource::<ImpostorStore>()
    {
        let materials: Arc<[UntypedHandle]> =
            materials.iter().cloned().map(Handle::untyped).collect();
        let frame = ImpostorFrame { bounds, overhang };
        world
            .resource_mut::<ImpostorStore>()
            .want(model.id(), key, materials, frame);
    }
    Some(key)
}

/// How the arena draws the copies `piece` strews, its prop's model drawn in `parts`: casting no
/// shadow, and never clearing.
fn copy_dress(
    world: &mut World,
    piece: &CopyPiece,
    parts: &[Option<Handle<GltfMaterial>>],
) -> Option<DressedProp> {
    let loaded = parts.iter().flatten().all(|material| {
        let texture = world
            .resource::<Assets<GltfMaterial>>()
            .get(material)
            .and_then(|material| material.base_color_texture.clone());
        texture.is_none_or(|texture| {
            world
                .resource::<AssetServer>()
                .is_loaded_with_dependencies(&texture)
        })
    });
    if !loaded {
        return None;
    }
    let materials: Option<Vec<UntypedHandle>> = parts
        .iter()
        .map(|material| {
            cover::copy_material(world, &piece.material, material.as_ref()).map(Handle::untyped)
        })
        .collect();
    let materials = materials?;
    Some(DressedProp {
        shadows: vec![false; materials.len()],
        materials,
        fades: false,
        overhang: Meters(0.0),
        translucency: 0.0,
        impostor: None,
    })
}

/// The prop `drawn` is a model of.
fn prop_of(copies: &[CopyPiece], drawn: Drawn) -> PropId {
    match drawn {
        Drawn::Prop(prop) => prop,
        Drawn::Copy(piece) => copies[piece].prop,
    }
}

/// Hands the render world `changes` to the arena of the scenery under `root`.
fn changed(world: &mut World, root: Entity, changes: impl IntoIterator<Item = InstanceChange>) {
    if let Some(mut held) = world.get_resource_mut::<InstanceChanges>() {
        held.0
            .extend(changes.into_iter().map(|change| (root, change)));
    }
}

/// The instance of `placed`, told from `anchor`, standing as [`SnapSurfaces::stand`] stands its
/// scene on the ground of `heights` and the `surfaces` snapping props rest on, with a seed drawn
/// from where it stands.
fn prop_record(
    heights: &Heightfield,
    surfaces: &SnapSurfaces,
    placed: &PropPlacement,
    anchor: Pos<Meters>,
) -> InstanceRecord {
    let stands = surfaces.stand(heights, placed);
    InstanceRecord {
        position: [
            (placed.at.x - anchor.x) as f32,
            stands.foot.0 as f32,
            (placed.at.y - anchor.y) as f32,
        ],
        yaw: -placed.yaw.radians().0,
        scale: placed.scale,
        prop: placed.prop.index() as u32,
        seed: folded(placed.at.x.to_bits()).rotate_left(16) ^ folded(placed.at.y.to_bits()),
        lean: (stands.rotation * Vec3::Y).xz().to_array(),
    }
}

/// The instance of the copy at `place`, told from `anchor`, drawn as the arena's prop `prop`: its
/// seed in the upper bits of the instance's, as the GPU thins it by, and its tint in the lowest
/// byte.
fn copy_record(place: &Place, prop: u32, anchor: Pos<Meters>) -> InstanceRecord {
    let seed = ((place.seed * SEED_STEPS) as u32).min(SEED_STEPS as u32 - 1);
    let tint = (place.tint.clamp(0.0, 1.0) * 255.0).round() as u32;
    InstanceRecord {
        position: [
            (place.at.x - anchor.x) as f32,
            place.height.0 as f32,
            (place.at.y - anchor.y) as f32,
        ],
        yaw: place.yaw.0,
        scale: place.scale,
        prop,
        seed: seed << 8 | tint,
        lean: [0.0, 0.0],
    }
}

/// The steps a copy's seed takes in the upper bits of its instance's.
const SEED_STEPS: f32 = 16_777_216.0;

fn across(ground: Rect<Meters>) -> u32 {
    (ground.size.width / SceneryChunk::SIDE.0).ceil().max(1.0) as u32
}

/// The bits of `bits` folded into half as many, each of the halves mixed into all of them.
fn folded(bits: u64) -> u32 {
    (bits ^ (bits >> 32)) as u32
}
