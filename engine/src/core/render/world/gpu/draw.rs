//! The ground of every terrain drawn from one shared grid, a piece of a level of its clipmap an
//! instance, its heights and paint read from the clipmap's layers, in every view's opaque pass,
//! prepass and shadow maps. Each level draws the ground its layer holds, less what the level
//! under it draws, and each view draws the pieces of it that lie in its frustum, among the
//! terrains its layers show. Over the ground, sheets are drawn from the same pieces, each with a
//! material of its own: a cover's a hair over the ground its terrain paints, blended in the
//! view's transparent pass, and a liquid's on the liquid wherever it lies, drawn solid after
//! everything solid, over a copy of the picture behind it.

use std::any::TypeId;
use std::ops::Range;
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::asset::uuid::Uuid;
use bevy::camera::primitives::{Aabb, Frustum};
use bevy::camera::visibility::RenderLayers;
use bevy::core_pipeline::core_3d::{
    CORE_3D_DEPTH_FORMAT, Opaque3d, Opaque3dBatchSetKey, Opaque3dBinKey, Transparent3d,
    TransparentSortingInfo3d,
};
use bevy::core_pipeline::prepass::{
    Opaque3dPrepass, OpaqueNoLightmap3dBatchSetKey, OpaqueNoLightmap3dBinKey,
    prepass_target_descriptors,
};
use bevy::ecs::query::{QueryItem, ROQueryItem};
use bevy::ecs::system::SystemParamItem;
use bevy::ecs::system::lifetimeless::{Read, SRes};
use bevy::material::MaterialProperties;
use bevy::material::key::{ErasedMaterialKey, ErasedMaterialPipelineKey, ErasedMeshPipelineKey};
use bevy::math::Affine3A;
use bevy::mesh::{
    Mesh, MeshVertexBufferLayoutRef, MeshVertexBufferLayouts, PrimitiveTopology, VertexBufferLayout,
};
use bevy::pbr::{
    LightEntity, LightKeyCache, MATERIAL_BIND_GROUP_INDEX, MaterialFragmentShader,
    MaterialPipeline, MaterialVertexShader, MeshPipeline, MeshPipelineKey, PreparedMaterial,
    PrepassPipeline, SetMeshViewBindGroup, SetMeshViewBindingArrayBindGroup,
    SetPrepassViewBindGroup, SetPrepassViewEmptyBindGroup, Shadow, ShadowBatchSetKey, ShadowBinKey,
    Transmissive3d, ViewKeyCache, ViewKeyPrepassCache, alpha_mode_pipeline_key,
    init_prepass_pipeline,
};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::render::erased_render_asset::ErasedRenderAssets;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::material_bind_groups::MaterialBindGroupAllocators;
use bevy::render::mesh::allocator::MeshSlabs;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_phase::{
    AddRenderCommand, BinnedPhaseItem, BinnedRenderPhase, BinnedRenderPhaseType, DrawFunctions,
    InputUniformIndex, PhaseItem, PhaseItemExtraIndex, RenderCommand, RenderCommandResult,
    SetItemPipeline, TrackedRenderPass, ViewBinnedRenderPhases, ViewSortedRenderPhases,
};
use bevy::render::render_resource::binding_types::{
    sampler, storage_buffer_read_only_sized, texture_2d, texture_2d_array, uniform_buffer,
};
use bevy::render::render_resource::{
    AddressMode, BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries,
    Buffer, BufferUsages, CachedRenderPipelineId, CompareFunction, DepthBiasState,
    DepthStencilState, Face, FilterMode, FragmentState, IndexFormat, MultisampleState,
    PipelineCache, PrimitiveState, RawBufferVec, RenderPipelineDescriptor, Sampler,
    SamplerBindingType, SamplerDescriptor, ShaderStages, ShaderType, SpecializedMeshPipeline,
    SpecializedRenderPipeline, SpecializedRenderPipelines, StencilState, StorageBuffer,
    TextureSampleType, UniformBuffer, VertexAttribute, VertexFormat, VertexState, VertexStepMode,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::sync_component::SyncComponent;
use bevy::render::sync_world::MainEntity;
use bevy::render::texture::{FallbackImage, GpuImage};
use bevy::render::view::{ExtractedView, RetainedViewEntity};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::{Shader, ShaderDefVal};

use super::super::shadow_views::{Look, Stamp, StillCasters, UnseenFace};
use super::canopy::{CANOPY_EXTENT_MAX, CANOPY_SIDE_MAX};
use super::clipmap::{
    ClipmapLayout, ClipmapShown, ClipmapTexture, GpuClipmap, GroundClipmap, SampleRect,
};
use super::cull;
use super::kept::{self, KeptBindGroup};
use super::surface::SURFACE_FALL_MOST;
use crate::core::ground::{PaintNames, SAMPLES_PER_METER, TILE_PIXELS};
use crate::core::math::Pos;
use crate::core::render::origin::RenderOrigin;
use crate::core::render::sample::{DrawnCount, DrawnViews, ViewsOf};
use crate::core::render::video::{LiquidMirrors, VideoPreferences, ViewDistance};
use crate::core::render::world::RenderProgress;
use crate::core::render::world::liquid::{OPEN_REACH, SHORE_BACK, SHORE_REACH};
use crate::core::render::world::lod::{GRAIN_PIXELS, SPLIT_SHARE, horizon_band};
use crate::core::render::world::sky_picture;
use crate::core::units::{GROUND_ORIGIN, Meters};
use crate::core::vfx::shader::hash_helpers;
use crate::core::work::Work;

/// The ground a terrain draws: what its clipmap holds of it, what it is painted with, and the
/// sheets laid over it.
#[derive(Component, Clone)]
#[require(GroundClipmap)]
pub struct GroundDraw {
    pub paint: GroundPaint,
    pub sheets: Arc<[GroundSheet]>,
}

/// A sheet over the ground: lying over what `over` says, in `color`, drawn with `material`, a
/// material whose shader draws the points of a sheet (`sheet_point` in `sheet.wesl`).
#[derive(Clone, Debug)]
pub struct GroundSheet {
    pub over: SheetOver,
    pub color: LinearRgba,
    pub material: UntypedHandle,
}

/// What a sheet lies over: a hair over the ground wherever the terrain at this place among the
/// area's paints it, blended over it; or on the liquid wherever the liquid at this place among the
/// area's lies, drawn solid over a copy of the picture behind it, with the sky's picture, if the
/// area has one, to mirror.
#[derive(Clone, Debug, PartialEq)]
pub enum SheetOver {
    Terrain(u8),
    Liquid {
        liquid: u8,
        sky: Option<Handle<Image>>,
    },
}

impl SheetOver {
    fn index(&self) -> u8 {
        match self {
            SheetOver::Terrain(index) | SheetOver::Liquid { liquid: index, .. } => *index,
        }
    }

    fn is_liquid(&self) -> bool {
        matches!(self, SheetOver::Liquid { .. })
    }
}

/// What a terrain's ground is painted with: the terrains' pictures as one stack, white at the
/// bottom for a terrain that has none; for each terrain its colour and tile in the first row of
/// `layers`, its picture's place in the stack and its silt in the second and how it looks soaked
/// in the third; for each liquid how fast it fades each colour and its murk in the first row of
/// `liquids`, and the colour of its depths in the second; the shader board its lit shader reads;
/// and how rough and how reflective it lies dry.
#[derive(Clone, Debug)]
pub struct GroundPaint {
    pub pictures: Handle<Image>,
    pub layers: Handle<Image>,
    pub liquids: Handle<Image>,
    pub board: Handle<Image>,
    pub roughness: f32,
    pub reflectance: f32,
}

/// The lit shader of the ground, which whoever publishes the board it reads composes with the
/// helpers that read it.
pub const GROUND_LIT_SHADER: Handle<Shader> = Handle::Uuid(
    Uuid::from_u128(0x7269_6674_6772_6f75_6e64_0000_0000_0002),
    std::marker::PhantomData,
);

/// The ground's lit shader: its own text, then the helpers `board_helpers` reads the world's board
/// with, which it reads the rain by, and the hashes those draw on.
pub fn ground_lit_shader(board_helpers: &str) -> Shader {
    Shader::from_wesl(
        format!(
            "{}\n{}\n{board_helpers}",
            include_str!("terrain_lit.wesl"),
            hash_helpers(),
        ),
        "engine/core/render/world/gpu/terrain_lit.wesl",
    )
}

pub struct GroundDrawPlugin;

impl Plugin for GroundDrawPlugin {
    fn build(&self, app: &mut App) {
        crate::shader_library!(app, "terrain.wesl");
        crate::shader_library!(app, "sheet.wesl");
        bevy::asset::embedded_asset!(app, "terrain_depth.wesl");
        app.add_plugins(ExtractComponentPlugin::<GroundDraw>::default());
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<SpecializedRenderPipelines<GroundPipeline>>()
            .add_render_command::<Opaque3d, DrawLitGround>()
            .add_render_command::<Opaque3dPrepass, DrawGroundDepth>()
            .add_render_command::<Shadow, DrawGroundDepth>()
            .add_render_command::<Transparent3d, DrawGroundSheets<false>>()
            .add_render_command::<Transmissive3d, DrawGroundSheets<true>>()
            .add_systems(RenderStartup, start.after(init_prepass_pipeline))
            .add_systems(
                Render,
                (
                    (lay_grounds.before(cull::prepare_culls), prepare_grounds)
                        .chain()
                        .after(RenderSystems::PrepareViews)
                        .before(RenderSystems::Queue),
                    (bind_grounds, bind_sheets)
                        .chain()
                        .in_set(RenderSystems::PrepareBindGroups),
                    (queue_lit, queue_prepass, queue_shadows, queue_sheets)
                        .in_set(RenderSystems::Queue),
                ),
            );
    }
}

/// A terrain's ground as the render world draws it, while it is shown: what its clipmap shows,
/// and its sheets.
#[derive(Component, Clone)]
pub struct ExtractedGround {
    shown: Arc<ClipmapShown>,
    paint: GroundPaint,
    layers: RenderLayers,
    sheets: Arc<[GroundSheet]>,
}

impl ExtractedGround {
    /// The render layers the terrain shows on.
    pub fn layers(&self) -> &RenderLayers {
        &self.layers
    }
}

impl SyncComponent<RenderApp> for GroundDraw {
    type Target = ExtractedGround;
}

impl ExtractComponent<RenderApp> for GroundDraw {
    type QueryData = (
        &'static GroundDraw,
        &'static GroundClipmap,
        Option<&'static RenderLayers>,
        &'static InheritedVisibility,
    );
    type QueryFilter = ();
    type Out = ExtractedGround;

    fn extract_component(
        (draw, clipmap, layers, visible): QueryItem<'_, '_, Self::QueryData>,
    ) -> Option<ExtractedGround> {
        visible.get().then(|| ExtractedGround {
            shown: clipmap.shown().clone(),
            paint: draw.paint.clone(),
            layers: layers.cloned().unwrap_or_default(),
            sheets: draw.sheets.clone(),
        })
    }
}

/// Lights the ground in the main pass, with the view's lights, shadows, ambient occlusion and fog.
type DrawLitGround = (
    SetItemPipeline,
    SetMeshViewBindGroup<0>,
    SetMeshViewBindingArrayBindGroup<1>,
    DrawGround<true>,
);

/// Writes the ground's depth, and its normal and motion where the view keeps them: for the
/// prepass of a camera and for a light's shadow map.
type DrawGroundDepth = (
    SetItemPipeline,
    SetPrepassViewBindGroup<0>,
    SetPrepassViewEmptyBindGroup<1>,
    DrawGround<false>,
);

/// Draws each of a terrain's sheets of a pass over its pieces, lit as the view's lights,
/// shadows, ambient occlusion and fog light them, each with its own material: those drawn solid
/// over the picture behind them when `THROUGH`, else those blended.
type DrawGroundSheets<const THROUGH: bool> = (
    SetMeshViewBindGroup<0>,
    SetMeshViewBindingArrayBindGroup<1>,
    DrawSheets<THROUGH>,
);

/// The bind group of the ground's pieces and clipmap, after the view's two, and of its paint; a
/// sheet's own with the ground's in its place, and its cover's material after.
const GROUND_GROUP: usize = 2;
const PAINT_GROUP: usize = 3;

/// What every piece of a terrain shares, as the shaders read it.
#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
struct TerrainGround {
    /// Where the anchor the samples are counted from lies, in metres from the views' origin.
    anchor: Vec2,
    /// The cells along a piece's side, and the samples along a layer's.
    grid_cells: u32,
    side: u32,
    /// The widest a canopy's props are told to be, and the most they are told to show from
    /// the side.
    canopy_extent_max: f32,
    canopy_side_max: f32,
    /// How many pixels across a prop must span for the view to draw it rather than thin it away.
    grain_pixels: f32,
    /// How many props of one source a node of the tree they stand in holds at the most, and the
    /// widest a node of them standing may be, as a share of how far off the eye it lies: as wide
    /// a node the view draws props by, whichever stands.
    node_props: f32,
    split_share: f32,
    /// From where off the eye the props thin out toward the view's horizon, and the horizon: 0
    /// and 0 where they stand as far as the ground goes.
    horizon_start: f32,
    horizon: f32,
    /// How far the surface's texels tell a point lies from the shoreline at their most, in
    /// metres, out on the liquid and back over dry ground.
    shore_reach: f32,
    shore_back: f32,
}

/// A piece of a level as the shaders read it: its first sample, the samples its points keep
/// within, which are what it draws, and its level. Samples are counted from the level's sample
/// at or before the anchor.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct GroundPiece {
    first: [i32; 2],
    low: [i32; 2],
    high: [i32; 2],
    level: u32,
    /// A piece's pairs of numbers each begin on eight bytes in a shader, so its size is a
    /// multiple of eight there.
    rounds_out: u32,
}

