//! The blades a ground's covers grow, laid out on the GPU. Each piece of a cover that grows blades
//! grows them over the cells of the ground the views look over, and the main world says which:
//! for each such cell, its paint and its heights, and where in the piece's slab its blades go, as
//! many as its paint asks for. A kernel lays every blade out of those alone, a row of the cell's
//! paint a thread, the same blades for the same ground every time. Each view draws the blades of
//! the cells in its frustum, farthest first, blended in its transparent pass with the cover's
//! material, lit by the ground's normal, casting no shadow. The
//! farther a blade, the fewer stand: below the grain they are thinned by their seeds and grown to
//! make up for those dropped, as strewn copies are, and the player's grass setting thins them all.

use std::any::TypeId;
use std::collections::BTreeMap;
use std::f32::consts::TAU;
use std::ops::Range;
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::camera::primitives::{Aabb, Frustum};
use bevy::camera::visibility::RenderLayers;
use bevy::core_pipeline::core_3d::{Transparent3d, TransparentSortingInfo3d};
use bevy::ecs::query::ROQueryItem;
use bevy::ecs::system::SystemParamItem;
use bevy::ecs::system::lifetimeless::{Read, SRes};
use bevy::material::MaterialProperties;
use bevy::material::key::{ErasedMaterialKey, ErasedMaterialPipelineKey, ErasedMeshPipelineKey};
use bevy::math::{Affine3A, DVec2, DVec3};
use bevy::mesh::{Mesh, MeshVertexBufferLayoutRef, MeshVertexBufferLayouts, PrimitiveTopology};
use bevy::pbr::{
    MATERIAL_BIND_GROUP_INDEX, MaterialFragmentShader, MaterialPipeline, MaterialVertexShader,
    MeshPipeline, MeshPipelineKey, PreparedMaterial, SetMeshViewBindGroup,
    SetMeshViewBindingArrayBindGroup, ViewKeyCache, alpha_mode_pipeline_key, init_prepass_pipeline,
};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::erased_render_asset::ErasedRenderAssets;
use bevy::render::material_bind_groups::MaterialBindGroupAllocators;
use bevy::render::render_phase::{
    AddRenderCommand, DrawFunctions, PhaseItem, PhaseItemExtraIndex, RenderCommand,
    RenderCommandResult, TrackedRenderPass, ViewSortedRenderPhases,
};
use bevy::render::render_resource::binding_types::{
    storage_buffer_read_only_sized, storage_buffer_sized, uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayout, BindGroupLayoutDescriptor,
    BindGroupLayoutEntries, Buffer, BufferUsages, CachedRenderPipelineId, ComputePassDescriptor,
    ComputePipeline, PipelineCache, PipelineCompilationOptions, PipelineLayoutDescriptor,
    RawComputePipelineDescriptor, RenderPipelineDescriptor, ShaderModuleDescriptor, ShaderSource,
    ShaderStages, ShaderType, SpecializedMeshPipeline, StorageBuffer, UniformBuffer,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::sync_world::MainEntity;
use bevy::render::view::{ExtractedView, RetainedViewEntity};
use bevy::render::{ExtractSchedule, MainWorld, Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::ShaderDefVal;

use super::cull::read_buffer;
use super::draw::ExtractedGround;
use super::kept::{self, KeptBindGroup, KeptBuffer};
use super::slab::{SLABS, Slab, SlabBlock, SlabSpace};
use crate::core::ground::{LaidGround, SAMPLES_PER_METER};
use crate::core::math::{Pos, Rect, Size};
use crate::core::render::origin::{OriginPlugin, RenderOrigin};
use crate::core::render::sample::{DrawnCount, DrawnViews, ViewsOf};
use crate::core::render::world::RenderProgress;
use crate::core::render::world::cover::CoverMaterial;
use crate::core::render::world::lids::{CardShape, GroundLids, UprightCard};
use crate::core::render::world::lod::{GRAIN_PIXELS, cover_band};
use crate::core::units::{GROUND_ORIGIN, Meters};
use crate::core::work::OffFrame;

pub struct GrassPlugin;

impl Plugin for GrassPlugin {
    fn build(&self, app: &mut App) {
        crate::shader_library!(app, "grass.wesl");
        if !app.is_plugin_added::<OriginPlugin>() {
            app.add_plugins(OriginPlugin);
        }
        if app.get_sub_app(RenderApp).is_none() {
            return;
        }
        app.init_resource::<GrassChanges>();
        app.sub_app_mut(RenderApp)
            .init_resource::<GrassArenas>()
            .add_render_command::<Transparent3d, DrawGrassBlades>()
            .add_systems(RenderStartup, start_grass.after(init_prepass_pipeline))
            .add_systems(ExtractSchedule, extract_grass)
            .add_systems(
                Render,
                (
                    grow_grass
                        .after(RenderSystems::PrepareViews)
                        .before(RenderSystems::Queue),
                    bind_grass.in_set(RenderSystems::PrepareBindGroups),
                    queue_grass.in_set(RenderSystems::Queue),
                ),
            );
    }
}

/// The paint pixels along a side of a cell of grass: a cell is the most one kernel's workgroup lays
/// out, a row of its pixels a thread.
pub const GRASS_CELL_PIXELS: u32 = 64;

/// The height samples along a side of the ground a cell of grass grows on: from one before the
/// cell's first pixel to one past its last, so a blade at its edge reads the slope beside it.
pub const GRASS_HEIGHT_SIDE: u32 = GRASS_CELL_PIXELS + 3;

/// What a cell of grass's paint holds past the ground's edge: no terrain paints there.
pub const NO_TERRAIN: u8 = u8::MAX;

/// A blade's shape at size 1: how wide it stands at its root and how tall.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BladeShape {
    pub width: f32,
    pub height: f32,
}

/// Which piece of which cover grows blades: the `nth` of those that do of the cover of the terrain
/// whose look the ground's draw reads at row `look`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GrassPieceKey {
    pub look: u8,
    pub nth: u32,
}

/// The pieces a terrain's covers grow blades of.
pub type GrassPieces = BTreeMap<GrassPieceKey, GrassPiece>;

