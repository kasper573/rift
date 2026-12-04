//! The ground as the GPU holds it to draw. Each tile the views want, of whichever level of the
//! ground their patches draw from, holds a slot of a texture array: its heights, paint and water,
//! and how far its water lies from the shore, with one value of its neighbours' all round, so what
//! reads a tile reads across its seams from its slot alone. A patch is told the slot of its own
//! tile, or of the finest tile above it that holds one while its own is on its way. A tile keeps
//! its slot while it is wanted and is filled again as its values change; a tile wanted anew takes
//! a free slot or the one wanted longest ago. However large the ground, the GPU holds only the
//! slots. Each slot holds the canopy over its tile too, worked out again for the tiles a change to
//! the canopy reaches.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::diagnostic::FrameCount;
use bevy::prelude::*;
use bevy::render::render_resource::{
    CommandEncoderDescriptor, Extent3d, Origin3d, TexelCopyBufferLayout, TexelCopyTextureInfo,
    Texture, TextureAspect, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    TextureView, TextureViewDescriptor, TextureViewDimension,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::sync_world::{RenderEntity, SyncToRenderWorld};
use bevy::render::{ExtractSchedule, MainWorld, Render, RenderApp, RenderSystems};
use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool, Task};

use super::canopy::{CANOPY_BYTES, CANOPY_TEXELS, Canopy, CanopyBytes};
use super::residency::Residency;
use super::upload::UploadBudget;
use crate::core::budget::{Held, Pool, Taken};
use crate::core::ground::{
    GroundHeight, GroundSize, Heightfield, LaidGround, Level, MadeTerrains, PaintMap, TILE_PIXELS,
    TileKey, TileVersion, WarmthMap, WaterFalls, WaterLevel, WaterMap, WaterSurface, fall_margin,
    shore_distances,
};
use crate::core::jobs::Handoff;
use crate::core::math::Rect;
use crate::core::render::sample::UploadedBytes;
use crate::core::render::world::water::{SHORE_BACK, SHORE_REACH};
use crate::core::units::Meters;

/// The values along a slot's side: a tile's samples, and one more all round.
pub const SLOT_SIDE: u32 = TILE_PIXELS + 3;

pub struct TerrainAtlasPlugin;

impl Plugin for TerrainAtlasPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PostUpdate, keep_atlases);
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .add_systems(ExtractSchedule, extract_writes)
            .add_systems(Render, write_atlas.in_set(RenderSystems::PrepareResources));
    }
}

/// The ground a terrain draws, as the main world keeps the GPU's in step with it.
#[derive(Component, Default)]
#[require(SyncToRenderWorld)]
pub struct TerrainAtlas {
    laid: Option<Laid>,
    wanted: Vec<TileKey>,
    writes: Vec<AtlasWrite>,
    /// Which slots hold which tiles, counted up whenever a tile takes or gives up a slot.
    revision: u64,
    /// The canopy over the ground, once known, and how many times it has changed.
    canopy: Option<Arc<Canopy>>,
    canopy_revision: u64,
}

/// How the atlas's textures lie over an area's ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtlasLayout {
    pub size: GroundSize,
    /// How many tiles the GPU holds at once: as many as the views have wanted at once so far,
    /// rounded up to [`SLOTS_STEP`].
    pub slots: u32,
}

/// The slots the atlas grows by at a time, so a view wanting a tile or two more than before
/// doesn't copy the whole atlas over each time.
const SLOTS_STEP: u32 = 16;

/// The textures of the atlas, as they are bound to draw: arrays a layer a slot. A slot keeps its
/// heights in steps of its own over a level of its own, both told with it, so the steps are as
/// fine as the heights of the tile allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtlasTexture {
    /// The ground's height at each sample, as steps over the slot's level.
    Heights,
    /// What lies at each pixel: the terrain painting it, then the water of the area's that lies
    /// there wherever any does.
    Paint,
    /// The surface a sheet on water lies on at each sample: how it falls toward east and south,
    /// kept as [`SURFACE_FALL_MOST`] tells, how far it lies out from the waterline, from
    /// [`SHORE_BACK`] behind it to [`SHORE_REACH`], and its height as the heights are kept: the
    /// water's where it stands, under the ground away from any.
    Surface,
    /// The canopy over the tile: its bands' colours with how much of the ground they cover.
    Canopy,
    /// How wide the props of the canopy's bands are.
    CanopyExtent,
}

/// The slot a patch of the ground reads its tile from: the slot, the tile it holds, which may
/// lie at a level above the patch's own while the patch's tile is on its way, and the height in
/// metres its heights are kept over and the metres of a step of them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlotRead {
    pub slot: u32,
    pub tile: TileKey,
    pub base: f32,
    pub step: f32,
}