/// A level of the clipmap as the shaders read it, its samples counted from the level's sample
/// at or before the anchor.
#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
struct GroundLevel {
    /// The samples toward whose edges the level's points morph onto the level above.
    morph_low: IVec2,
    morph_high: IVec2,
    /// The samples that may be read: those on the ground that the level's layer holds.
    read_low: IVec2,
    read_high: IVec2,
    /// Where the anchor's sample lies in the layer, and among the samples a sheet's uv spans.
    wrap: UVec2,
    tile: UVec2,
    /// How many of the finest samples the anchor lies past the level's sample at or before it.
    rest: Vec2,
    /// The finest samples between two of the level's, and the metres.
    scale: f32,
    spacing: f32,
    /// Over how many samples in from the edges the level morphs: none for the coarsest drawn.
    morph: f32,
}

/// The grids pieces are drawn from, from 0 to 1 across each way, by the cells along their side.
#[derive(Resource, Default)]
struct GroundGrid(HashMap<u32, (RawBufferVec<Vec3>, RawBufferVec<u32>)>);

/// A piece of a level as a view may draw it: the ground it spans, from the views' origin, the
/// parts of it the level under it leaves, and what it tells of itself.
struct LaidPiece {
    bounds: Aabb,
    parts: Vec<GroundPiece>,
    triangles: u64,
    terrains: PaintNames,
    liquids: PaintNames,
    relief: Arc<Relief>,
}

/// What the ground drawn of a piece takes its shape from: the parts of it drawn, the readings of
/// the ground it lies by, and the edges it morphs toward where any of it does.
#[derive(Debug, PartialEq, Eq)]
struct Relief {
    parts: Vec<SampleRect>,
    level: u8,
    read: Option<Stamp>,
    morphs_onto: [Option<Stamp>; 4],
    morphs: Option<SampleRect>,
}

/// A terrain's levels and pieces on the GPU, and which pieces each view draws.
#[derive(Component)]
struct GroundBuffers {
    /// What the pieces were laid for: what the clipmap shows, where the views' origin stands
    /// and how far the player has the view reach.
    laid_for: Option<(Arc<ClipmapShown>, Pos<Meters>, ViewDistance)>,
    laid: Vec<LaidPiece>,
    /// Which laying of the levels and the pieces stands.
    laying: Stamp,
    /// The cells along a piece's side.
    cells: u32,
    /// The lowest ground the pieces span.
    lowest: f32,
    levels: StorageBuffer<Vec<GroundLevel>>,
    pieces: RawBufferVec<GroundPiece>,
    /// What `pieces` held when it was last written: a frame laying the same pieces again
    /// writes nothing.
    pieces_written: Vec<GroundPiece>,
    ground: UniformBuffer<TerrainGround>,
    /// The instances each view draws, among `pieces`: of the ground, and of each sheet.
    views: HashMap<RetainedViewEntity, Range<u32>>,
    /// The pieces each light's view was found to reach.
    cast: HashMap<RetainedViewEntity, CastPieces>,
    sheet_views: HashMap<RetainedViewEntity, Vec<Range<u32>>>,
}