/// A cover's piece that grows blades, as the GPU grows it: where `terrain`, its number in the paint,
/// `per_square_meter` blades a square metre, each `shape` at a size between `size`'s and a colour
/// between `color`'s, scattered by `seed`, drawn in the cover's `material` as its `piece`th piece.
#[derive(Clone, Debug, PartialEq)]
pub struct GrassPiece {
    pub key: GrassPieceKey,
    pub terrain: u8,
    pub piece: u32,
    pub seed: u64,
    pub per_square_meter: f32,
    pub size: (f32, f32),
    pub color: (LinearRgba, LinearRgba),
    pub shape: BladeShape,
    pub material: Handle<CoverMaterial>,
}

impl GrassPiece {
    /// How far across the piece's largest blades measure.
    pub fn extent(&self) -> Meters {
        Meters(f64::from(
            self.shape.width.max(self.shape.height) * self.size.1,
        ))
    }

    /// How many blades a pixel of paint the piece's terrain paints grows, on average.
    pub fn per_pixel(&self) -> f32 {
        let pixel = 1.0 / SAMPLES_PER_METER as f32;
        self.per_square_meter * pixel * pixel
    }

    /// The number every blade's draws of the piece start from, mixed from its seed and which piece
    /// of which terrain's cover it is.
    pub fn salt(&self) -> u32 {
        let folded = (self.seed ^ (self.seed >> 32)) as u32;
        pcg(pcg(folded ^ self.piece) ^ u32::from(self.terrain))
    }
}

/// Where a cell of grass lies among the cells of the ground, from its first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GrassCell {
    pub column: u32,
    pub row: u32,
}

impl GrassCell {
    /// How far a cell reaches each way.
    pub const SIDE: Meters = Meters(GRASS_CELL_PIXELS as f64 / SAMPLES_PER_METER as f64);

    /// The cells reaching into `rect` among the `across` × `down` of the ground.
    pub fn within(
        rect: Rect<Meters>,
        (across, down): (u32, u32),
    ) -> impl Iterator<Item = GrassCell> {
        let side = GrassCell::SIDE.0;
        let first = |at: f64, origin: f64, count: u32| {
            (((at - origin) / side).floor().max(0.0) as u32).min(count)
        };
        let end = |at: f64, origin: f64, count: u32| {
            ((((at - origin) / side).floor() + 1.0).max(0.0) as u32).min(count)
        };
        let columns = first(rect.min_x(), GROUND_ORIGIN.x, across)
            ..end(rect.max_x(), GROUND_ORIGIN.x, across);
        let rows =
            first(rect.min_y(), GROUND_ORIGIN.y, down)..end(rect.max_y(), GROUND_ORIGIN.y, down);
        rows.flat_map(move |row| columns.clone().map(move |column| GrassCell { column, row }))
    }

    /// The cell's first pixel of paint.
    pub fn first_pixel(self) -> (u32, u32) {
        (
            self.column * GRASS_CELL_PIXELS,
            self.row * GRASS_CELL_PIXELS,
        )
    }

    /// The ground the cell covers.
    pub fn bounds(self) -> Rect<Meters> {
        let side = GrassCell::SIDE.0;
        Rect::new(
            Pos::new(
                GROUND_ORIGIN.x + self.column as f64 * side,
                GROUND_ORIGIN.y + self.row as f64 * side,
            ),
            Size::new(side, side),
        )
    }
}

/// The ground a cell of grass grows on, as its blades are laid out of it: the terrain painting
/// each of its pixels, row by row, and the ground's height in metres at each of its
/// [`GRASS_HEIGHT_SIDE`] samples each way, row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct GrassGround {
    pub cell: GrassCell,
    pub paint: Vec<u8>,
    pub heights: Vec<f32>,
}

impl GrassGround {
    /// The ground `cell` grows on, as `laid` lays it.
    pub fn of(cell: GrassCell, laid: LaidGround, off: &OffFrame) -> GrassGround {
        let (columns, rows) = laid.paint.pixels();
        let (first_column, first_row) = cell.first_pixel();
        let laid_out = laid.whole(off).block_at(
            0,
            (i64::from(first_column), i64::from(first_row)),
            GRASS_CELL_PIXELS,
            GRASS_CELL_PIXELS,
        );
        let paint = (first_row..first_row + GRASS_CELL_PIXELS)
            .flat_map(|row| {
                (first_column..first_column + GRASS_CELL_PIXELS).map(move |column| (column, row))
            })
            .zip(laid_out)
            .map(|((column, row), terrain)| {
                if column < columns && row < rows {
                    terrain
                } else {
                    NO_TERRAIN
                }
            })
            .collect();
        let heights = laid.heights.whole(off);
        let sample = 1.0 / SAMPLES_PER_METER as f64;
        let heights = (0..GRASS_HEIGHT_SIDE)
            .flat_map(|row| (0..GRASS_HEIGHT_SIDE).map(move |column| (column, row)))
            .map(|(column, row)| {
                let at = |first: u32, along: u32, origin: f64| {
                    origin + (first as f64 - 1.0 + along as f64) * sample
                };
                heights
                    .height_at(Pos::new(
                        at(first_column, column, GROUND_ORIGIN.x),
                        at(first_row, row, GROUND_ORIGIN.y),
                    ))
                    .0 as f32
            })
            .collect();
        GrassGround {
            cell,
            paint,
            heights,
        }
    }

    /// The ground's height at `at`, east and south of the cell's corner, read between the samples
    /// round it as the ground's own is.
    fn height_at(&self, at: Vec2) -> f32 {
        let sample = at * SAMPLES_PER_METER as f32;
        let whole = sample.floor();
        let t = sample - whole;
        let local = whole.as_ivec2() + IVec2::ONE;
        let height = |off: IVec2| {
            let last = IVec2::splat(GRASS_HEIGHT_SIDE as i32 - 1);
            let held = (local + off).clamp(IVec2::ZERO, last).as_uvec2();
            self.heights[(held.y * GRASS_HEIGHT_SIDE + held.x) as usize]
        };
        let north = height(IVec2::ZERO).lerp(height(IVec2::X), t.x);
        let south = height(IVec2::Y).lerp(height(IVec2::ONE), t.x);
        north.lerp(south, t.y)
    }
}

/// A cell of ground sown with a piece's blades: where each of its rows starts among them, how many
/// there are in all, and those that don't grow for standing up through what lies over the ground.
#[derive(Clone, Debug, PartialEq)]
pub struct SownCell {
    pub ground: GrassGround,
    pub rows: Vec<u32>,
    pub blades: u32,
    /// Of each pixel's blades, by their places among them, those that don't grow: none at all
    /// where every blade grows. A pixel grows no more than [`BLADES_A_PIXEL`].
    pub held_down: Vec<u64>,
}