impl TerrainAtlas {
    /// Holds the ground `laid`, with `water` and `waters`, with at most `most` tiles at once: laid
    /// anew for a ground of another size or laid by other made terrains, else each tile filled
    /// again as its values change. The GPU holds as many slots as the views want at once, up to
    /// `most`.
    pub fn lay(&mut self, laid: LaidGround, water: &WaterSurface, waters: &WaterMap, most: u32) {
        let ground = AtlasGround {
            heights: laid.heights.clone(),
            paint: laid.paint.clone(),
            warmth: laid.warmth.clone(),
            made: laid.made.clone(),
            water: water.clone(),
            waters: waters.clone(),
        };
        let size = laid.heights.size();
        match &mut self.laid {
            Some(laid)
                if laid.layout.size == size
                    && laid.most == most
                    && laid.ground.made == ground.made =>
            {
                laid.ground = ground
            }
            _ => {
                let layout = AtlasLayout {
                    size,
                    slots: most.min(SLOTS_STEP),
                };
                self.writes.push(AtlasWrite::Lay(layout));
                self.laid = Some(Laid::new(ground, layout, most));
                self.revision += 1;
                self.grow_to_wanted();
            }
        }
    }

    /// Lays `canopy` over the ground from now on: each slot's is worked out again where the
    /// canopy has `changed` since the one laid before, every slot's when it doesn't say.
    pub fn cover(&mut self, canopy: Arc<Canopy>, changed: Option<Vec<Rect<Meters>>>) {
        let touched = changed.filter(|_| self.canopy.is_some());
        self.canopy = Some(canopy);
        self.canopy_revision += 1;
        let Some(laid) = &mut self.laid else {
            return;
        };
        let revision = self.canopy_revision;
        for (tile, laid_at) in &mut laid.canopies {
            let untouched = touched.as_ref().is_some_and(|touched| {
                let bounds = tile.whole_rect();
                !touched.iter().any(|region| region.intersects(&bounds))
            });
            if untouched {
                *laid_at = revision;
            }
        }
    }

    /// How many tiles wanted that hold a slot have no canopy laid over them yet, and how many
    /// lie under the canopy as it was before a change.
    pub fn uncovered(&self) -> (u32, u32) {
        let Some(laid) = &self.laid else {
            return (0, 0);
        };
        let held = self
            .wanted
            .iter()
            .take(laid.layout.slots as usize)
            .filter(|&&tile| laid.residency.slot(tile).is_some());
        held.fold((0, 0), |(missing, stale), tile| {
            match laid.canopies.get(tile) {
                None => (missing + 1, stale),
                Some(&at) if at != self.canopy_revision => (missing, stale + 1),
                Some(_) => (missing, stale),
            }
        })
    }

    /// Lets go of the ground: nothing is drawn from the atlas until one is laid again.
    pub fn clear(&mut self) {
        self.laid = None;
        self.wanted.clear();
        self.revision += 1;
    }

    /// Asks for `tiles` from now on, the most wanted first, until other tiles are asked for: as
    /// many as there are slots keep or take one.
    pub fn want(&mut self, tiles: impl IntoIterator<Item = TileKey>) {
        self.wanted.clear();
        self.wanted.extend(tiles);
        self.grow_to_wanted();
    }

    /// Grows the GPU's slots to hold every tile wanted, as far as the most it may hold: what
    /// holds a slot keeps it.
    fn grow_to_wanted(&mut self) {
        let Some(laid) = &mut self.laid else {
            return;
        };
        let wanted = (self.wanted.len() as u32).min(laid.most);
        if wanted <= laid.layout.slots {
            return;
        }
        laid.layout.slots = wanted.next_multiple_of(SLOTS_STEP).min(laid.most);
        laid.residency.grow(laid.layout.slots);
        self.writes.push(AtlasWrite::Grow(laid.layout));
    }

    /// How many tiles wanted there is a slot for hold no slot yet.
    pub fn missing(&self) -> u32 {
        self.missing_tiles().count() as u32
    }

    /// The tiles wanted there is a slot for that hold no slot yet.
    pub fn missing_tiles(&self) -> impl Iterator<Item = TileKey> + '_ {
        let laid = self.laid.as_ref();
        self.wanted
            .iter()
            .take(laid.map_or(0, |laid| laid.layout.slots as usize))
            .copied()
            .filter(move |&tile| laid.is_some_and(|laid| laid.residency.slot(tile).is_none()))
    }

    /// How many tiles wanted draw as they stood before a change: each whose slot holds earlier
    /// values than its own.
    pub fn stale(&self) -> u32 {
        let Some(laid) = &self.laid else {
            return 0;
        };
        self.wanted
            .iter()
            .take(laid.layout.slots as usize)
            .filter(|&&tile| {
                laid.residency.slot(tile).is_some()
                    && !laid
                        .residency
                        .is_current(tile, &laid.ground.stamp(tile, laid.layout.size))
            })
            .count() as u32
    }

    pub fn layout(&self) -> Option<AtlasLayout> {
        self.laid.as_ref().map(|laid| laid.layout)
    }

    /// Which slots hold which tiles: a new revision whenever a tile takes or gives up a slot.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The slot holding `tile`, or the finest tile above it that holds one: a slot holds a tile
    /// once its heights are filled in, not while it is only set aside for it.
    pub fn read_for(&self, tile: TileKey) -> Option<SlotRead> {
        let laid = self.laid.as_ref()?;
        let top = laid.layout.size.top();
        let mut at = tile;
        loop {
            if let Some(slot) = laid.residency.slot(at)
                && let Some(&(base, step)) = laid.scales.get(&at)
            {
                return Some(SlotRead {
                    slot,
                    tile: at,
                    base,
                    step,
                });
            }
            if at.level >= top {
                return None;
            }
            at = at.parent();
        }
    }

    /// The paint of the ground laid, as it lies on its heights under its air.
    pub fn laid(&self) -> Option<LaidGround<'_>> {
        self.laid.as_ref().map(|laid| laid.ground.laid())
    }

    /// The water of the ground laid: its surface, and which water lies where.
    pub fn water(&self) -> Option<(&WaterSurface, &WaterMap)> {
        self.laid
            .as_ref()
            .map(|laid| (&laid.ground.water, &laid.ground.waters))
    }
}