/// The pieces a light's view reaches, by their place among those laid, the view and the laying
/// they were found through, the ground they draw, and how it looks: as it did for as long as the
/// view reaches the same ground, wherever else it is laid anew.
struct CastPieces {
    through: cull::CullView,
    laying: Stamp,
    reached: Vec<usize>,
    reliefs: Vec<Arc<Relief>>,
    looks: Stamp,
}

impl CastPieces {
    fn found(
        laid: &[LaidPiece],
        laying: Stamp,
        (culled, lit): (cull::CullView, &Frustum),
        was: Option<CastPieces>,
    ) -> CastPieces {
        let reached: Vec<usize> = (laid.iter().enumerate())
            .filter(|(_, piece)| culled.reaches(lit, &piece.bounds))
            .map(|(at, _)| at)
            .collect();
        let reliefs: Vec<Arc<Relief>> = (reached.iter())
            .map(|&at| laid[at].relief.clone())
            .collect();
        let looks = was
            .filter(|was| was.through == culled && was.reliefs == reliefs)
            .map_or_else(Stamp::next, |was| was.looks);
        CastPieces {
            through: culled,
            laying,
            reached,
            reliefs,
            looks,
        }
    }
}

/// What a sheet tells its shader of itself: its colour, which of the area's terrains it lies
/// over, or which of its liquids when it lies on liquid, and how the surface's texels are read.
#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
struct SheetUniform {
    color: Vec4,
    index: u32,
    on_liquid: u32,
    open_samples: u32,
    fall_most: f32,
    under_sky: u32,
    mirrors_land: u32,
    bends: f32,
}

/// A terrain's sheets as they are bound to draw, each once its material is on the GPU.
#[derive(Component)]
struct SheetBindings(Vec<SheetBinding>);

/// What a sheet tells its shader of itself, the sky's picture it mirrors, its bind group, and
/// once its looks and its material are on the GPU, how it is drawn.
#[derive(Default)]
struct SheetBinding {
    uniform: UniformBuffer<SheetUniform>,
    sky: sky_picture::EverySize,
    sheet: Option<KeptBindGroup>,
    bound: Option<BoundSheet>,
}

impl SheetBinding {
    /// The sheet's bind group and how it is drawn, once it can be.
    fn drawn(&self) -> Option<(&BindGroup, &BoundSheet)> {
        Some((self.sheet.as_ref()?.group(), self.bound.as_ref()?))
    }
}

/// A sheet's material's bind group, how its material is drawn, and whether it is drawn solid
/// over the picture behind it rather than blended.
struct BoundSheet {
    material: BindGroup,
    properties: Arc<MaterialProperties>,
    kind: TypeId,
    through: bool,
}

/// How the sheets are drawn: bevy's mesh pipeline, as a material draws a mesh, with the sheets'
/// bindings where a mesh's would be, and the pipeline of every sheet's material for every view
/// it has been drawn in, by the material's key.
#[derive(Resource)]
struct SheetPipeline {
    material: MaterialPipeline,
    sheets: BindGroupLayoutDescriptor,
    layout: MeshVertexBufferLayoutRef,
    built: HashMap<(MeshPipelineKey, TypeId, ErasedMaterialKey), CachedRenderPipelineId>,
    /// The pipeline of each sheet of each terrain each view draws, this frame.
    drawn: HashMap<(RetainedViewEntity, Entity), Vec<Option<CachedRenderPipelineId>>>,
}

/// A terrain's bind groups: its pieces and clipmap, and its paint once its pictures are on the
/// GPU, with the finish the paint binds.
#[derive(Component, Default)]
struct GroundBindings {
    ground: Option<KeptBindGroup>,
    paint: Option<KeptBindGroup>,
    finish: UniformBuffer<Vec2>,
}

#[derive(Resource)]
struct GroundPipeline {
    mesh: MeshPipeline,
    prepass_moving: BindGroupLayoutDescriptor,
    prepass_still: BindGroupLayoutDescriptor,
    empty: BindGroupLayoutDescriptor,
    ground: BindGroupLayoutDescriptor,
    paint: BindGroupLayoutDescriptor,
    canopy_sampler: Sampler,
    grid: MeshVertexBufferLayoutRef,
    depth: Handle<Shader>,
    depth_clip_control: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum GroundPass {
    Lit,
    Depth,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct GroundKey {
    pass: GroundPass,
    view: MeshPipelineKey,
}

impl SpecializedRenderPipeline for GroundPipeline {
    type Key = GroundKey;

    fn specialize(&self, key: GroundKey) -> RenderPipelineDescriptor {
        match key.pass {
            GroundPass::Lit => self.lit(key.view),
            GroundPass::Depth => self.depth(key.view),
        }
    }
}

impl GroundPipeline {
    /// The mesh pipeline's own, for every shader definition the view's lighting reads, drawing
    /// the ground's shader with its pieces where a mesh's would be bound, and its paint after.
    fn lit(&self, view: MeshPipelineKey) -> RenderPipelineDescriptor {
        let mut descriptor = self
            .mesh
            .specialize(
                view | MeshPipelineKey::from_primitive_topology_and_strip_index(
                    PrimitiveTopology::TriangleList,
                    None,
                ),
                &self.grid,
            )
            .expect("the grid holds the positions the mesh pipeline draws from");
        descriptor.label = Some("ground_lit".into());
        descriptor.layout.truncate(GROUND_GROUP);
        descriptor.layout.push(self.ground.clone());
        descriptor.layout.push(self.paint.clone());
        descriptor.vertex.shader = GROUND_LIT_SHADER;
        if let Some(fragment) = descriptor.fragment.as_mut() {
            fragment.shader = GROUND_LIT_SHADER;
        }
        descriptor
    }

    /// As bevy's prepass draws an opaque mesh: depth always, the normal and motion the view
    /// keeps, depth unclipped toward a directional light.
    fn depth(&self, view: MeshPipelineKey) -> RenderPipelineDescriptor {
        let normal = view.contains(MeshPipelineKey::NORMAL_PREPASS);
        let moving = view.contains(MeshPipelineKey::MOTION_VECTOR_PREPASS);
        let unclipped = view.contains(MeshPipelineKey::UNCLIPPED_DEPTH_ORTHO);
        let emulated = unclipped && !self.depth_clip_control;
        let mut defs: Vec<ShaderDefVal> = vec!["PREPASS_PIPELINE".into()];
        if normal {
            defs.push("NORMAL_PREPASS".into());
        }
        if moving {
            defs.push("MOTION_VECTOR_PREPASS".into());
        }
        if emulated {
            defs.push("UNCLIPPED_DEPTH_ORTHO_EMULATION".into());
        }
        let mut targets = prepass_target_descriptors(normal, moving, false);
        if targets.iter().all(Option::is_none) {
            targets.clear();
        }
        let fragment = (!targets.is_empty() || emulated).then(|| {
            defs.push("PREPASS_FRAGMENT".into());
            FragmentState {
                shader: self.depth.clone(),
                shader_defs: defs.clone(),
                targets,
                ..default()
            }
        });
        RenderPipelineDescriptor {
            label: Some("ground_depth".into()),
            layout: vec![
                if moving {
                    self.prepass_moving.clone()
                } else {
                    self.prepass_still.clone()
                },
                self.empty.clone(),
                self.ground.clone(),
            ],
            vertex: VertexState {
                shader: self.depth.clone(),
                shader_defs: defs,
                buffers: vec![grid_layout()],
                ..default()
            },
            fragment,
            primitive: PrimitiveState {
                topology: PrimitiveTopology::TriangleList,
                cull_mode: Some(Face::Back),
                unclipped_depth: unclipped && self.depth_clip_control,
                ..default()
            },
            depth_stencil: Some(DepthStencilState {
                format: CORE_3D_DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::GreaterEqual),
                stencil: StencilState::default(),
                bias: DepthBiasState::default(),
            }),
            multisample: MultisampleState {
                count: view.msaa_samples(),
                ..default()
            },
            ..default()
        }
    }
}

struct DrawGround<const LIT: bool>;

impl<P: PhaseItem, const LIT: bool> RenderCommand<P> for DrawGround<LIT> {
    type Param = SRes<GroundGrid>;
    type ViewQuery = Read<ExtractedView>;
    type ItemQuery = (Read<GroundBuffers>, Read<GroundBindings>);