/// The most blades a pixel of paint grows, as a terrain may ask no more of a square metre.
const BLADES_A_PIXEL: u32 = u64::BITS;

impl SownCell {
    /// The blades of `piece` `ground` grows under `lids`, as the kernel lays them out.
    pub fn of(ground: GrassGround, piece: &GrassPiece, lids: &GroundLids) -> SownCell {
        let salt = piece.salt();
        let (first_column, first_row) = ground.cell.first_pixel();
        let corner = ground.cell.bounds().origin;
        let pixel = 1.0 / SAMPLES_PER_METER as f64;
        let reach = f64::from(piece.shape.width * piece.size.1 / 2.0);
        let open = lids
            .over(ground.cell.bounds().inflate(reach, reach))
            .is_empty();
        let mut held_down: Vec<u64> = Vec::new();
        if !open {
            held_down.resize((GRASS_CELL_PIXELS * GRASS_CELL_PIXELS) as usize, 0);
        }
        let mut rows = Vec::with_capacity(GRASS_CELL_PIXELS as usize);
        let mut blades = 0;
        for row in 0..GRASS_CELL_PIXELS {
            rows.push(blades);
            for column in 0..GRASS_CELL_PIXELS {
                let at = (row * GRASS_CELL_PIXELS + column) as usize;
                if ground.paint[at] != piece.terrain {
                    continue;
                }
                let stream = grass_stream(salt, first_column + column, first_row + row);
                let grown = blades_of(stream, piece.per_pixel());
                if open {
                    blades += grown;
                    continue;
                }
                let stretch = Rect::new(
                    Pos::new(
                        corner.x + f64::from(column) * pixel,
                        corner.y + f64::from(row) * pixel,
                    ),
                    Size::new(pixel, pixel),
                )
                .inflate(reach, reach);
                let over = lids.over(stretch);
                if over.is_empty() {
                    blades += grown;
                    continue;
                }
                for blade in 0..grown.min(BLADES_A_PIXEL) {
                    let sown = SownBlade::of(piece, stream, blade);
                    let root = (Vec2::new(column as f32, row as f32) + sown.off) * pixel as f32;
                    let stands = DVec2::new(corner.x, corner.y) + root.as_dvec2();
                    let card = UprightCard {
                        foot: DVec3::new(stands.x, f64::from(ground.height_at(root)), stands.y),
                        half: (sown.across * piece.shape.width * sown.size / 2.0).as_dvec2(),
                        tall: f64::from(piece.shape.height * sown.size),
                        shape: CardShape::Blade,
                    };
                    if over.pierced_by(&card) {
                        held_down[at] |= 1 << blade;
                    }
                }
                blades += grown - held_down[at].count_ones();
            }
        }
        if held_down.iter().all(|held| *held == 0) {
            held_down.clear();
        }
        SownCell {
            ground,
            rows,
            blades,
            held_down,
        }
    }

    /// How many bytes of it go to the GPU.
    pub fn bytes(&self) -> usize {
        self.ground.paint.len()
            + size_of_val(self.ground.heights.as_slice())
            + size_of_val(self.rows.as_slice())
            + size_of_val(self.held_down.as_slice())
    }
}

/// What a blade's draws make of it, as the kernel reads them: where in its pixel it stands, its
/// size, and which way its base lies.
struct SownBlade {
    off: Vec2,
    size: f32,
    across: Vec2,
}

impl SownBlade {
    /// The `blade`th blade of a pixel whose draws come from `stream`.
    fn of(piece: &GrassPiece, stream: u32, blade: u32) -> SownBlade {
        let draw = |which: u32| grass_random(stream, 1 + blade * BLADE_DRAWS + which);
        let yaw = draw(2) * TAU;
        SownBlade {
            off: Vec2::new(draw(0), draw(1)),
            size: piece.size.0.lerp(piece.size.1, draw(3)),
            across: Vec2::new(yaw.cos(), -yaw.sin()),
        }
    }
}

/// How many draws each blade takes of its pixel's, after the one that says how many there are.
const BLADE_DRAWS: u32 = 6;

/// How many blades a pixel whose draws come from `stream` grows, where a pixel grows `wanted` on
/// average: its whole part, and one more as often as its fraction says.
pub fn blades_of(stream: u32, wanted: f32) -> u32 {
    wanted.floor() as u32 + u32::from(grass_random(stream, 0) < wanted.fract())
}

/// The draws of the pixel at `column` and `row` of the ground's paint, for a piece of `salt`.
pub fn grass_stream(salt: u32, column: u32, row: u32) -> u32 {
    pcg(pcg(column ^ salt) ^ row)
}

/// The `draw`th draw of `stream`, from 0 up to but not 1.
pub fn grass_random(stream: u32, draw: u32) -> f32 {
    (pcg(stream.wrapping_add(draw)) >> 8) as f32 / (1u32 << 24) as f32
}

/// A blade as the kernel lays it out: where its root stands, east and south of its cell's corner
/// and at its height, its size, the ground's normal under it, its turn about the up axis, how far
/// its colour lies from its piece's first to its second, how heavily its pixel is painted, its
/// seed, and its cell's corner, by its place among the terrain's anchors.
#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub struct Blade {
    pub root: Vec3,
    pub size: f32,
    pub normal: Vec3,
    pub yaw: f32,
    pub tint: f32,
    pub weight: f32,
    pub seed: f32,
    pub anchor: u32,
}

/// A cell whose blades the kernel lays out: what is sown there, where its first blade goes in the
/// slab, and its corner's place among the terrain's anchors.
pub struct GrowingCell<'a> {
    pub sown: &'a SownCell,
    pub first: u32,
    pub anchor: u32,
}

impl Blade {
    pub const BYTES: u64 = 48;
}

/// What the GPU holds of a terrain's grass, as the main world keeps it in step: where each cell's
/// blades lie in its piece's slab, none for a cell that grows none.
#[derive(Default)]
pub struct GrassArena {
    spaces: BTreeMap<GrassPieceKey, SlabSpace>,
    cells: HashMap<(GrassPieceKey, GrassCell), Option<SlabBlock>>,
}