/// The GPU's textures of a terrain's atlas, laid out for the ground last laid.
#[derive(Component)]
pub struct GpuTerrainAtlas {
    pub layout: AtlasLayout,
    textures: Vec<(AtlasTexture, Texture, TextureView)>,
    _held: Taken,
}

impl GpuTerrainAtlas {
    pub fn view(&self, texture: AtlasTexture) -> &TextureView {
        self.textures
            .iter()
            .find(|(which, ..)| *which == texture)
            .map(|(_, _, view)| view)
            .expect("a view of every texture of the atlas")
    }

    fn texture(&self, texture: AtlasTexture) -> &Texture {
        self.textures
            .iter()
            .find(|(which, ..)| *which == texture)
            .map(|(_, texture, _)| texture)
            .expect("every texture of the atlas")
    }
}

/// How many slots are read at once: one for each thread working behind the frame, so what waits
/// to be written stays a few frames' worth.
fn fills_at_once() -> usize {
    AsyncComputeTaskPool::get().thread_num().max(1)
}

/// How many tiles have the tiles round them read in at once, the most wanted first: those being
/// filled and as many again, so a fill finds its tiles in memory as the one before it ends, and
/// what is read in for the tiles waiting stays within the ground's budget.
fn readied_at_once() -> usize {
    fills_at_once() * 2
}

/// The bytes a slot's heights, paint and surface take.
const SLOT_BYTES: usize = (SLOT_SIDE * SLOT_SIDE) as usize * 12;

/// How far under the ground the surface lies away from any water.
const DRY_SINK: Meters = Meters(1.0);

/// How many points out from the water its level runs on over dry ground before the surface
/// sinks under it.
const LEVEL_RUNS_ON: usize = 4;

/// The steepest fall a surface texel tells, in metres a metre: its levels each way from the
/// midpoint hold the fall's share of this by its square root, so the gentlest river, falling
/// less than a millimetre a metre, still tells which way it runs.
pub const SURFACE_FALL_MOST: f32 = 2.0;

/// How many levels of a surface texel's fall lie to each side of the level that doesn't fall,
/// the middle of what the texel holds.
const FALL_LEVELS: f32 = (u16::MAX / 2) as f32;
const FALL_MIDDLE: f32 = FALL_LEVELS + 1.0;

/// The grids of the ground the atlas holds, shared with the area's.
#[derive(Clone)]
struct AtlasGround {
    heights: Heightfield,
    paint: PaintMap,
    warmth: WarmthMap,
    made: MadeTerrains,
    water: WaterSurface,
    waters: WaterMap,
}

/// A ground laid in the atlas, and what is under way to keep the GPU's in step with it.
struct Laid {
    ground: AtlasGround,
    layout: AtlasLayout,
    /// The most slots the GPU may hold for this ground.
    most: u32,
    residency: Residency<TileKey, TileStamp>,
    /// The level and the step each tile holding a slot keeps its heights at.
    scales: HashMap<TileKey, (f32, f32)>,
    /// The revision of the canopy laid over each tile holding a slot, and the canopies being
    /// worked out, each for the revision it is worked out for.
    canopies: HashMap<TileKey, u64>,
    covering: HashMap<TileKey, (u64, Job<CanopyBytes>)>,
    /// The slots being read for the tiles wanted, each at the stamp it is read at.
    filling: HashMap<TileKey, (TileStamp, Job<SlotBytes>)>,
    loading: HashMap<TileKey, Task<()>>,
}

impl Laid {
    fn new(ground: AtlasGround, layout: AtlasLayout, most: u32) -> Laid {
        Laid {
            ground,
            layout,
            most,
            residency: Residency::new(layout.slots),
            scales: HashMap::new(),
            canopies: HashMap::new(),
            covering: HashMap::new(),
            filling: HashMap::new(),
            loading: HashMap::new(),
        }
    }
}

/// A slot's heights, paint and surface, as the GPU takes them, and the level and the step its
/// heights are kept at.
struct SlotBytes {
    heights: Vec<u8>,
    paint: Vec<u8>,
    surface: Vec<u8>,
    scale: (f32, f32),
}

/// The versions of the values of a tile and of every tile round it at its level, which its slot
/// holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TileStamp([[TileVersion; 5]; 9]);