    fn render<'w>(
        _: &P,
        view: ROQueryItem<'w, '_, Self::ViewQuery>,
        ground: Option<ROQueryItem<'w, '_, Self::ItemQuery>>,
        grid: SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let grid = grid.into_inner();
        let Some((buffers, bindings)) = ground else {
            return RenderCommandResult::Skip;
        };
        let Some((vertices, indices, count)) = grid.of(buffers.cells) else {
            return RenderCommandResult::Skip;
        };
        let Some(shown) = buffers.views.get(&view.retained_view_entity) else {
            return RenderCommandResult::Skip;
        };
        let Some(ground) = &bindings.ground else {
            return RenderCommandResult::Skip;
        };
        pass.set_bind_group(GROUND_GROUP, ground.group(), &[]);
        if LIT {
            let Some(paint) = &bindings.paint else {
                return RenderCommandResult::Skip;
            };
            pass.set_bind_group(PAINT_GROUP, paint.group(), &[]);
        }
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
        pass.draw_indexed(0..count, 0, shown.clone());
        RenderCommandResult::Success
    }
}

impl GroundGrid {
    /// Makes the grid of `cells` cells a side, unless it is made.
    fn make(&mut self, cells: u32, device: &RenderDevice, queue: &RenderQueue) {
        if cells == 0 || self.0.contains_key(&cells) {
            return;
        }
        let points = cells + 1;
        let mut vertices = RawBufferVec::new(BufferUsages::VERTEX);
        for row in 0..points {
            for column in 0..points {
                vertices.push(Vec3::new(
                    column as f32 / cells as f32,
                    0.0,
                    row as f32 / cells as f32,
                ));
            }
        }
        vertices.write_buffer(device, queue);
        let mut indices = RawBufferVec::new(BufferUsages::INDEX);
        for row in 0..cells {
            for column in 0..cells {
                let at = row * points + column;
                let (east, south) = (at + 1, at + points);
                for index in [at, south, east, east, south, south + 1] {
                    indices.push(index);
                }
            }
        }
        indices.write_buffer(device, queue);
        self.0.insert(cells, (vertices, indices));
    }

    /// The vertices and the indices of the grid of `cells` cells a side, and how many indices.
    fn of(&self, cells: u32) -> Option<(&Buffer, &Buffer, u32)> {
        let (vertices, indices) = self.0.get(&cells)?;
        Some((vertices.buffer()?, indices.buffer()?, indices.len() as u32))
    }
}

fn start(
    mut commands: Commands,
    device: Res<RenderDevice>,
    mesh: Res<MeshPipeline>,
    prepass: Res<PrepassPipeline>,
    mut layouts: ResMut<MeshVertexBufferLayouts>,
    assets: Res<AssetServer>,
    work: Res<Work>,
) {
    let grid = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]]);
    let stages = ShaderStages::VERTEX_FRAGMENT;
    let ground = BindGroupLayoutDescriptor::new(
        "ground_pieces",
        &BindGroupLayoutEntries::with_indices(
            stages,
            (
                (100, uniform_buffer::<TerrainGround>(false)),
                (101, storage_buffer_read_only_sized(false, None)),
                (102, storage_buffer_read_only_sized(false, None)),
                (
                    103,
                    texture_2d_array(TextureSampleType::Float { filterable: false }),
                ),
                (108, texture_2d_array(TextureSampleType::Uint)),
            ),
        ),
    );
    let paint = BindGroupLayoutDescriptor::new(
        "ground_paint",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (
                    100,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
                (101, sampler(SamplerBindingType::Filtering)),
                (
                    102,
                    texture_2d(TextureSampleType::Float { filterable: false }),
                ),
                (
                    103,
                    texture_2d(TextureSampleType::Float { filterable: false }),
                ),
                (104, uniform_buffer::<Vec2>(false)),
                (
                    105,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
                (
                    106,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
                (107, sampler(SamplerBindingType::Filtering)),
                (
                    108,
                    texture_2d(TextureSampleType::Float { filterable: false }),
                ),
            ),
        ),
    );
    let sheets = BindGroupLayoutDescriptor::new(
        "ground_sheet",
        &BindGroupLayoutEntries::with_indices(
            stages,
            (
                (100, uniform_buffer::<TerrainGround>(false)),
                (101, storage_buffer_read_only_sized(false, None)),
                (102, storage_buffer_read_only_sized(false, None)),
                (
                    103,
                    texture_2d_array(TextureSampleType::Float { filterable: false }),
                ),
                (108, texture_2d_array(TextureSampleType::Uint)),
                (110, uniform_buffer::<SheetUniform>(false)),
                (
                    111,
                    texture_2d(TextureSampleType::Float { filterable: false }),
                ),
                (
                    112,
                    texture_2d(TextureSampleType::Float { filterable: false }),
                ),
                (
                    113,
                    texture_2d(TextureSampleType::Float { filterable: true }),
                ),
                (114, sampler(SamplerBindingType::Filtering)),
            ),
        ),
    );
    let sheet_mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]])
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32; 3]])
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32; 2]])
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, vec![[0.0f32; 2]])
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.0f32; 4]]);
    commands.insert_resource(SheetPipeline {
        material: MaterialPipeline {
            mesh_pipeline: mesh.clone(),
        },
        sheets,
        layout: sheet_mesh.get_mesh_vertex_buffer_layout(&mut layouts),
        built: HashMap::default(),
        drawn: HashMap::default(),
    });
    commands.insert_resource(GroundPipeline {
        mesh: mesh.clone(),
        prepass_moving: prepass.view_layout_motion_vectors.clone(),
        prepass_still: prepass.view_layout_no_motion_vectors.clone(),
        empty: prepass.empty_layout.clone(),
        ground,
        paint,
        // A level's canopy lies in its layers modulo their side, as its samples do.
        canopy_sampler: device.create_sampler(&SamplerDescriptor {
            label: Some("ground canopy"),
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..default()
        }),
        grid: grid.get_mesh_vertex_buffer_layout(&mut layouts),
        depth: crate::embedded_asset_handle!(work, assets.as_ref(), "terrain_depth.wesl"),
        depth_clip_control: prepass.depth_clip_control_supported,
    });
    commands.init_resource::<GroundGrid>();
}

/// The grid's vertices as the depth pipelines read them: a position each.
fn grid_layout() -> VertexBufferLayout {
    VertexBufferLayout {
        array_stride: size_of::<Vec3>() as u64,
        step_mode: VertexStepMode::Vertex,
        attributes: vec![VertexAttribute {
            format: VertexFormat::Float32x3,
            offset: 0,
            shader_location: 0,
        }],
    }
}

/// Lays each terrain's levels and pieces on the GPU as they change, and tells the lowest ground
/// each sun's view holds, before the props' casters are bounded by it.
#[allow(clippy::too_many_arguments)]
fn lay_grounds(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    video: Res<VideoPreferences>,
    origin: Res<RenderOrigin>,
    mut grid: ResMut<GroundGrid>,
    mut floors: ResMut<cull::LitFloors>,
    mut grounds: Query<(Entity, &ExtractedGround, Option<&mut GroundBuffers>)>,
    lights: Query<(
        &ExtractedView,
        &Frustum,
        Option<&RenderLayers>,
        &LightEntity,
    )>,
) {
    floors.clear();
    for (entity, ground, buffers) in &mut grounds {
        let mut fresh = None;
        let buffers = match buffers {
            Some(buffers) => buffers.into_inner(),
            None => fresh.insert(GroundBuffers::new()),
        };
        buffers.lay(
            &ground.shown,
            origin.at(),
            video.view_distance,
            &device,
            &queue,
        );
        grid.make(buffers.cells, &device, &queue);
        for (view, frustum, layers, light) in &lights {
            if !matches!(light, LightEntity::Directional { .. })
                || !layers.unwrap_or_default().intersects(&ground.layers)
            {
                continue;
            }
            let lit = cull::lit_frustum(&cull::clip_from_world_of(view), frustum);
            let held = (buffers.laid.iter())
                .filter(|piece| lit.intersects_obb(&piece.bounds, &Affine3A::IDENTITY, true, true))
                .map(|piece| piece.bounds.min().y)
                .reduce(f32::min);
            if let Some(floor) = held {
                floors.hold(view.retained_view_entity, floor);
            }
        }
        if let Some(fresh) = fresh {
            commands.entity(entity).insert(fresh);
        }
    }
}