impl GrassArena {
    /// Grows the blades of `piece` as `sown`: what the render world must take in.
    pub fn grow(&mut self, piece: &GrassPiece, sown: Arc<SownCell>) -> Option<GrassChange> {
        let space = (self.spaces.entry(piece.key)).or_insert_with(|| SlabSpace::new(Blade::BYTES));
        let key = (piece.key, sown.ground.cell);
        let stood = self.cells.remove(&key).flatten();
        let cut = stood.map(|block| {
            space.free(block);
            let (piece, cell) = key;
            GrassChange::Cut { piece, cell }
        });
        if sown.blades == 0 {
            self.cells.insert(key, None);
            return cut;
        }
        let block = space.alloc(u64::from(sown.blades) * Blade::BYTES);
        let first = (space.range(block)?.start / Blade::BYTES) as u32;
        self.cells.insert(key, Some(block));
        Some(GrassChange::Grown {
            piece: piece.key,
            first,
            capacity: space.capacity(),
            bounds: blade_bounds(&sown.ground, piece),
            sown,
        })
    }

    /// Lets go of the blades of `piece` over `cell`.
    pub fn cut(&mut self, piece: GrassPieceKey, cell: GrassCell) -> Option<GrassChange> {
        let block = self.cells.remove(&(piece, cell))?;
        if let (Some(block), Some(space)) = (block, self.spaces.get_mut(&piece)) {
            space.free(block);
        }
        Some(GrassChange::Cut { piece, cell })
    }

    /// Lets go of all that is grown of every piece but `pieces`, as the render world does once it
    /// takes in that these are the ones that grow.
    pub fn keep(&mut self, pieces: &GrassPieces) {
        self.spaces.retain(|piece, _| pieces.contains_key(piece));
        self.cells
            .retain(|(piece, _), _| pieces.contains_key(piece));
    }

    /// Whether the blades of `piece` over `cell` are grown.
    pub fn holds(&self, piece: GrassPieceKey, cell: GrassCell) -> bool {
        self.cells.contains_key(&(piece, cell))
    }

    /// Every piece's cells grown.
    pub fn grown(&self) -> impl Iterator<Item = (GrassPieceKey, GrassCell)> + '_ {
        self.cells.keys().copied()
    }

    /// How many blades the arena holds.
    pub fn blades(&self) -> u64 {
        self.cells
            .iter()
            .filter_map(|((piece, _), block)| {
                let range = self.spaces.get(piece)?.range((*block)?)?;
                Some((range.end - range.start) / Blade::BYTES)
            })
            .sum()
    }
}

/// A change to a terrain's grass the render world takes in: the pieces it grows, blades grown
/// over a cell, a cell's let go, how thickly the player has them stand, or all of it gone.
#[derive(Clone)]
pub enum GrassChange {
    /// What was grown of each piece still among them stands.
    Pieces(Arc<GrassPieces>),
    Grown {
        piece: GrassPieceKey,
        sown: Arc<SownCell>,
        first: u32,
        capacity: u64,
        bounds: Aabb,
    },
    Cut {
        piece: GrassPieceKey,
        cell: GrassCell,
    },
    Thinned(GrassThinning),
    Dropped,
}

/// How thickly the player has a terrain's grass stand, and how far off the eye it has thinned out
/// to nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrassThinning {
    pub density: f32,
    pub covered: Meters,
}

/// The changes the terrains made to their grass since the render world last took them, each by
/// the terrain it belongs to, in order. Held only where a render world takes them.
#[derive(Resource, Default)]
pub struct GrassChanges(pub Vec<(Entity, GrassChange)>);

/// The box every blade of `piece` over `ground` stands in, however it is grown or turned, east and
/// south of the cell's corner.
fn blade_bounds(ground: &GrassGround, piece: &GrassPiece) -> Aabb {
    let side = GrassCell::SIDE.0 as f32;
    let (low, high) = ground
        .heights
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), &at| {
            (low.min(at), high.max(at))
        });
    let reach = Vec3::splat(piece.extent().0 as f32 * GRAIN_GROWTH);
    Aabb::from_min_max(
        Vec3::new(0.0, low, 0.0) - reach,
        Vec3::new(side, high, side) + reach,
    )
}

/// The most a blade is grown to make up for those its distance thins: past it, a blade is too
/// far to see.
const GRAIN_GROWTH: f32 = 8.0;

fn pcg(value: u32) -> u32 {
    let state = value.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let word = ((state >> ((state >> 28) + 4)) ^ state).wrapping_mul(277_803_737);
    (word >> 22) ^ word
}

/// Each terrain's grass as the GPU holds it, by the terrain.
#[derive(Resource, Default)]
pub struct GrassArenas(pub HashMap<Entity, GpuGrass>);

/// A terrain's grass on the GPU: its pieces, each one's slab of blades, the cells whose blades the
/// slabs hold, the cells waiting for the kernel, and how thickly blades stand.
#[derive(Default)]
pub struct GpuGrass {
    pieces: Arc<GrassPieces>,
    slabs: BTreeMap<GrassPieceKey, Slab>,
    cells: HashMap<(GrassPieceKey, GrassCell), GpuGrassCell>,
    growing: Vec<Growing>,
    thinning: Option<GrassThinning>,
    /// The places among the anchors no cell holds, and how many places there are.
    free_anchors: Vec<u32>,
    anchors: u32,
}

/// Where a cell's blades lie in its piece's slab, the box they stand in from its corner, and its
/// corner's place among the terrain's anchors.
struct GpuGrassCell {
    blades: Range<u32>,
    bounds: Aabb,
    anchor: u32,
}

impl GpuGrass {
    fn take_anchor(&mut self) -> u32 {
        self.free_anchors.pop().unwrap_or_else(|| {
            self.anchors += 1;
            self.anchors - 1
        })
    }

    /// Where the corner of each cell lies from `origin`, east and south, by its place among the
    /// anchors.
    fn anchor_bytes(&self, origin: Pos<Meters>) -> Vec<u8> {
        let mut bytes = vec![0u8; self.anchors.max(1) as usize * 8];
        for (&(_, cell), held) in &self.cells {
            let offset = corner_offset(cell, origin);
            let at = held.anchor as usize * 8;
            bytes[at..at + 4].copy_from_slice(&offset.x.to_le_bytes());
            bytes[at + 4..at + 8].copy_from_slice(&offset.z.to_le_bytes());
        }
        bytes
    }
}

/// Where the corner of `cell` lies from `origin`, in the world the views see.
fn corner_offset(cell: GrassCell, origin: Pos<Meters>) -> Vec3 {
    let corner = cell.bounds().origin;
    Vec3::new(
        (corner.x - origin.x) as f32,
        0.0,
        (corner.y - origin.y) as f32,
    )
}