impl AtlasGround {
    fn laid(&self) -> LaidGround<'_> {
        LaidGround {
            paint: &self.paint,
            heights: &self.heights,
            warmth: &self.warmth,
            made: &self.made,
        }
    }

    fn versions(&self, tile: TileKey) -> [TileVersion; 5] {
        [
            self.heights.version_of(tile),
            self.paint.version_of(tile),
            self.warmth.version_of(tile),
            self.water.version_of(tile),
            self.waters.version_of(tile),
        ]
    }

    fn is_resident(&self, tile: TileKey) -> bool {
        self.heights.is_resident(tile)
            && self.paint.is_resident(tile)
            && (!self.made.reads_warmth() || self.warmth.is_resident(tile))
            && self.water.is_resident(tile)
            && self.waters.is_resident(tile)
    }

    /// The tile `tile` and every tile round it at its level, where they lie on a ground of
    /// `size`.
    fn round(tile: TileKey, size: GroundSize) -> [Option<TileKey>; 9] {
        let (across, down) = size.tiles_at(tile.level);
        let mut round = [None; 9];
        for (index, (dc, dr)) in (-1..=1i64)
            .flat_map(|dr| (-1..=1i64).map(move |dc| (dc, dr)))
            .enumerate()
        {
            let (column, row) = (i64::from(tile.column) + dc, i64::from(tile.row) + dr);
            let inside =
                (0..i64::from(across)).contains(&column) && (0..i64::from(down)).contains(&row);
            round[index] = inside.then_some(TileKey {
                level: tile.level,
                column: column as u32,
                row: row as u32,
            });
        }
        round
    }

    fn stamp(&self, tile: TileKey, size: GroundSize) -> TileStamp {
        TileStamp(
            AtlasGround::round(tile, size)
                .map(|tile| tile.map(|tile| self.versions(tile)).unwrap_or_default()),
        )
    }

    /// Reads the tile `tile` of each grid, and finds which terrains and waters it names while
    /// off the frame, so the frame that lays sheets over it finds them ready.
    fn load(&self, tile: TileKey) {
        for problem in [
            self.heights.read_tile(tile, |_| ()).err(),
            self.paint.read_tile(tile, |_| ()).err(),
            self.made
                .reads_warmth()
                .then(|| self.warmth.read_tile(tile, |_| ()).err())
                .flatten(),
            self.water.read_tile(tile, |_| ()).err(),
            self.waters.read_tile(tile, |_| ()).err(),
        ]
        .into_iter()
        .flatten()
        {
            warn!("ground tile {} doesn't load: {problem}", tile.name());
        }
    }

    /// The heights, paint and surface of the slot of `tile`, as the GPU takes them.
    fn slot(&self, tile: TileKey) -> SlotBytes {
        let level = tile.level;
        let first = (
            i64::from(tile.column) * i64::from(TILE_PIXELS) - 1,
            i64::from(tile.row) * i64::from(TILE_PIXELS) - 1,
        );
        let spacing = TileKey::spacing(level);
        let margin = (SHORE_REACH.0 / spacing.0).ceil() as u32;
        let wide = SLOT_SIDE + margin * 2;
        let around = (first.0 - i64::from(margin), first.1 - i64::from(margin));
        let heights = self.heights.block_at(level, around, wide, wide);
        let water = self.water.block_at(level, around, wide, wide);
        let falls = if wet(&heights, &water).any(|wet| wet) {
            // The fall is read farther round than the shore, on a block of its own.
            let far = fall_margin(spacing) as u32;
            let wider = wide + far * 2;
            let around = (around.0 - i64::from(far), around.1 - i64::from(far));
            WaterFalls::read(
                &standing(
                    &self.heights.block_at(level, around, wider, wider),
                    &self.water.block_at(level, around, wider, wider),
                ),
                wider as usize,
                spacing,
            )
            .block((far as usize, far as usize), wide as usize, wide as usize)
        } else {
            vec![Vec2::ZERO; heights.len()]
        };
        let levels = surface_levels(&heights, &water, wide as usize);
        let (side, skip) = (SLOT_SIDE as usize, margin as usize);
        let inner = |values: &[u8], bytes: usize| -> Vec<u8> {
            let mut kept = Vec::with_capacity(side * side * bytes);
            for row in skip..skip + side {
                let start = (row * wide as usize + skip) * bytes;
                kept.extend_from_slice(&values[start..start + side * bytes]);
            }
            kept
        };
        let kept = |values: &[f64]| -> Vec<f64> {
            let mut kept = Vec::with_capacity(side * side);
            for row in skip..skip + side {
                let start = row * wide as usize + skip;
                kept.extend_from_slice(&values[start..start + side]);
            }
            kept
        };
        let ground: Vec<f64> = heights.iter().map(|height| height.meters().0).collect();
        let (low, high) = kept(&ground)
            .into_iter()
            .chain(kept(&levels))
            .fold((f64::MAX, f64::MIN), |(low, high), height| {
                (low.min(height), high.max(height))
            });
        let step = ((high - low) / f64::from(u16::MAX)).max(f64::from(f32::EPSILON));
        let steps = |height: f64| {
            ((height - low) / step)
                .round()
                .clamp(0.0, f64::from(u16::MAX)) as u16
        };
        let shapes = surface_shapes(&ground, &levels, &falls, wide as usize, spacing);
        let surface: Vec<[u16; 4]> = shapes
            .iter()
            .zip(&levels)
            .map(|(shape, level)| [shape[0], shape[1], shape[2], steps(*level)].map(u16::to_le))
            .collect();
        let stepped: Vec<u16> = ground.iter().map(|height| steps(*height).to_le()).collect();
        SlotBytes {
            heights: inner(bytemuck::cast_slice(&stepped), 2),
            paint: paired(
                &self.laid().block_at(level, first, SLOT_SIDE, SLOT_SIDE),
                &self.waters.block_at(level, first, SLOT_SIDE, SLOT_SIDE),
            ),
            surface: inner(bytemuck::cast_slice(&surface), 8),
            scale: (low as f32, step as f32),
        }
    }
}