/// The views of the cameras, and those of the lights whose shadows any of them sees.
type SeeingViews<'w, 's> = Query<
    'w,
    's,
    (
        &'static ExtractedView,
        &'static Frustum,
        Option<&'static RenderLayers>,
        Option<&'static LightEntity>,
    ),
    Without<UnseenFace>,
>;

/// Tells the pieces each view draws: those whose bounds lie in its frustum, of the terrains its
/// layers show.
fn prepare_grounds(
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    counts: Option<Res<DrawnViews>>,
    lights: cull::ShadowLights,
    mut grounds: Query<(&ExtractedGround, &mut GroundBuffers), With<GpuClipmap>>,
    views: SeeingViews,
) {
    for (ground, buffers) in &mut grounds {
        let buffers = buffers.into_inner();
        buffers.views.clear();
        buffers.sheet_views.clear();
        buffers.pieces.clear();
        let piece_triangles = u64::from(buffers.cells).pow(2) * 2;
        let mut cast = HashSet::new();
        for (view, frustum, layers, of_light) in &views {
            if !layers.unwrap_or_default().intersects(&ground.layers) {
                continue;
            }
            let light = of_light.is_some();
            let casting = match of_light {
                Some(of_light) => {
                    let lowest = Meters(f64::from(buffers.lowest));
                    let cameras = (views.iter()).map(|(camera, seen, ..)| (camera, seen));
                    let Some(cast) = lights.cast_by(view, of_light, lowest, cameras) else {
                        continue;
                    };
                    Some(cull::CullView::casting(view, frustum, &cast))
                }
                None => None,
            };
            let seen: Vec<&LaidPiece> = match casting {
                Some((culled, lit)) => {
                    cast.insert(view.retained_view_entity);
                    let (laid, laying) = (&buffers.laid, buffers.laying);
                    let held = buffers.cast.remove(&view.retained_view_entity);
                    let pieces = match held {
                        Some(held) if held.through == culled && held.laying == laying => held,
                        was => CastPieces::found(laid, laying, (culled, &lit), was),
                    };
                    let seen = pieces.reached.iter().map(|&at| &laid[at]).collect();
                    buffers.cast.insert(view.retained_view_entity, pieces);
                    seen
                }
                None => (buffers.laid.iter())
                    .filter(|piece| {
                        frustum.intersects_obb(&piece.bounds, &Affine3A::IDENTITY, true, false)
                    })
                    .collect(),
            };
            let first = buffers.pieces.len() as u32;
            for piece in &seen {
                buffers.pieces.extend(piece.parts.iter().copied());
            }
            let past = buffers.pieces.len() as u32;
            if past > first {
                buffers.views.insert(view.retained_view_entity, first..past);
            }
            if let Some(counts) = &counts {
                counts.count(
                    ViewsOf::of(light),
                    "ground pieces",
                    DrawnCount {
                        draws: u32::from(past > first),
                        triangles: seen.iter().map(|piece| piece.triangles).sum(),
                        tested: buffers.laid.len() as u32,
                        drawn: past - first,
                    },
                );
            }
            if light || ground.sheets.is_empty() {
                continue;
            }
            let mut sheets = Vec::with_capacity(ground.sheets.len());
            let (mut tested, mut triangles) = (0, 0);
            for sheet in ground.sheets.iter() {
                let first = buffers.pieces.len() as u32;
                let under = seen.iter().filter(|piece| match sheet.over {
                    SheetOver::Terrain(terrain) => piece.terrains.contains(terrain),
                    SheetOver::Liquid { liquid, .. } => piece.liquids.contains(liquid),
                });
                for piece in under {
                    buffers.pieces.extend(piece.parts.iter().copied());
                    triangles += piece.triangles;
                }
                tested += seen.len() as u32;
                sheets.push(first..buffers.pieces.len() as u32);
            }
            if let Some(counts) = &counts {
                let pieces: u32 = sheets.iter().map(|sheet| sheet.end - sheet.start).sum();
                counts.count(
                    ViewsOf::Cameras,
                    "ground sheets",
                    DrawnCount {
                        draws: sheets.iter().filter(|sheet| !sheet.is_empty()).count() as u32,
                        triangles: triangles.min(u64::from(pieces) * piece_triangles),
                        tested,
                        drawn: pieces,
                    },
                );
            }
            buffers
                .sheet_views
                .insert(view.retained_view_entity, sheets);
        }
        buffers.cast.retain(|view, _| cast.contains(view));
        if buffers.pieces.is_empty() {
            buffers.pieces.push(GroundPiece::default());
        }
        if buffers.pieces.buffer().is_none() || *buffers.pieces.values() != buffers.pieces_written {
            buffers.pieces.write_buffer(&device, &queue);
            buffers.pieces_written.clone_from(buffers.pieces.values());
        }
    }
}

/// A level's samples as the shaders count them: from the level's sample at or before the
/// anchor, a whole number of the finest samples near the views' origin.
struct FromAnchor {
    level: u8,
    anchor: (i64, i64),
    at: (i64, i64),
}

impl FromAnchor {
    fn of(level: u8, anchor: (i64, i64)) -> FromAnchor {
        FromAnchor {
            level,
            anchor,
            at: (anchor.0 >> level, anchor.1 >> level),
        }
    }

    /// The level's `sample`, counted from the anchor's: the nearest a shader's number holds
    /// for a sample farther off than any it draws.
    fn sample(&self, sample: (i64, i64)) -> [i32; 2] {
        let near = |sample: i64, at: i64| {
            (sample - at).clamp(i64::from(i32::MIN / 2), i64::from(i32::MAX / 2)) as i32
        };
        [near(sample.0, self.at.0), near(sample.1, self.at.1)]
    }

    /// Where the anchor's sample lies among every `side` of the level's.
    fn wrap(&self, side: u32) -> UVec2 {
        UVec2::new(
            self.at.0.rem_euclid(i64::from(side)) as u32,
            self.at.1.rem_euclid(i64::from(side)) as u32,
        )
    }

    /// How many of the finest samples the anchor lies past the level's sample at or before it.
    fn rest(&self) -> Vec2 {
        Vec2::new(
            (self.anchor.0 - (self.at.0 << self.level)) as f32,
            (self.anchor.1 - (self.at.1 << self.level)) as f32,
        )
    }
}

impl GroundBuffers {
    fn new() -> GroundBuffers {
        GroundBuffers {
            laid_for: None,
            laid: Vec::new(),
            laying: Stamp::next(),
            cells: 0,
            lowest: 0.0,
            levels: StorageBuffer::default(),
            pieces: RawBufferVec::new(BufferUsages::STORAGE),
            pieces_written: Vec::new(),
            ground: UniformBuffer::default(),
            views: HashMap::default(),
            cast: HashMap::default(),
            sheet_views: HashMap::default(),
        }
    }