/// A cell whose blades the kernel is yet to lay out: its piece, what is sown there, where its
/// blades go in the slab, which must hold `capacity` bytes, and its corner's place among the
/// anchors.
struct Growing {
    piece: GrassPieceKey,
    sown: Arc<SownCell>,
    first: u32,
    anchor: u32,
    capacity: u64,
}

/// Takes the changes the terrains made since the last frame was extracted, whenever they were
/// made.
fn extract_grass(mut main: ResMut<MainWorld>, mut arenas: ResMut<GrassArenas>) {
    let changes = std::mem::take(
        &mut main
            .resource_mut::<GrassChanges>()
            .bypass_change_detection()
            .0,
    );
    for (terrain, change) in changes {
        if let GrassChange::Dropped = change {
            arenas.0.remove(&terrain);
            continue;
        }
        let grass = arenas.0.entry(terrain).or_default();
        match change {
            GrassChange::Pieces(pieces) => {
                grass.slabs.retain(|piece, _| pieces.contains_key(piece));
                for piece in pieces.keys() {
                    grass.slabs.entry(*piece).or_insert_with(|| {
                        Slab::new("grass blades", BufferUsages::STORAGE, &SLABS)
                    });
                }
                let gone = |(piece, _): &(GrassPieceKey, GrassCell), _: &mut GpuGrassCell| {
                    !pieces.contains_key(piece)
                };
                for (_, cell) in grass.cells.extract_if(gone) {
                    grass.free_anchors.push(cell.anchor);
                }
                grass.pieces = pieces;
            }
            GrassChange::Grown {
                piece,
                sown,
                first,
                capacity,
                bounds,
            } => {
                let cell = sown.ground.cell;
                let anchor = match grass.cells.get(&(piece, cell)) {
                    Some(held) => held.anchor,
                    None => grass.take_anchor(),
                };
                grass.cells.insert(
                    (piece, cell),
                    GpuGrassCell {
                        blades: first..first + sown.blades,
                        bounds,
                        anchor,
                    },
                );
                grass.growing.push(Growing {
                    piece,
                    sown,
                    first,
                    anchor,
                    capacity,
                });
            }
            GrassChange::Cut { piece, cell } => {
                if let Some(held) = grass.cells.remove(&(piece, cell)) {
                    grass.free_anchors.push(held.anchor);
                }
            }
            GrassChange::Thinned(thinning) => grass.thinning = Some(thinning),
            GrassChange::Dropped => {}
        }
    }
}

/// The kernel laying out blades, and the pipelines drawing them in every cover's material.
#[derive(Resource)]
struct GrassPipeline {
    kernel: GrassKernel,
    material: MaterialPipeline,
    blades: BindGroupLayoutDescriptor,
    layout: MeshVertexBufferLayoutRef,
    built: HashMap<(MeshPipelineKey, ErasedMaterialKey), CachedRenderPipelineId>,
    /// What each view draws of each terrain's grass this frame, farthest first.
    drawn: HashMap<(RetainedViewEntity, Entity), Vec<BladeDraw>>,
}

/// A cell's blades as a view draws them: on its material's pipeline, with its piece's bindings.
struct BladeDraw {
    pipeline: CachedRenderPipelineId,
    piece: GrassPieceKey,
    blades: Range<u32>,
}

fn start_grass(
    mut commands: Commands,
    device: Res<RenderDevice>,
    mesh: Res<MeshPipeline>,
    mut layouts: ResMut<MeshVertexBufferLayouts>,
) {
    let blades = BindGroupLayoutDescriptor::new(
        "grass_blades",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::VERTEX_FRAGMENT,
            (
                (100, storage_buffer_read_only_sized(false, None)),
                (101, uniform_buffer::<BladeLook>(false)),
                (102, storage_buffer_read_only_sized(false, None)),
            ),
        ),
    );
    let blade_mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]])
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32; 3]])
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32; 2]])
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, vec![[0.0f32; 2]])
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.0f32; 4]]);
    commands.insert_resource(GrassPipeline {
        kernel: GrassKernel::new(&device),
        material: MaterialPipeline {
            mesh_pipeline: mesh.clone(),
        },
        blades,
        layout: blade_mesh.get_mesh_vertex_buffer_layout(&mut layouts),
        built: HashMap::default(),
        drawn: HashMap::default(),
    });
}

/// The kernel laying out a cell's blades of a piece from its ground, a workgroup a cell.
pub struct GrassKernel {
    pipeline: ComputePipeline,
    layout: BindGroupLayout,
}

/// A piece as the kernel reads it.
#[derive(ShaderType, Clone, Copy, Debug, Default)]
struct KernelPiece {
    per_pixel: f32,
    size_low: f32,
    size_high: f32,
    salt: u32,
    terrain: u32,
    samples_per_metre: u32,
}

/// A cell as the kernel reads it: its first pixel, where its blades go in the slab, its corner's
/// place among the terrain's anchors, and where its pixels start among those that hold blades
/// down, [`ALL_GROW`] where none does.
#[derive(ShaderType, Clone, Copy, Debug, Default)]
struct KernelCell {
    first: UVec2,
    blade: u32,
    anchor: u32,
    held_down: u32,
}

const ALL_GROW: u32 = u32::MAX;