/// The height of the surface a sheet on water lies on over each of a lattice of points `columns`
/// across, in metres, the ground's and the water's levels at each given. The surface is the
/// water's where water stands over the ground, and beside it, [`LEVEL_RUNS_ON`] points out, the
/// highest water's next to it, so a sheet runs on flat into the bank and meets it where the water
/// does, and the ground beside the water knows how high over it it lies; away from any water it
/// lies under the ground.
fn surface_levels(heights: &[GroundHeight], water: &[WaterLevel], columns: usize) -> Vec<f64> {
    let rows = heights.len() / columns;
    let wet: Vec<bool> = wet(heights, water).collect();
    let ground = |index: usize| heights[index].meters().0;
    let level_of = |index: usize| water[index].height().map_or(f64::MIN, |level| level.0);
    let around = |here: usize| around(here, columns, rows);
    let mut levels: Vec<Option<f64>> = vec![None; heights.len()];
    for here in (0..heights.len()).filter(|&here| wet[here]) {
        levels[here] = Some(level_of(here));
    }
    let mut reached = waterline(&wet, columns);
    for _ in 0..LEVEL_RUNS_ON {
        if reached.is_empty() {
            break;
        }
        let next = beside_all(&reached, |here| {
            around(here).filter(|&there| levels[there].is_none())
        });
        let risen: Vec<Option<f64>> = next
            .iter()
            .map(|&here| {
                around(here)
                    .filter_map(|there| levels[there])
                    .max_by(f64::total_cmp)
            })
            .collect();
        for (&here, level) in next.iter().zip(risen) {
            levels[here] = level;
        }
        reached = next;
    }
    levels
        .iter()
        .enumerate()
        .map(|(here, level)| level.unwrap_or_else(|| ground(here) - DRY_SINK.0))
        .collect()
}

/// The shape of the surface over each of a lattice of points `columns` across, as the surface's
/// texels hold it, the ground's heights and the surface's levels at each given in metres, the
/// points lying `spacing` apart: how it falls, as `falls` say of each point in metres a metre
/// toward east and south, and how far it lies out from the waterline. Where the water stands over
/// the ground the point is out on it as deep as the water stands; on the ground beside it, as far
/// behind as the ground stands over the water's level, or where the water's map ends over ground
/// under its level, halfway to the first dry point.
fn surface_shapes(
    ground: &[f64],
    levels: &[f64],
    falls: &[Vec2],
    columns: usize,
    spacing: Meters,
) -> Vec<[u16; 3]> {
    let rows = ground.len() / columns;
    let wet: Vec<bool> = ground
        .iter()
        .zip(levels)
        .map(|(ground, level)| level > ground)
        .collect();
    let mut depths = vec![-DRY_SINK.0; ground.len()];
    for here in (0..ground.len()).filter(|&here| wet[here]) {
        depths[here] = levels[here] - ground[here];
    }
    let shore = beside_all(&waterline(&wet, columns), |here| {
        around(here, columns, rows).filter(|&there| !wet[there])
    });
    for &here in &shore {
        let beside: Vec<usize> = around(here, columns, rows)
            .filter(|&there| wet[there])
            .collect();
        let level = beside
            .iter()
            .map(|&there| levels[there])
            .fold(f64::MIN, f64::max);
        depths[here] = if level <= ground[here] {
            -(ground[here] - level)
        } else {
            let deep: f64 = beside.iter().map(|&there| depths[there]).sum();
            -deep / beside.len() as f64
        };
    }
    let shores = shore_distances(&depths, columns, spacing, SHORE_REACH, SHORE_BACK);
    (0..ground.len())
        .map(|here| {
            [
                fall_texel(falls[here].x),
                fall_texel(falls[here].y),
                shore_texel(shores[here]),
            ]
        })
        .collect()
}

/// The wet points of a lattice `columns` across with dry ground beside them: the only ones
/// anything on the ground lies beside.
fn waterline(wet: &[bool], columns: usize) -> Vec<usize> {
    let rows = wet.len() / columns;
    (0..wet.len())
        .filter(|&here| wet[here] && around(here, columns, rows).any(|there| !wet[there]))
        .collect()
}