    /// Lays the levels `shown` and their pieces as the shaders read them, placed from `origin`,
    /// for a view `distance` far, unless they are laid so already.
    fn lay(
        &mut self,
        shown: &Arc<ClipmapShown>,
        origin: Pos<Meters>,
        distance: ViewDistance,
        device: &RenderDevice,
        queue: &RenderQueue,
    ) {
        if (self.laid_for.as_ref()).is_some_and(|(laid, at, far)| {
            Arc::ptr_eq(laid, shown) && *at == origin && *far == distance
        }) {
            return;
        }
        self.laid_for = Some((shown.clone(), origin, distance));
        self.laid.clear();
        self.laying = Stamp::next();
        let Some(layout) = shown.layout else {
            return;
        };
        let per_metre = f64::from(SAMPLES_PER_METER);
        let anchor = (
            ((origin.x - GROUND_ORIGIN.x) * per_metre).round() as i64,
            ((origin.y - GROUND_ORIGIN.y) * per_metre).round() as i64,
        );
        let piece = i64::from(layout.piece());
        self.cells = layout.piece();
        let mut levels = vec![GroundLevel::default(); usize::from(layout.levels)];
        for (index, level) in shown.levels.iter().enumerate() {
            let from = FromAnchor::of(level.level, anchor);
            let last = layout.last(level.level);
            let held = level.held;
            levels[usize::from(level.level)] = GroundLevel {
                morph_low: from.sample(level.morphs.low).into(),
                morph_high: from.sample(level.morphs.high).into(),
                read_low: from.sample((held.low.0.max(0), held.low.1.max(0))).into(),
                read_high: from
                    .sample(((held.high.0 - 1).min(last.0), (held.high.1 - 1).min(last.1)))
                    .into(),
                wrap: from.wrap(layout.side),
                tile: from.wrap(TILE_PIXELS),
                rest: from.rest(),
                scale: (1u64 << level.level) as f32,
                spacing: ClipmapLayout::spacing(level.level).0 as f32,
                morph: if index + 1 < shown.levels.len() {
                    piece as f32
                } else {
                    0.0
                },
            };
            // What the level under this one draws, in this level's samples: a last sample
            // of its own that lies between two of these ends this level's ground with it.
            let under = index.checked_sub(1).map(|under| {
                let drawn = shown.levels[under].drawn;
                SampleRect {
                    low: (drawn.low.0.div_euclid(2), drawn.low.1.div_euclid(2)),
                    high: (
                        (drawn.high.0 + 1).div_euclid(2),
                        (drawn.high.1 + 1).div_euclid(2),
                    ),
                }
            });
            let spacing = ClipmapLayout::spacing(level.level).0;
            let place = |sample: i64, ground: f64, origin: f64| {
                (ground + sample as f64 * spacing - origin) as f32
            };
            for (at, &told) in level.pieces.iter() {
                let first = (at.0 * piece, at.1 * piece);
                let whole = SampleRect {
                    low: first,
                    high: (first.0 + piece, first.1 + piece),
                };
                let Some(drawn) = whole.meet(level.drawn) else {
                    continue;
                };
                let parts = under.map_or_else(|| vec![drawn], |under| drawn.less(under));
                let Some(spans) = parts.iter().copied().reduce(|all, part| SampleRect {
                    low: (all.low.0.min(part.low.0), all.low.1.min(part.low.1)),
                    high: (all.high.0.max(part.high.0), all.high.1.max(part.high.1)),
                }) else {
                    continue;
                };
                self.laid.push(LaidPiece {
                    bounds: Aabb::from_min_max(
                        Vec3::new(
                            place(spans.low.0, GROUND_ORIGIN.x, origin.x),
                            told.low,
                            place(spans.low.1, GROUND_ORIGIN.y, origin.y),
                        ),
                        Vec3::new(
                            place(spans.high.0, GROUND_ORIGIN.x, origin.x),
                            told.high,
                            place(spans.high.1, GROUND_ORIGIN.y, origin.y),
                        ),
                    ),
                    triangles: (parts.iter())
                        .map(|part| (part.columns() * part.rows() * 2) as u64)
                        .sum(),
                    parts: parts
                        .iter()
                        .map(|part| GroundPiece {
                            first: from.sample(first),
                            low: from.sample(part.low),
                            high: from.sample(part.high),
                            level: u32::from(level.level),
                            rounds_out: 0,
                        })
                        .collect(),
                    terrains: told.terrains,
                    liquids: told.liquids,
                    relief: Arc::new(Relief {
                        level: level.level,
                        read: told.read,
                        morphs_onto: told.morphs_onto,
                        morphs: (told.morphs_onto.iter().any(Option::is_some))
                            .then_some(level.morphs),
                        parts,
                    }),
                });
            }
        }
        self.lowest = (self.laid.iter())
            .map(|piece| piece.bounds.min().y)
            .fold(f32::MAX, f32::min);
        kept::hold_storage(&mut self.levels, levels, device, queue);
        let (horizon_start, horizon) = horizon_band(distance.horizon());
        kept::hold_uniform(
            &mut self.ground,
            TerrainGround {
                anchor: Vec2::new(
                    (GROUND_ORIGIN.x + anchor.0 as f64 / per_metre - origin.x) as f32,
                    (GROUND_ORIGIN.y + anchor.1 as f64 / per_metre - origin.y) as f32,
                ),
                grid_cells: layout.piece(),
                side: layout.side,
                canopy_extent_max: CANOPY_EXTENT_MAX.0 as f32,
                canopy_side_max: CANOPY_SIDE_MAX,
                grain_pixels: GRAIN_PIXELS,
                node_props: distance.most_props_a_node() as f32,
                split_share: SPLIT_SHARE as f32,
                horizon_start,
                horizon,
                shore_reach: SHORE_REACH.0 as f32,
                shore_back: SHORE_BACK.0 as f32,
            },
            device,
            queue,
        );
    }
}

/// Binds each terrain's pieces, clipmap and paint for its draws.
#[allow(clippy::too_many_arguments)]
fn bind_grounds(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    pipeline: Option<Res<GroundPipeline>>,
    images: Res<RenderAssets<GpuImage>>,
    mut grounds: Query<(
        Entity,
        &ExtractedGround,
        &GpuClipmap,
        &GroundBuffers,
        Option<&mut GroundBindings>,
    )>,
) {
    let Some(pipeline) = pipeline else {
        return;
    };
    for (entity, ground, clipmap, buffers, kept) in &mut grounds {
        let (Some(uniform), Some(pieces), Some(levels)) = (
            buffers.ground.binding(),
            buffers.pieces.buffer(),
            buffers.levels.binding(),
        ) else {
            continue;
        };
        let mut made = None;
        let bindings = match kept {
            Some(kept) => kept.into_inner(),
            None => made.insert(GroundBindings::default()),
        };
        bindings.ground = Some(KeptBindGroup::kept_or_made(
            bindings.ground.take(),
            &device,
            "ground_pieces",
            &cache.get_bind_group_layout(&pipeline.ground),
            &BindGroupEntries::with_indices((
                (100, uniform),
                (101, pieces.as_entire_binding()),
                (102, levels),
                (103, clipmap.view(ClipmapTexture::Heights)),
                (108, clipmap.view(ClipmapTexture::Surface)),
            )),
        ));
        let paint = &ground.paint;
        kept::hold_uniform(
            &mut bindings.finish,
            Vec2::new(paint.roughness, paint.reflectance),
            &device,
            &queue,
        );
        bindings.paint = match (
            images.get(&paint.pictures),
            images.get(&paint.board),
            images.get(&paint.layers),
            images.get(&paint.liquids),
            bindings.finish.binding(),
        ) {
            (Some(pictures), Some(board), Some(layers), Some(liquids), Some(finish)) => {
                Some(KeptBindGroup::kept_or_made(
                    bindings.paint.take(),
                    &device,
                    "ground_paint",
                    &cache.get_bind_group_layout(&pipeline.paint),
                    &BindGroupEntries::with_indices((
                        (100, &pictures.texture_view),
                        (101, &pictures.sampler),
                        (102, &board.texture_view),
                        (103, &layers.texture_view),
                        (104, finish),
                        (105, clipmap.view(ClipmapTexture::Canopy)),
                        (106, clipmap.view(ClipmapTexture::CanopyProps)),
                        (107, &pipeline.canopy_sampler),
                        (108, &liquids.texture_view),
                    )),
                ))
            }
            _ => None,
        };
        if let Some(made) = made {
            commands.entity(entity).insert(made);
        }
    }
}

/// The terrains each view of a phase was queued with, by the pipeline each was queued on.
#[derive(Default)]
struct Queued(HashMap<RetainedViewEntity, HashMap<MainEntity, CachedRenderPipelineId>>);

impl Queued {
    /// Queues every one of `grounds` into `phase` on `pipeline`, taking out first what was
    /// queued on another pipeline or is gone.
    fn queue<P: BinnedPhaseItem>(
        &mut self,
        phase: &mut BinnedRenderPhase<P>,
        view: RetainedViewEntity,
        pipeline: CachedRenderPipelineId,
        grounds: &[(Entity, MainEntity)],
        keys: impl Fn() -> (P::BatchSetKey, P::BinKey),
    ) {
        let queued = self.0.entry(view).or_default();
        queued.retain(|main, was| {
            let kept = *was == pipeline && grounds.iter().any(|(_, ground)| ground == main);
            if !kept {
                phase.remove(*main);
            }
            kept
        });
        for &(entity, main) in grounds {
            queued.insert(main, pipeline);
            let (batch_set, bin) = keys();
            phase.add(
                batch_set,
                bin,
                (entity, main),
                InputUniformIndex::default(),
                BinnedRenderPhaseType::NonMesh,
            );
        }
    }
}