impl GrassKernel {
    pub fn new(device: &RenderDevice) -> GrassKernel {
        let layout = device.create_bind_group_layout(
            "grass_kernel",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer::<KernelPiece>(false),
                    storage_buffer_read_only_sized(false, None),
                    storage_buffer_read_only_sized(false, None),
                    storage_buffer_read_only_sized(false, None),
                    storage_buffer_read_only_sized(false, None),
                    storage_buffer_read_only_sized(false, None),
                    storage_buffer_sized(false, None),
                ),
            ),
        );
        let module = device.create_and_validate_shader_module(ShaderModuleDescriptor {
            label: Some("grass_kernel"),
            source: ShaderSource::Wgsl(include_str!("grass.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grass_kernel"),
            bind_group_layouts: &[Some(&layout)],
            ..default()
        });
        let pipeline = device.create_compute_pipeline(&RawComputePipelineDescriptor {
            label: Some("grass_kernel"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("grow"),
            compilation_options: PipelineCompilationOptions::default(),
            cache: None,
        });
        GrassKernel { pipeline, layout }
    }

    /// Lays out the blades of `piece` sown in each of `cells` into `blades`, each cell's from the
    /// first it names.
    pub fn grow(
        &self,
        device: &RenderDevice,
        queue: &RenderQueue,
        piece: &GrassPiece,
        cells: &[GrowingCell],
        blades: &Buffer,
    ) {
        if cells.is_empty() {
            return;
        }
        let mut uniform = UniformBuffer::from(KernelPiece {
            per_pixel: piece.per_pixel(),
            size_low: piece.size.0,
            size_high: piece.size.1,
            salt: piece.salt(),
            terrain: u32::from(piece.terrain),
            samples_per_metre: SAMPLES_PER_METER,
        });
        uniform.write_buffer(device, queue);
        let mut held_down: Vec<UVec2> = Vec::new();
        let mut heads = Vec::new();
        for cell in cells {
            let (column, row) = cell.sown.ground.cell.first_pixel();
            heads.push(KernelCell {
                first: UVec2::new(column, row),
                blade: cell.first,
                anchor: cell.anchor,
                held_down: if cell.sown.held_down.is_empty() {
                    ALL_GROW
                } else {
                    held_down.len() as u32
                },
            });
            let halves = |held: &u64| UVec2::new(*held as u32, (*held >> 32) as u32);
            held_down.extend(cell.sown.held_down.iter().map(halves));
        }
        // A binding holds something, though every blade grows.
        if held_down.is_empty() {
            held_down.push(UVec2::ZERO);
        }
        let mut heads = StorageBuffer::from(heads);
        let mut held_down = StorageBuffer::from(held_down);
        let mut rows = StorageBuffer::from(
            cells
                .iter()
                .flat_map(|cell| cell.sown.rows.iter().copied())
                .collect::<Vec<u32>>(),
        );
        let mut paint = StorageBuffer::from(
            cells
                .iter()
                .flat_map(|cell| {
                    cell.sown
                        .ground
                        .paint
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|four| u32::from_le_bytes(*four))
                })
                .collect::<Vec<u32>>(),
        );
        let mut heights = StorageBuffer::from(
            cells
                .iter()
                .flat_map(|cell| cell.sown.ground.heights.iter().copied())
                .collect::<Vec<f32>>(),
        );
        heads.write_buffer(device, queue);
        rows.write_buffer(device, queue);
        paint.write_buffer(device, queue);
        heights.write_buffer(device, queue);
        held_down.write_buffer(device, queue);
        let (Some(heads), Some(rows), Some(paint), Some(heights), Some(held_down)) = (
            heads.binding(),
            rows.binding(),
            paint.binding(),
            heights.binding(),
            held_down.binding(),
        ) else {
            return;
        };
        let Some(piece_binding) = uniform.binding() else {
            return;
        };
        let group = device.create_bind_group(
            "grass_kernel",
            &self.layout,
            &BindGroupEntries::sequential((
                piece_binding,
                heads,
                rows,
                paint,
                heights,
                held_down,
                blades.as_entire_binding(),
            )),
        );
        let mut encoder = device.create_command_encoder(&default());
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some("grass_kernel"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(cells.len() as u32, 1, 1);
        }
        queue.submit([encoder.finish()]);
    }

    /// The blades `blades` holds, as the kernel laid them out.
    pub fn read(device: &RenderDevice, queue: &RenderQueue, blades: &Buffer) -> Vec<Blade> {
        read_buffer(device, queue, blades)
            .as_chunks::<{ Blade::BYTES as usize }>()
            .0
            .iter()
            .map(|bytes| {
                let word = |at: usize| {
                    f32::from_le_bytes([
                        bytes[at * 4],
                        bytes[at * 4 + 1],
                        bytes[at * 4 + 2],
                        bytes[at * 4 + 3],
                    ])
                };
                Blade {
                    root: Vec3::new(word(0), word(1), word(2)),
                    size: word(3),
                    normal: Vec3::new(word(4), word(5), word(6)),
                    yaw: word(7),
                    tint: word(8),
                    weight: word(9),
                    seed: word(10),
                    anchor: word(11).to_bits(),
                }
            })
            .collect()
    }
}

/// Lays out the blades of every cell grown since the last frame, before anything draws them.
fn grow_grass(
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    pipeline: Option<Res<GrassPipeline>>,
    mut arenas: ResMut<GrassArenas>,
) {
    let Some(pipeline) = pipeline else {
        return;
    };
    for grass in arenas.0.values_mut() {
        if grass.growing.is_empty() {
            continue;
        }
        let growing = std::mem::take(&mut grass.growing);
        for (key, piece) in grass.pieces.iter() {
            let cells: Vec<&Growing> = growing
                .iter()
                .filter(|growing| growing.piece == *key)
                .filter(|growing| {
                    grass
                        .cells
                        .get(&(*key, growing.sown.ground.cell))
                        .is_some_and(|cell| cell.blades.start == growing.first)
                })
                .collect();
            let Some(capacity) = cells.iter().map(|growing| growing.capacity).max() else {
                continue;
            };
            let Some(slab) = grass.slabs.get_mut(key) else {
                continue;
            };
            slab.fit(&device, &queue, capacity);
            let Some(blades) = slab.buffer() else {
                continue;
            };
            let laid: Vec<GrowingCell> = cells
                .iter()
                .map(|growing| GrowingCell {
                    sown: &growing.sown,
                    first: growing.first,
                    anchor: growing.anchor,
                })
                .collect();
            pipeline.kernel.grow(&device, &queue, piece, &laid, blades);
        }
    }
}

/// How a piece's blades look and thin, as their shader reads it.
#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
struct BladeLook {
    color_from: Vec4,
    color_to: Vec4,
    width: f32,
    height: f32,
    piece: u32,
    density: f32,
    grain_pixels: f32,
    grain_growth: f32,
    covered_start: f32,
    covered: f32,
}

/// A terrain's pieces as they are bound to draw, each once its slab and its cover's material are
/// on the GPU.
#[derive(Component, Default)]
struct GrassBindings {
    /// Where each cell's anchor lies from the views' origin.
    anchors: Option<KeptBuffer>,
    pieces: BTreeMap<GrassPieceKey, PieceBinding>,
}

impl GrassBindings {
    /// The bind group of the piece at `piece` and how it is drawn, once it can be.
    fn drawn(&self, piece: GrassPieceKey) -> Option<(&BindGroup, &BoundBlades)> {
        let binding = self.pieces.get(&piece)?;
        Some((binding.blades.as_ref()?.group(), binding.bound.as_ref()?))
    }
}