/// The points round `here` on a lattice `columns` across and `rows` down.
fn around(here: usize, columns: usize, rows: usize) -> impl Iterator<Item = usize> {
    let (column, row) = ((here % columns) as isize, (here / columns) as isize);
    [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ]
    .into_iter()
    .map(move |(across, down)| (column + across, row + down))
    .filter(move |&(column, row)| {
        column >= 0 && row >= 0 && (column as usize) < columns && (row as usize) < rows
    })
    .map(move |(column, row)| row as usize * columns + column as usize)
}

/// Whether water stands over each point of the ground.
fn wet<'a>(
    heights: &'a [GroundHeight],
    water: &'a [WaterLevel],
) -> impl Iterator<Item = bool> + 'a {
    heights
        .iter()
        .zip(water)
        .map(|(ground, surface)| surface.millimeters() > ground.millimeters())
}

/// How high the water stands at each point, in metres, none on dry ground.
fn standing(heights: &[GroundHeight], water: &[WaterLevel]) -> Vec<Option<f64>> {
    wet(heights, water)
        .zip(water)
        .map(|(wet, surface)| wet.then(|| surface.height().map_or(0.0, |level| level.0)))
        .collect()
}

/// A surface's fall, in metres a metre, as its texel holds it.
fn fall_texel(fall: f32) -> u16 {
    if fall == 0.0 {
        return FALL_MIDDLE as u16;
    }
    let share = (fall / SURFACE_FALL_MOST).clamp(-1.0, 1.0);
    (share.signum() * share.abs().sqrt() * FALL_LEVELS + FALL_MIDDLE).round() as u16
}

/// How far a point lies from the nearest dry ground, as its texel holds it.
fn shore_texel(distance: Meters) -> u16 {
    ((distance.0 + SHORE_BACK.0) / (SHORE_REACH.0 + SHORE_BACK.0) * f64::from(u16::MAX)).round()
        as u16
}

/// Every point `beside` gives for any of `points`, each once, in order.
fn beside_all<I: Iterator<Item = usize>>(
    points: &[usize],
    beside: impl Fn(usize) -> I,
) -> Vec<usize> {
    let mut all: Vec<usize> = points.iter().flat_map(|&here| beside(here)).collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// The texels of the paint: the terrain at each pixel, then the water.
fn paired(terrains: &[u8], waters: &[u8]) -> Vec<u8> {
    let mut paired = Vec::with_capacity(terrains.len() * 2);
    for (terrain, water) in terrains.iter().zip(waters) {
        paired.extend_from_slice(&[*terrain, *water]);
    }
    paired
}

/// What the main world asks the GPU to write into the atlas, in order.
enum AtlasWrite {
    /// The atlas's textures made anew for a ground of `layout`, blank.
    Lay(AtlasLayout),
    /// The atlas's textures made anew with the slots of `layout`, each slot held before keeping
    /// what it holds.
    Grow(AtlasLayout),
    /// `bytes` written into `texture`'s layer `slot`, the whole of it.
    Slot {
        texture: AtlasTexture,
        slot: u32,
        bytes: Vec<u8>,
    },
}

/// Work on a worker, and what it came to once taken back: never in the frame it was handed out
/// in, so the work handed out in one frame runs side by side whatever the handoff.
enum Job<T> {
    Working { task: Task<T>, handed: FrameCount },
    Done(T),
    Taken,
}

impl<T: Send + 'static> Job<T> {
    fn spawn(work: impl FnOnce() -> T + Send + 'static, now: FrameCount) -> Job<T> {
        Job::Working {
            task: AsyncComputeTaskPool::get().spawn(async move { work() }),
            handed: now,
        }
    }

    /// Whether the work is done, taken back as `handoff` takes work once a frame has passed since
    /// it was handed out.
    fn is_done(&mut self, handoff: Handoff, now: FrameCount) -> bool {
        if matches!(self, Job::Working { handed, .. } if handed.0 != now.0)
            && let Job::Working { task, handed } = std::mem::replace(self, Job::Taken)
        {
            *self = match handoff.take(task) {
                Ok(done) => Job::Done(done),
                Err(task) => Job::Working { task, handed },
            };
        }
        matches!(self, Job::Done(_))
    }

    fn take(&mut self) -> Option<T> {
        match std::mem::replace(self, Job::Taken) {
            Job::Done(done) => Some(done),
            other => {
                *self = other;
                None
            }
        }
    }
}