type Grounds<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static MainEntity,
        &'static GroundBuffers,
        &'static GpuClipmap,
        Option<&'static GroundBindings>,
    ),
>;

/// Each terrain `view` draws pieces of, by its entity in the render world and in the main
/// world.
fn shown_in(grounds: &Grounds, view: &ExtractedView) -> Vec<(Entity, MainEntity)> {
    grounds
        .iter()
        .filter(|(_, _, buffers, ..)| buffers.views.contains_key(&view.retained_view_entity))
        .map(|(entity, &main, ..)| (entity, main))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn queue_lit(
    cache: Res<PipelineCache>,
    pipeline: Option<Res<GroundPipeline>>,
    mut pipelines: ResMut<SpecializedRenderPipelines<GroundPipeline>>,
    draws: Res<DrawFunctions<Opaque3d>>,
    mut phases: ResMut<ViewBinnedRenderPhases<Opaque3d>>,
    keys: Res<ViewKeyCache>,
    views: Query<&ExtractedView>,
    grounds: Grounds,
    mut queued: Local<Queued>,
) {
    let Some(pipeline) = pipeline else {
        return;
    };
    let draw_function = draws.read().id::<DrawLitGround>();
    for view in &views {
        let (Some(phase), Some(&key)) = (
            phases.get_mut(&view.retained_view_entity),
            keys.get(&view.retained_view_entity),
        ) else {
            continue;
        };
        let id = pipelines.specialize(
            &cache,
            &pipeline,
            GroundKey {
                pass: GroundPass::Lit,
                view: key,
            },
        );
        let shown = shown_in(&grounds, view);
        queued.queue(phase, view.retained_view_entity, id, &shown, || {
            (
                Opaque3dBatchSetKey {
                    pipeline: id,
                    draw_function,
                    material_bind_group_index: None,
                    lightmap_slab: None,
                    slabs: MeshSlabs::default(),
                },
                Opaque3dBinKey {
                    asset_id: AssetId::<Mesh>::default().untyped(),
                },
            )
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn queue_prepass(
    cache: Res<PipelineCache>,
    pipeline: Option<Res<GroundPipeline>>,
    mut pipelines: ResMut<SpecializedRenderPipelines<GroundPipeline>>,
    draws: Res<DrawFunctions<Opaque3dPrepass>>,
    mut phases: ResMut<ViewBinnedRenderPhases<Opaque3dPrepass>>,
    keys: Res<ViewKeyPrepassCache>,
    views: Query<&ExtractedView>,
    grounds: Grounds,
    mut queued: Local<Queued>,
) {
    let Some(pipeline) = pipeline else {
        return;
    };
    let draw_function = draws.read().id::<DrawGroundDepth>();
    for view in &views {
        let (Some(phase), Some(&key)) = (
            phases.get_mut(&view.retained_view_entity),
            keys.get(&view.retained_view_entity),
        ) else {
            continue;
        };
        let id = pipelines.specialize(
            &cache,
            &pipeline,
            GroundKey {
                pass: GroundPass::Depth,
                view: key,
            },
        );
        let shown = shown_in(&grounds, view);
        queued.queue(phase, view.retained_view_entity, id, &shown, || {
            (
                OpaqueNoLightmap3dBatchSetKey {
                    pipeline: id,
                    draw_function,
                    material_bind_group_index: None,
                    slabs: MeshSlabs::default(),
                },
                OpaqueNoLightmap3dBinKey {
                    asset_id: AssetId::<Mesh>::default().untyped(),
                },
            )
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn queue_shadows(
    cache: Res<PipelineCache>,
    pipeline: Option<Res<GroundPipeline>>,
    mut pipelines: ResMut<SpecializedRenderPipelines<GroundPipeline>>,
    draws: Res<DrawFunctions<Shadow>>,
    mut phases: ResMut<ViewBinnedRenderPhases<Shadow>>,
    keys: Res<LightKeyCache>,
    views: Query<&ExtractedView, With<LightEntity>>,
    grounds: Grounds,
    mut still: ResMut<StillCasters>,
    mut queued: Local<Queued>,
) {
    let Some(pipeline) = pipeline else {
        return;
    };
    let draw_function = draws.read().id::<DrawGroundDepth>();
    for view in &views {
        let (Some(phase), Some(&key)) = (
            phases.get_mut(&view.retained_view_entity),
            keys.get(&view.retained_view_entity),
        ) else {
            continue;
        };
        let id = pipelines.specialize(
            &cache,
            &pipeline,
            GroundKey {
                pass: GroundPass::Depth,
                view: key,
            },
        );
        let shown = shown_in(&grounds, view);
        let drawn = cache.get_render_pipeline(id).is_some();
        for (_, &main, buffers, _, bindings) in &grounds {
            if let Some(cast) = buffers.cast.get(&view.retained_view_entity)
                && drawn
                && bindings.is_some_and(|bindings| bindings.ground.is_some())
            {
                still.tell(view.retained_view_entity, main, [Look::Of(cast.looks)]);
            }
        }
        queued.queue(phase, view.retained_view_entity, id, &shown, || {
            (
                ShadowBatchSetKey {
                    pipeline: id,
                    draw_function,
                    material_bind_group_index: None,
                    slabs: MeshSlabs::default(),
                },
                ShadowBinKey {
                    asset_id: AssetId::<Mesh>::default().untyped(),
                },
            )
        });
    }
}

/// Binds each terrain's sheets for their draws: the ground's pieces and clipmap with what each
/// sheet tells its shader of itself, the terrains' and the liquids' looks, the sky's picture a
/// sheet on liquid mirrors, and its material once that is on the GPU.
#[allow(clippy::too_many_arguments)]
fn bind_sheets(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    pipeline: Option<Res<SheetPipeline>>,
    materials: Res<ErasedRenderAssets<PreparedMaterial>>,
    allocators: Res<MaterialBindGroupAllocators>,
    images: Res<RenderAssets<GpuImage>>,
    fallback: Res<FallbackImage>,
    video: Res<VideoPreferences>,
    mut grounds: Query<(
        Entity,
        &ExtractedGround,
        &GpuClipmap,
        &GroundBuffers,
        Option<&mut SheetBindings>,
    )>,
) {
    let Some(pipeline) = pipeline else {
        return;
    };
    let layout = cache.get_bind_group_layout(&pipeline.sheets);
    for (entity, ground, clipmap, buffers, kept) in &mut grounds {
        let (Some(terrain), Some(pieces), Some(levels)) = (
            buffers.ground.binding(),
            buffers.pieces.buffer(),
            buffers.levels.binding(),
        ) else {
            continue;
        };
        let looks = (
            images.get(&ground.paint.layers),
            images.get(&ground.paint.liquids),
        );
        let mut made = None;
        let bindings = match kept {
            Some(kept) => kept.into_inner(),
            None => made.insert(SheetBindings(Vec::new())),
        };
        bindings
            .0
            .resize_with(ground.sheets.len(), SheetBinding::default);
        for (sheet, binding) in ground.sheets.iter().zip(&mut bindings.0) {
            let uniform = SheetUniform {
                color: sheet.color.to_vec4(),
                index: u32::from(sheet.over.index()),
                on_liquid: u32::from(sheet.over.is_liquid()),
                open_samples: (OPEN_REACH.0 * f64::from(SAMPLES_PER_METER)) as u32,
                fall_most: SURFACE_FALL_MOST,
                under_sky: u32::from(matches!(sheet.over, SheetOver::Liquid { sky: Some(_), .. })),
                mirrors_land: u32::from(video.liquid_mirrors == LiquidMirrors::LandAndSky),
                bends: f32::from(u8::from(video.liquid_bends)),
            };
            kept::hold_uniform(&mut binding.uniform, uniform, &device, &queue);
            binding.bound = None;
            let (Some(layers), Some(liquids), Some(uniform)) =
                (looks.0, looks.1, binding.uniform.binding())
            else {
                continue;
            };
            let sky = match &sheet.over {
                SheetOver::Liquid { sky: Some(sky), .. } => images.get(sky),
                _ => None,
            };
            let (sky_view, sky_sampler) = match sky {
                Some(picture) => (binding.sky.of(picture), &picture.sampler),
                None => (&fallback.d2.texture_view, &fallback.d2.sampler),
            };
            binding.sheet = Some(KeptBindGroup::kept_or_made(
                binding.sheet.take(),
                &device,
                "ground_sheet",
                &layout,
                &BindGroupEntries::with_indices((
                    (100, terrain.clone()),
                    (101, pieces.as_entire_binding()),
                    (102, levels.clone()),
                    (103, clipmap.view(ClipmapTexture::Heights)),
                    (108, clipmap.view(ClipmapTexture::Surface)),
                    (110, uniform),
                    (111, &layers.texture_view),
                    (112, &liquids.texture_view),
                    (113, sky_view),
                    (114, sky_sampler),
                )),
            ));
            let kind = sheet.material.type_id();
            binding.bound = materials.get(sheet.material.id()).and_then(|prepared| {
                Some(BoundSheet {
                    material: allocators
                        .get(&kind)?
                        .get(prepared.binding.group)?
                        .bind_group()?
                        .clone(),
                    properties: prepared.properties.clone(),
                    kind,
                    through: sheet.over.is_liquid(),
                })
            });
        }
        if let Some(made) = made {
            commands.entity(entity).insert(made);
        }
    }
}

/// Queues each terrain's sheets into the passes of every view that shows any of them, each on
/// its material's pipeline for the view: those blended into the transparent pass, where a sheet
/// lies under whatever blended stands on it, so they are drawn before everything else the pass
/// blends; and the liquids into the pass that draws over a copy of everything solid, after
/// everything else in it, so whatever keeps the liquid out has written its depth by then.
#[allow(clippy::too_many_arguments)]
fn queue_sheets(
    cache: Res<PipelineCache>,
    pipeline: Option<ResMut<SheetPipeline>>,
    blended_draws: Res<DrawFunctions<Transparent3d>>,
    through_draws: Res<DrawFunctions<Transmissive3d>>,
    mut blended: ResMut<ViewSortedRenderPhases<Transparent3d>>,
    mut through: ResMut<ViewSortedRenderPhases<Transmissive3d>>,
    keys: Res<ViewKeyCache>,
    views: Query<&ExtractedView>,
    grounds: Query<(Entity, &MainEntity, &GroundBuffers, &SheetBindings)>,
) {
    let Some(mut pipeline) = pipeline else {
        return;
    };
    let pipeline = &mut *pipeline;
    pipeline.drawn.clear();
    let draw_blended = blended_draws.read().id::<DrawGroundSheets<false>>();
    let draw_through = through_draws.read().id::<DrawGroundSheets<true>>();
    let [first_of_all, last_of_all] =
        [f32::NEG_INFINITY, f32::INFINITY].map(|depth_bias| TransparentSortingInfo3d::Sorted {
            mesh_center: Vec3::ZERO,
            depth_bias,
        });
    for view in &views {
        let Some(&key) = keys.get(&view.retained_view_entity) else {
            continue;
        };
        for (entity, &main, buffers, bindings) in &grounds {
            let Some(ranges) = buffers.sheet_views.get(&view.retained_view_entity) else {
                continue;
            };
            let ids: Vec<Option<CachedRenderPipelineId>> = bindings
                .0
                .iter()
                .zip(ranges)
                .map(|(binding, range)| {
                    let (_, bound) = binding.drawn().filter(|_| !range.is_empty())?;
                    pipeline.specialize(&cache, key, bound)
                })
                .collect();
            let first = |through: bool| {
                bindings.0.iter().zip(&ids).find_map(|(binding, id)| {
                    id.filter(|_| {
                        binding
                            .drawn()
                            .is_some_and(|(_, sheet)| sheet.through == through)
                    })
                })
            };
            if let (Some(id), Some(phase)) =
                (first(false), blended.get_mut(&view.retained_view_entity))
            {
                phase.add_transient(Transparent3d {
                    sorting_info: first_of_all,
                    distance: 0.0,
                    pipeline: id,
                    entity: (entity, main),
                    draw_function: draw_blended,
                    batch_range: 0..1,
                    extra_index: PhaseItemExtraIndex::None,
                    indexed: true,
                });
            }
            if let (Some(id), Some(phase)) =
                (first(true), through.get_mut(&view.retained_view_entity))
            {
                phase.add_transient(Transmissive3d {
                    sorting_info: last_of_all,
                    distance: 0.0,
                    pipeline: id,
                    entity: (entity, main),
                    draw_function: draw_through,
                    batch_range: 0..1,
                    extra_index: PhaseItemExtraIndex::None,
                    indexed: true,
                });
            }
            pipeline
                .drawn
                .insert((view.retained_view_entity, entity), ids);
        }
    }
}

impl SheetPipeline {
    /// The pipeline drawing the sheet `bound` in a view of `view`'s key, queued the first time
    /// it is asked for.
    fn specialize(
        &mut self,
        cache: &PipelineCache,
        view: MeshPipelineKey,
        bound: &BoundSheet,
    ) -> Option<CachedRenderPipelineId> {
        let key = (view, bound.kind, bound.properties.material_key.clone());
        if let Some(&id) = self.built.get(&key) {
            return Some(id);
        }
        let descriptor = self.descriptor(view, &bound.properties, bound.kind)?;
        let id = cache.queue_render_pipeline(descriptor);
        self.built.insert(key, id);
        Some(id)
    }

    /// The pipeline bevy would draw a mesh with positions, normals, both uvs and colours of the
    /// material in, its shader drawing a sheet instead: from the shared grid, with the sheet's
    /// bindings where the mesh's would be.
    fn descriptor(
        &self,
        view: MeshPipelineKey,
        properties: &MaterialProperties,
        kind: TypeId,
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
        let mut defs = vec![group, "SHEET_PIECE".into()];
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
                type_id: kind,
            };
            specialize(&self.material, &mut descriptor, &self.layout, key).ok()?;
        }
        descriptor.label = Some("ground_sheet".into());
        descriptor.layout[GROUND_GROUP] = self.sheets.clone();
        descriptor.vertex.buffers = vec![grid_layout()];
        descriptor.vertex.shader_defs.extend(defs.iter().cloned());
        descriptor.fragment.as_mut()?.shader_defs.extend(defs);
        Some(descriptor)
    }
}

/// Draws a terrain's sheets of a pass over the pieces the view draws each on, each on its
/// material's pipeline with its own bindings and its material's.
struct DrawSheets<const THROUGH: bool>;

impl<P: PhaseItem, const THROUGH: bool> RenderCommand<P> for DrawSheets<THROUGH> {
    type Param = (
        SRes<GroundGrid>,
        SRes<SheetPipeline>,
        SRes<PipelineCache>,
        SRes<RenderProgress>,
    );
    type ViewQuery = Read<ExtractedView>;
    type ItemQuery = (Read<GroundBuffers>, Read<SheetBindings>);

    fn render<'w>(
        item: &P,
        view: ROQueryItem<'w, '_, Self::ViewQuery>,
        sheets: Option<ROQueryItem<'w, '_, Self::ItemQuery>>,
        (grid, pipeline, cache, progress): SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let (grid, pipeline, cache, progress) = (
            grid.into_inner(),
            pipeline.into_inner(),
            cache.into_inner(),
            progress.into_inner(),
        );
        let Some((buffers, bindings)) = sheets else {
            return RenderCommandResult::Skip;
        };
        let Some((vertices, indices, count)) = grid.of(buffers.cells) else {
            return RenderCommandResult::Skip;
        };
        let view = view.retained_view_entity;
        let (Some(ranges), Some(ids)) = (
            buffers.sheet_views.get(&view),
            pipeline.drawn.get(&(view, item.entity())),
        ) else {
            return RenderCommandResult::Skip;
        };
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
        for ((binding, range), id) in bindings.0.iter().zip(ranges).zip(ids) {
            let (Some((sheet, bound)), Some(id)) = (binding.drawn(), id) else {
                continue;
            };
            if bound.through != THROUGH {
                continue;
            }
            let Some(drawn) = cache.get_render_pipeline(*id) else {
                progress.awaiting(cache.get_render_pipeline_state(*id));
                continue;
            };
            pass.set_render_pipeline(drawn);
            pass.set_bind_group(GROUND_GROUP, sheet, &[]);
            pass.set_bind_group(PAINT_GROUP, &bound.material, &[]);
            pass.draw_indexed(0..count, 0, range.clone());
        }
        RenderCommandResult::Success
    }
}