/// How a piece's blades look, their bind group, and once its slab and its cover's material are
/// on the GPU, how they are drawn.
#[derive(Default)]
struct PieceBinding {
    look: UniformBuffer<BladeLook>,
    blades: Option<KeptBindGroup>,
    bound: Option<BoundBlades>,
}

/// A piece's cover's material's bind group, and how its material is drawn.
struct BoundBlades {
    material: BindGroup,
    properties: Arc<MaterialProperties>,
}

#[allow(clippy::too_many_arguments)]
fn bind_grass(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    pipeline: Option<Res<GrassPipeline>>,
    materials: Res<ErasedRenderAssets<PreparedMaterial>>,
    allocators: Res<MaterialBindGroupAllocators>,
    arenas: Res<GrassArenas>,
    mut grounds: Query<(Entity, &MainEntity, Option<&mut GrassBindings>), With<ExtractedGround>>,
    origin: Res<RenderOrigin>,
) {
    let Some(pipeline) = pipeline else {
        return;
    };
    let layout = cache.get_bind_group_layout(&pipeline.blades);
    let allocator = allocators.get(&TypeId::of::<CoverMaterial>());
    for (entity, main, kept) in &mut grounds {
        let Some(grass) = arenas.0.get(&main.id()) else {
            continue;
        };
        let mut made = None;
        let bindings = match kept {
            Some(kept) => kept.into_inner(),
            None => made.insert(GrassBindings::default()),
        };
        let anchors = KeptBuffer::holding(
            bindings.anchors.take(),
            &device,
            &queue,
            "grass anchors",
            BufferUsages::STORAGE,
            &grass.anchor_bytes(origin.at()),
        );
        let anchors = bindings.anchors.insert(anchors).buffer();
        (bindings.pieces).retain(|piece, _| grass.pieces.contains_key(piece));
        let (covered_start, covered) = cover_band(grass.thinning.map(|thinning| thinning.covered));
        for (key, piece) in grass.pieces.iter() {
            let binding = bindings.pieces.entry(*key).or_default();
            let look = BladeLook {
                color_from: piece.color.0.to_vec4(),
                color_to: piece.color.1.to_vec4(),
                width: piece.shape.width,
                height: piece.shape.height,
                piece: piece.piece,
                density: grass.thinning.map_or(1.0, |thinning| thinning.density),
                grain_pixels: GRAIN_PIXELS,
                grain_growth: GRAIN_GROWTH,
                covered_start,
                covered,
            };
            kept::hold_uniform(&mut binding.look, look, &device, &queue);
            binding.bound = None;
            let slab = grass.slabs.get(key).and_then(Slab::buffer);
            let (Some(slab), Some(look)) = (slab, binding.look.binding()) else {
                continue;
            };
            binding.blades = Some(KeptBindGroup::kept_or_made(
                binding.blades.take(),
                &device,
                "grass_blades",
                &layout,
                &BindGroupEntries::with_indices((
                    (100, slab.as_entire_binding()),
                    (101, look),
                    (102, anchors.as_entire_binding()),
                )),
            ));
            binding.bound = materials.get(piece.material.id()).and_then(|prepared| {
                Some(BoundBlades {
                    material: allocator?
                        .get(prepared.binding.group)?
                        .bind_group()?
                        .clone(),
                    properties: prepared.properties.clone(),
                })
            });
        }
        if let Some(made) = made {
            commands.entity(entity).insert(made);
        }
    }
}

/// Queues each terrain's blades into the transparent pass of every camera view its layers show,
/// a cell an item, so they sort with whatever else the pass blends: of each piece bound to draw,
/// the cells whose blades' box reaches into the view's frustum.
#[allow(clippy::too_many_arguments)]
fn queue_grass(
    cache: Res<PipelineCache>,
    pipeline: Option<ResMut<GrassPipeline>>,
    draws: Res<DrawFunctions<Transparent3d>>,
    mut phases: ResMut<ViewSortedRenderPhases<Transparent3d>>,
    keys: Res<ViewKeyCache>,
    arenas: Res<GrassArenas>,
    progress: Res<RenderProgress>,
    views: Query<(&ExtractedView, &Frustum, Option<&RenderLayers>)>,
    grounds: Query<(
        Entity,
        &MainEntity,
        &ExtractedGround,
        Option<&GrassBindings>,
    )>,
    origin: Res<RenderOrigin>,
    counts: Option<Res<DrawnViews>>,
) {
    let Some(mut pipeline) = pipeline else {
        return;
    };
    let pipeline = &mut *pipeline;
    pipeline.drawn.clear();
    let placed = |cell: GrassCell, held: &GpuGrassCell| {
        let offset = Vec3A::from(corner_offset(cell, origin.at()));
        Aabb {
            center: held.bounds.center + offset,
            half_extents: held.bounds.half_extents,
        }
    };
    let draw_function = draws.read().id::<DrawGrassBlades>();
    for (view, frustum, layers) in &views {
        let (Some(phase), Some(&key)) = (
            phases.get_mut(&view.retained_view_entity),
            keys.get(&view.retained_view_entity),
        ) else {
            continue;
        };
        let eye = view.world_from_view.translation();
        for (entity, &main, ground, bindings) in &grounds {
            if !layers.unwrap_or_default().intersects(ground.layers()) {
                continue;
            }
            let Some(grass) = arenas.0.get(&main.id()) else {
                continue;
            };
            let Some(bindings) = bindings else {
                if grass.cells.values().any(|cell| !cell.blades.is_empty()) {
                    progress.left_out();
                }
                continue;
            };
            let mut drawn: Vec<(f32, Vec3, BladeDraw)> = grass
                .cells
                .iter()
                .filter(|&(&(_, at), cell)| {
                    !cell.blades.is_empty()
                        && frustum.intersects_obb(
                            &placed(at, cell),
                            &Affine3A::IDENTITY,
                            true,
                            true,
                        )
                })
                .filter_map(|(&(piece, at), cell)| {
                    let Some((_, bound)) = bindings.drawn(piece) else {
                        progress.left_out();
                        return None;
                    };
                    let pipeline_id = pipeline.specialize(&cache, key, &bound.properties)?;
                    let center = Vec3::from(placed(at, cell).center);
                    Some((
                        center.distance_squared(eye),
                        center,
                        BladeDraw {
                            pipeline: pipeline_id,
                            piece,
                            blades: cell.blades.clone(),
                        },
                    ))
                })
                .collect();
            drawn.sort_by(|a, b| b.0.total_cmp(&a.0));
            if let Some(counts) = &counts {
                counts.count(
                    ViewsOf::Cameras,
                    "grass cells",
                    DrawnCount {
                        draws: drawn.len() as u32,
                        triangles: (drawn.iter())
                            .map(|(_, _, draw)| u64::from(draw.blades.end - draw.blades.start))
                            .sum(),
                        tested: grass.cells.len() as u32,
                        drawn: drawn.len() as u32,
                    },
                );
            }
            for (index, (_, center, draw)) in drawn.iter().enumerate() {
                phase.add_transient(Transparent3d {
                    sorting_info: TransparentSortingInfo3d::Sorted {
                        mesh_center: *center,
                        depth_bias: 0.0,
                    },
                    distance: 0.0,
                    pipeline: draw.pipeline,
                    entity: (entity, main),
                    draw_function,
                    batch_range: index as u32..index as u32 + 1,
                    extra_index: PhaseItemExtraIndex::None,
                    indexed: false,
                });
            }
            pipeline.drawn.insert(
                (view.retained_view_entity, entity),
                drawn.into_iter().map(|(_, _, draw)| draw).collect(),
            );
        }
    }
}