/// Keeps the GPU's atlases in step with the grounds laid and the tiles wanted this frame, within
/// the frame's budget of uploads.
fn keep_atlases(
    mut atlases: Query<&mut TerrainAtlas>,
    mut budget: UploadBudget,
    handoff: Option<Res<Handoff>>,
    frame: Res<FrameCount>,
) {
    let handoff = handoff.as_deref().copied().unwrap_or_default();
    let now = *frame;
    for mut atlas in &mut atlases {
        let atlas = &mut *atlas;
        let grows = atlas.canopy.as_deref().is_some_and(Canopy::grows);
        let canopy_revision = atlas.canopy_revision;
        let Some(laid) = &mut atlas.laid else {
            continue;
        };
        let wanted = &atlas.wanted;
        laid.loading.retain(|_, task| !task.is_finished());
        laid.residency.next_frame();
        let size = laid.layout.size;
        let mut readying = 0;
        for &tile in wanted.iter().take(laid.layout.slots as usize) {
            let shown = laid.residency.want(tile).is_some();
            if laid
                .residency
                .is_current(tile, &laid.ground.stamp(tile, size))
            {
                continue;
            }
            if !laid.filling.contains_key(&tile) {
                if readying >= readied_at_once() {
                    continue;
                }
                readying += 1;
            }
            let mut loaded = true;
            for near in AtlasGround::round(tile, size).into_iter().flatten() {
                if laid.ground.is_resident(near) {
                    continue;
                }
                loaded = false;
                laid.loading.entry(near).or_insert_with(|| {
                    let ground = laid.ground.clone();
                    IoTaskPool::get().spawn(async move { ground.load(near) })
                });
            }
            if !loaded {
                continue;
            }
            // Read again now every tile round it is in memory: one read in anew may have changed.
            let stamp = laid.ground.stamp(tile, size);
            if laid.residency.is_current(tile, &stamp) {
                continue;
            }
            if !shown && !laid.residency.has_room(tile)
                || !laid.filling.contains_key(&tile) && laid.filling.len() >= fills_at_once()
            {
                continue;
            }
            let (filling, job) = laid.filling.entry(tile).or_insert_with(|| {
                let ground = laid.ground.clone();
                (stamp, Job::spawn(move || ground.slot(tile), now))
            });
            if *filling != stamp {
                let ground = laid.ground.clone();
                *filling = stamp;
                *job = Job::spawn(move || ground.slot(tile), now);
            }
            if !job.is_done(handoff, now) || !budget.spend(SLOT_BYTES) {
                continue;
            }
            let Some(SlotBytes {
                heights,
                paint,
                surface,
                scale,
            }) = job.take()
            else {
                continue;
            };
            laid.filling.remove(&tile);
            let Some(admitted) = laid.residency.admit(tile, stamp) else {
                continue;
            };
            if let Some(evicted) = admitted.evicted {
                laid.scales.remove(&evicted);
                laid.canopies.remove(&evicted);
            }
            if grows && let Some(laid_at) = laid.canopies.get_mut(&tile) {
                // What it shows was laid over the ground as it was: stale, under an older canopy.
                *laid_at = canopy_revision.wrapping_sub(1);
                laid.covering.remove(&tile);
            }
            if laid.scales.insert(tile, scale) != Some(scale) || !shown {
                atlas.revision += 1;
            }
            let slot = admitted.slot;
            for (texture, bytes) in [
                (AtlasTexture::Heights, heights),
                (AtlasTexture::Paint, paint),
                (AtlasTexture::Surface, surface),
            ] {
                atlas.writes.push(AtlasWrite::Slot {
                    texture,
                    slot,
                    bytes,
                });
            }
        }
        laid.filling.retain(|tile, _| wanted.contains(tile));
        let (canopy, revision) = (atlas.canopy.clone(), atlas.canopy_revision);
        for &tile in wanted.iter().take(laid.layout.slots as usize) {
            let Some(slot) = laid.residency.slot(tile) else {
                continue;
            };
            if laid.canopies.get(&tile) == Some(&revision)
                || !laid.covering.contains_key(&tile) && laid.covering.len() >= fills_at_once()
            {
                continue;
            }
            let cover = || {
                let canopy = canopy.clone();
                let ground = laid.ground.clone();
                Job::spawn(
                    move || {
                        canopy.map_or_else(CanopyBytes::bare, |canopy| {
                            canopy.over(tile, ground.laid())
                        })
                    },
                    now,
                )
            };
            let (covered_for, job) = laid
                .covering
                .entry(tile)
                .or_insert_with(|| (revision, cover()));
            if *covered_for != revision {
                *covered_for = revision;
                *job = cover();
            }
            if !job.is_done(handoff, now) || !budget.spend(CANOPY_BYTES) {
                continue;
            }
            let Some(CanopyBytes { colors, extents }) = job.take() else {
                continue;
            };
            laid.covering.remove(&tile);
            laid.canopies.insert(tile, revision);
            for (texture, bytes) in [
                (AtlasTexture::Canopy, colors),
                (AtlasTexture::CanopyExtent, extents),
            ] {
                atlas.writes.push(AtlasWrite::Slot {
                    texture,
                    slot,
                    bytes,
                });
            }
        }
        laid.covering.retain(|tile, _| wanted.contains(tile));
    }
}

/// The writes the render world is yet to make into a terrain's atlas.
#[derive(Component, Default)]
struct AtlasWrites(Vec<AtlasWrite>);

fn extract_writes(mut main: ResMut<MainWorld>, mut commands: Commands) {
    let main: &mut World = &mut main;
    let mut atlases = main.query::<(&RenderEntity, &mut TerrainAtlas)>();
    for (render, mut atlas) in atlases.iter_mut(main) {
        if atlas.writes.is_empty() {
            continue;
        }
        let writes = std::mem::take(&mut atlas.bypass_change_detection().writes);
        commands.entity(render.id()).insert(AtlasWrites(writes));
    }
}