impl GrassPipeline {
    /// The pipeline drawing blades in the material `properties` describes in a view of `view`'s
    /// key, queued the first time it is asked for.
    fn specialize(
        &mut self,
        cache: &PipelineCache,
        view: MeshPipelineKey,
        properties: &MaterialProperties,
    ) -> Option<CachedRenderPipelineId> {
        let key = (view, properties.material_key.clone());
        if let Some(&id) = self.built.get(&key) {
            return Some(id);
        }
        let descriptor = self.descriptor(view, properties)?;
        let id = cache.queue_render_pipeline(descriptor);
        self.built.insert(key, id);
        Some(id)
    }

    /// The pipeline bevy would draw a mesh with positions, normals, both uvs and colours of the
    /// material in, its shader drawing blades instead: three vertices a blade, read from the
    /// piece's slab, with the piece's bindings where the mesh's would be.
    fn descriptor(
        &self,
        view: MeshPipelineKey,
        properties: &MaterialProperties,
    ) -> Option<RenderPipelineDescriptor> {
        let mesh_key =
            view | MeshPipelineKey::from_primitive_topology_and_strip_index(
                PrimitiveTopology::TriangleList,
                None,
            ) | properties
                .mesh_pipeline_key_bits
                .downcast::<MeshPipelineKey>()
                | alpha_mode_pipeline_key(
                    properties.alpha_mode,
                    &Msaa::from_samples(view.msaa_samples()),
                );
        let mut descriptor = self
            .material
            .mesh_pipeline
            .specialize(mesh_key, &self.layout)
            .ok()?;
        let group = ShaderDefVal::UInt(
            "MATERIAL_BIND_GROUP".into(),
            MATERIAL_BIND_GROUP_INDEX as u32,
        );
        let mut defs = vec![group, "GRASS_BLADE".into()];
        if properties.bindless {
            defs.push("BINDLESS".into());
        }
        if let Some(shader) = properties.get_shader(MaterialVertexShader) {
            descriptor.vertex.shader = shader;
        }
        let fragment = descriptor.fragment.as_mut()?;
        if let Some(shader) = properties.get_shader(MaterialFragmentShader) {
            fragment.shader = shader;
        }
        descriptor.layout.insert(
            MATERIAL_BIND_GROUP_INDEX,
            properties.material_layout.clone()?,
        );
        if let Some(specialize) = properties.user_specialize {
            let key = ErasedMaterialPipelineKey {
                mesh_key: ErasedMeshPipelineKey::new(mesh_key),
                material_key: properties.material_key.clone(),
                type_id: TypeId::of::<CoverMaterial>(),
            };
            specialize(&self.material, &mut descriptor, &self.layout, key).ok()?;
        }
        descriptor.label = Some("grass_blades".into());
        descriptor.layout[BLADES_GROUP] = self.blades.clone();
        descriptor.vertex.buffers = Vec::new();
        descriptor.vertex.shader_defs.extend(defs.iter().cloned());
        descriptor.fragment.as_mut()?.shader_defs.extend(defs);
        Some(descriptor)
    }
}

/// The bind group of a piece's blades, after the view's two, where a mesh's would be.
const BLADES_GROUP: usize = 2;

type DrawGrassBlades = (
    SetMeshViewBindGroup<0>,
    SetMeshViewBindingArrayBindGroup<1>,
    DrawBlades,
);

/// Draws the cells of a terrain's grass an item stands for, of what the view draws of it, each on
/// its material's pipeline with its piece's bindings and its material's.
struct DrawBlades;

impl<P: PhaseItem> RenderCommand<P> for DrawBlades {
    type Param = (
        SRes<GrassPipeline>,
        SRes<PipelineCache>,
        SRes<RenderProgress>,
    );
    type ViewQuery = Read<ExtractedView>;
    type ItemQuery = Read<GrassBindings>;

    fn render<'w>(
        item: &P,
        view: ROQueryItem<'w, '_, Self::ViewQuery>,
        bindings: Option<ROQueryItem<'w, '_, Self::ItemQuery>>,
        (pipeline, cache, progress): SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let (pipeline, cache, progress) = (
            pipeline.into_inner(),
            cache.into_inner(),
            progress.into_inner(),
        );
        let (Some(bindings), Some(drawn)) = (
            bindings,
            pipeline
                .drawn
                .get(&(view.retained_view_entity, item.entity())),
        ) else {
            progress.left_out();
            return RenderCommandResult::Skip;
        };
        let range = item.batch_range();
        for draw in drawn
            .get(range.start as usize..range.end as usize)
            .into_iter()
            .flatten()
        {
            let Some((blades, bound)) = bindings.drawn(draw.piece) else {
                progress.left_out();
                continue;
            };
            let Some(drawing) = cache.get_render_pipeline(draw.pipeline) else {
                progress.awaiting(cache.get_render_pipeline_state(draw.pipeline));
                continue;
            };
            pass.set_render_pipeline(drawing);
            pass.set_bind_group(BLADES_GROUP, blades, &[]);
            pass.set_bind_group(MATERIAL_BIND_GROUP_INDEX, &bound.material, &[]);
            pass.draw(draw.blades.start * 3..draw.blades.end * 3, 0..1);
        }
        RenderCommandResult::Success
    }
}