fn write_atlas(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut atlases: Query<(Entity, &mut AtlasWrites, Option<&GpuTerrainAtlas>)>,
    mut uploaded: ResMut<UploadedBytes>,
) {
    for (entity, mut writes, held) in &mut atlases {
        let mut laid: Option<GpuTerrainAtlas> = None;
        for write in writes.0.drain(..) {
            match write {
                AtlasWrite::Lay(layout) => laid = Some(GpuTerrainAtlas::new(&device, layout)),
                AtlasWrite::Grow(layout) => {
                    let grown = GpuTerrainAtlas::new(&device, layout);
                    if let Some(atlas) = laid.as_ref().or(held) {
                        grown.take_from(&device, &queue, atlas);
                    }
                    laid = Some(grown);
                }
                AtlasWrite::Slot {
                    texture,
                    slot,
                    bytes,
                } => {
                    let Some(atlas) = laid.as_ref().or(held) else {
                        continue;
                    };
                    atlas.write(&queue, texture, slot, &bytes);
                    uploaded.0 += bytes.len() as u64;
                }
            }
        }
        if let Some(laid) = laid {
            commands.entity(entity).insert(laid);
        }
    }
}

impl GpuTerrainAtlas {
    /// Writes `bytes` into `texture`'s layer `slot`, the whole of it.
    fn write(&self, queue: &RenderQueue, texture: AtlasTexture, slot: u32, bytes: &[u8]) {
        queue.write_texture(
            TexelCopyTextureInfo {
                texture: self.texture(texture),
                mip_level: 0,
                origin: Origin3d {
                    x: 0,
                    y: 0,
                    z: slot,
                },
                aspect: TextureAspect::All,
            },
            bytes,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(texture.side() * texture.texel_bytes()),
                rows_per_image: Some(texture.side()),
            },
            Extent3d {
                width: texture.side(),
                height: texture.side(),
                depth_or_array_layers: 1,
            },
        );
    }

    /// Copies every layer `from` holds into the same layer of this atlas.
    fn take_from(&self, device: &RenderDevice, queue: &RenderQueue, from: &GpuTerrainAtlas) {
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("terrain atlas grown"),
        });
        for (which, texture, _) in &from.textures {
            encoder.copy_texture_to_texture(
                texture.as_image_copy(),
                self.texture(*which).as_image_copy(),
                Extent3d {
                    width: which.side(),
                    height: which.side(),
                    depth_or_array_layers: texture
                        .depth_or_array_layers()
                        .min(self.texture(*which).depth_or_array_layers()),
                },
            );
        }
        queue.submit([encoder.finish()]);
    }

    fn new(device: &RenderDevice, layout: AtlasLayout) -> GpuTerrainAtlas {
        let textures = [
            AtlasTexture::Heights,
            AtlasTexture::Paint,
            AtlasTexture::Surface,
            AtlasTexture::Canopy,
            AtlasTexture::CanopyExtent,
        ]
        .into_iter()
        .map(|which| {
            let texture = device.create_texture(&TextureDescriptor {
                label: Some("terrain atlas"),
                size: Extent3d {
                    width: which.side(),
                    height: which.side(),
                    depth_or_array_layers: layout.slots.max(2),
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: which.format(),
                usage: TextureUsages::TEXTURE_BINDING
                    | TextureUsages::COPY_SRC
                    | TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2Array),
                ..default()
            });
            (which, texture, view)
        })
        .collect();
        let layers = u64::from(layout.slots.max(2));
        let layer: u64 = [
            AtlasTexture::Heights,
            AtlasTexture::Paint,
            AtlasTexture::Surface,
            AtlasTexture::Canopy,
            AtlasTexture::CanopyExtent,
        ]
        .into_iter()
        .map(|which| u64::from(which.side() * which.side() * which.texel_bytes()))
        .sum();
        GpuTerrainAtlas {
            layout,
            textures,
            _held: ATLASES.hold(layers * layer),
        }
    }
}

/// The textures of every terrain atlas of the program.
pub static ATLASES: Pool = Pool::new("terrain atlases", Held::Gpu);

impl AtlasTexture {
    fn format(self) -> TextureFormat {
        match self {
            AtlasTexture::Heights => TextureFormat::R16Uint,
            AtlasTexture::Paint => TextureFormat::Rg8Uint,
            AtlasTexture::Surface => TextureFormat::Rgba16Uint,
            AtlasTexture::Canopy => TextureFormat::Rgba8UnormSrgb,
            AtlasTexture::CanopyExtent => TextureFormat::R16Unorm,
        }
    }

    fn texel_bytes(self) -> u32 {
        match self {
            AtlasTexture::Surface => 8,
            AtlasTexture::Canopy => 4,
            AtlasTexture::Heights | AtlasTexture::Paint | AtlasTexture::CanopyExtent => 2,
        }
    }

    /// The texels along a layer's side.
    fn side(self) -> u32 {
        match self {
            AtlasTexture::Heights | AtlasTexture::Paint | AtlasTexture::Surface => SLOT_SIDE,
            AtlasTexture::Canopy | AtlasTexture::CanopyExtent => CANOPY_TEXELS,
        }
    }
}
