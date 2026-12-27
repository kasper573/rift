//! The props the arenas hold, drawn as the culling kernel left them: in every view's alpha-masked
//! pass, its prepass and its lights' shadow maps, and for the view the frame clears round its
//! subject, the veil of what clears blended over its transparent pass. Each part of a prop is drawn in its own material,
//! a world material or a cover's for the copies a cover strews, on that material's own pipeline,
//! built from bevy's material pipeline pieces as a mesh of the model slab's vertices would be, its
//! vertex stage reading the instance its command draws in place of a mesh's transform. A part
//! drawn by a shader of the game's draws through the shader's own instanced stage. A view draws
//! each part's levels in one indirect multi-draw, then the props' impostors from the atlas and
//! the boxes standing in for what the GPU lacks, each in one more. A model's impostor is baked
//! by the same pipelines, each part's shaders drawing the atlas's cells as instances. And for a
//! view that singles instances out ([`SingledProps`]), the same pipelines write each instance's
//! id over what the view shows of it, and the whole shape of each instance it outlines.

use std::any::TypeId;
use std::cell::Cell;
use std::cmp::Ordering;
use std::sync::Arc;

use bevy::asset::{RenderAssetUsages, UntypedAssetId};
use bevy::camera::visibility::RenderLayers;
use bevy::core_pipeline::core_3d::{AlphaMask3d, CORE_3D_DEPTH_FORMAT, Transparent3d};
use bevy::core_pipeline::prepass::{
    AlphaMask3dPrepass, OpaqueNoLightmap3dBatchSetKey, OpaqueNoLightmap3dBinKey,
    prepass_target_descriptors,
};
use bevy::ecs::query::ROQueryItem;
use bevy::ecs::system::lifetimeless::{Read, SRes};
use bevy::ecs::system::{SystemParam, SystemParamItem};
use bevy::material::MaterialProperties;
use bevy::material::key::{ErasedMaterialKey, ErasedMaterialPipelineKey, ErasedMeshPipelineKey};
use bevy::math::Affine3;
use bevy::mesh::{Mesh, MeshVertexBufferLayoutRef, MeshVertexBufferLayouts, PrimitiveTopology};
use bevy::pbr::{
    LightEntity, LightKeyCache, MATERIAL_BIND_GROUP_INDEX, MaterialFragmentShader,
    MaterialPipeline, MaterialVertexShader, MeshFlags, MeshPipeline, MeshPipelineKey,
    MeshTransforms, MeshUniform, MeshViewBindGroup, PreparedMaterial, PrepassFragmentShader,
    PrepassPipeline, PrepassPipelineSpecializer, PrepassVertexShader, PrepassViewBindGroup,
    SetMeshViewBindGroup, SetMeshViewBindingArrayBindGroup, SetPrepassViewBindGroup,
    SetPrepassViewEmptyBindGroup, Shadow, ShadowBatchSetKey, ShadowBinKey, ViewKeyCache,
    ViewKeyPrepassCache, alpha_mode_pipeline_key, init_prepass_pipeline,
    prepare_mesh_view_bind_groups,
};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::render::erased_render_asset::ErasedRenderAssets;
use bevy::render::material_bind_groups::{
    MaterialBindGroupAllocators, MaterialBindGroupIndex, prepare_material_bind_groups,
    write_material_bind_group_buffers,
};
use bevy::render::mesh::allocator::MeshSlabs;
use bevy::render::render_phase::{
    AddRenderCommand, BinnedPhaseItem, BinnedRenderPhaseType, DrawFunctions, InputUniformIndex,
    PhaseItem, RenderCommand, RenderCommandResult, TrackedRenderPass, ViewBinnedRenderPhases,
    ViewSortedRenderPhases,
};
use bevy::render::render_resource::binding_types::{
    sampler, storage_buffer_read_only_sized, texture_2d_array, uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupId, BindGroupLayoutDescriptor, BindGroupLayoutEntries,
    BlendComponent, BlendFactor, BlendOperation, BlendState, Buffer, BufferInitDescriptor,
    BufferUsages, CachedRenderPipelineId, ColorTargetState, ColorWrites, CompareFunction,
    DepthBiasState, DepthStencilState, FragmentState, IndexFormat, MultisampleState, PipelineCache,
    PrimitiveState, PrimitiveTopology as RawTopology, RenderPipeline, RenderPipelineDescriptor,
    SamplerBindingType, ShaderStages, SpecializedMeshPipeline, StencilState, StorageBuffer,
    TextureFormat, TextureSampleType, UniformBuffer, VertexState, encase,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::sync_world::MainEntity;
use bevy::render::view::{ExtractedView, RetainedViewEntity, ViewUniformOffset};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::{Shader, ShaderDefVal};

use super::super::shadow_views::{DrawnInPart, Look, Stamp, StillCasters};
use super::arena::{
    ExtractedPropArena, GpuInstances, Housed, InstanceArenas, InstanceRecord, LevelRange,
    ModelArena,
};
use super::clearing::{Clearing, ClearingUniform};
use super::cull::{self, GpuDrawTable, PropCulls, Sighting, ViewCull};
use super::impostor::{
    self, ALBEDO_FORMAT, BAKE_DEPTH, BakeJob, CELLS, DEPTH_FORMAT, ImpostorAtlas, ImpostorOrders,
    NORMAL_FORMAT, Readback,
};
use super::kept::{self, KeptBindGroup, KeptBuffer};
use crate::core::render::world::RenderProgress;
use crate::core::render::world::veil::{self, VeilRound};
use crate::core::work::Work;

pub struct PropDrawPlugin;

impl Plugin for PropDrawPlugin {
    fn build(&self, app: &mut App) {
        crate::shader_library!(app, "instance.wesl");
        crate::shader_library!(app, "impostor_bake.wesl");
        bevy::asset::embedded_asset!(app, "instanced.wesl");
        bevy::asset::embedded_asset!(app, "impostor.wesl");
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<PropBindings>()
            .init_resource::<SingledBindings>()
            .add_render_command::<AlphaMask3d, DrawLitProps>()
            .add_render_command::<AlphaMask3dPrepass, DrawPropDepth>()
            .add_render_command::<Shadow, DrawPropDepth>()
            .add_render_command::<Transparent3d, DrawPropVeilNearest>()
            .add_render_command::<Transparent3d, DrawPropVeil>()
            .add_systems(RenderStartup, start.after(init_prepass_pipeline))
            .add_systems(
                Render,
                (
                    write_clearing.in_set(RenderSystems::PrepareResources),
                    (
                        bind_props.after(cull::prepare_occlusion),
                        draw_bakes
                            .after(cull::prepare_culls)
                            .after(prepare_mesh_view_bind_groups)
                            .after(prepare_material_bind_groups)
                            .after(write_material_bind_group_buffers),
                    )
                        .in_set(RenderSystems::PrepareBindGroups),
                    (
                        forget_drawn.before(QueueProps),
                        (queue_lit, queue_prepass, queue_shadows, queue_veil).in_set(QueueProps),
                    )
                        .in_set(RenderSystems::Queue),
                ),
            );
    }
}

/// The queues saying what each view draws of the props this frame, once what the views drew the
/// frame before is forgotten.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct QueueProps;

/// Lights a view's props in its alpha-masked pass, with its lights, shadows, ambient occlusion
/// and fog.
type DrawLitProps = (
    SetMeshViewBindGroup<0>,
    SetMeshViewBindingArrayBindGroup<1>,
    DrawProps<LitPass>,
);

/// Finds the nearest surface of the clearing's veil at each pixel.
type DrawPropVeilNearest = (
    SetMeshViewBindGroup<0>,
    SetMeshViewBindingArrayBindGroup<1>,
    DrawProps<VeilNearestPass>,
);

/// Lights the clearing's veil over a view's transparent pass, as the alpha-masked pass lights the
/// props.
type DrawPropVeil = (
    SetMeshViewBindGroup<0>,
    SetMeshViewBindingArrayBindGroup<1>,
    DrawProps<VeilPass>,
);

/// Writes the props' depth, and their normal and motion where the view keeps them: for the
/// prepass of a camera and for a light's shadow map.
type DrawPropDepth = (
    SetPrepassViewBindGroup<0>,
    SetPrepassViewEmptyBindGroup<1>,
    DrawProps<DepthPass>,
);

/// The bind group of a scenery's instances and the instances a view draws of it, where a mesh's
/// would be, and of a part's material after it.
const INSTANCE_GROUP: usize = 2;

/// The format of the ids a view's instances write.
pub(super) const IDS_FORMAT: TextureFormat = TextureFormat::R32Uint;

/// The format of the marks a view's outlined instances write: a channel for each set of them.
pub(super) const MARKS_FORMAT: TextureFormat = TextureFormat::Rg8Unorm;

/// How many samples of a pixel the marks are written on, for a shape's edge to cover the share
/// of each pixel it does, and its outline to move with it by less than a pixel at a time.
pub(super) const MARK_SAMPLES: u32 = 4;

/// The passes a part's material is drawn in: lit in a view's alpha-masked pass, its depth in a
/// view's prepass or a light's shadow map, in a round of the clearing's veil, baked into its model's
/// impostor atlas, and for a view that singles instances out, its instances' ids over what the
/// view shows and the marks of those it outlines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum PropPass {
    Lit,
    Depth,
    Veil(VeilRound),
    Bake,
    Ids,
    Marks,
}

/// The bind groups each view's props are drawn with, by scenery and view, and the parts each
/// view draws of each scenery in each pass: on what pipeline, in what material, with which of
/// the view's commands.
#[derive(Resource, Default)]
struct PropBindings {
    /// Each view's instances of each scenery: for the depth passes, and for the lit ones.
    instances: HashMap<(Entity, RetainedViewEntity, bool), KeptBindGroup>,
    drawn: HashMap<(Entity, RetainedViewEntity, PropPass), Arc<[PartDraw]>>,
    /// The parts each view drew of each scenery in each pass last frame, for the queues to draw
    /// again while what they were worked out from holds.
    kept: HashMap<(Entity, RetainedViewEntity, PropPass), KeptParts>,
    /// The impostor atlas, bound where a part's material would be, and how often it had grown
    /// when it was bound.
    atlas: Option<(u64, BindGroup)>,
    /// The materials the parts kept draw with, as they were last prepared.
    materials: HashMap<UntypedAssetId, Prepared>,
    /// Those of them prepared anew or gone since the views drew last.
    renewed: HashSet<UntypedAssetId>,
}

/// A material as it was last prepared, which bevy tells by the properties it makes for it each
/// time, and how it looks.
struct Prepared {
    properties: Arc<MaterialProperties>,
    looks: Stamp,
}

/// A part a view draws: the prop it is of, none for what stands in for any, its pipeline, its
/// material's bind group, and its levels' commands.
struct PartDraw {
    prop: Option<u32>,
    looks: PartLooks,
    pipeline: CachedRenderPipelineId,
    material: BindGroup,
    first_command: u32,
    commands: u32,
}

/// What a part takes the shape of its shadow from, beside the instances it draws.
#[derive(Clone, Copy)]
enum PartLooks {
    /// Its shader moves it from moment to moment.
    Moving,
    Material(Stamp),
    /// It stands in for props, whose views tell when what stands in for them changes.
    StandingIn,
}

impl PartDraw {
    /// Whether the view `culled` is of may draw any instance of it.
    fn reached_by(&self, culled: &ViewCull) -> bool {
        self.prop.is_none_or(|prop| culled.reaches(prop))
    }

    /// The order that has the parts drawn alike follow one another.
    fn binds_before(&self, other: &PartDraw) -> Ordering {
        (self.pipeline.cmp(&other.pipeline)).then(self.material.id().cmp(&other.material.id()))
    }
}

/// How well a part hides what is drawn after it. A stage that drops pixels of its own is tested
/// against the depth already laid only block by block before it runs, and nearly every part's
/// stage does, so the order the parts are drawn in decides how much of what lies hidden is
/// filled all the same: a view draws its largest props first, the ones that hide the most, and
/// the cover strewn among them, which fills a pixel many times over, last; of one size the
/// solid parts before the cut-out ones. Sizes go by the doubling, and within one the parts
/// drawn alike follow one another, so a pass binds each material once where props share it:
/// each binding a pass makes is tracked and checked when the pass is recorded.
struct Occluding {
    radius: f32,
    solid: bool,
}

impl Occluding {
    fn before(&self, part: &PartDraw, other: &Occluding, other_part: &PartDraw) -> Ordering {
        let size = |radius: f32| radius.max(f32::MIN_POSITIVE).log2().floor() as i32;
        (size(other.radius).cmp(&size(self.radius)))
            .then(other.solid.cmp(&self.solid))
            .then_with(|| part.binds_before(other_part))
    }
}

/// How the props are drawn: bevy's material pipelines, as a material draws a mesh, with the
/// instances where a mesh's bindings would be, the model slab's vertices laid out as a mesh of
/// positions, normals, uvs and colours, and the pipeline of every part's material in every pass
/// and view it has been drawn in.
#[derive(Resource)]
struct PropPipeline {
    material: MaterialPipeline,
    prepass: PrepassPipeline,
    instances: BindGroupLayoutDescriptor,
    /// The instances with their scenery's slot and its outlined instances' marks after them, as
    /// the ids and the marks are written with.
    singled: BindGroupLayoutDescriptor,
    layout: MeshVertexBufferLayoutRef,
    /// The instanced stages of the world's own material.
    shader: Handle<Shader>,
    /// Where the props clear round the camera's subject, as the frame's clearing says.
    clearing: UniformBuffer<ClearingUniform>,
    /// Bevy's mesh data for every instance alike: placed where it stands, receiving shadows.
    mesh: StorageBuffer<Vec<MeshUniform>>,
    built: HashMap<
        (PropPass, MeshPipelineKey, TypeId, ErasedMaterialKey),
        Option<CachedRenderPipelineId>,
    >,
    impostors: ImpostorPipeline,
    bake: BakeBindings,
}

/// What a bake binds where a scenery's instances would be: one instance standing at the origin,
/// its anchor there, grown once and shown whole, drawn once a cell, and the cells after it.
struct BakeBindings {
    layout: BindGroupLayoutDescriptor,
    instance: Buffer,
    anchor: Buffer,
    drawn: Buffer,
}

/// How the impostors and the proxies are drawn: the mesh pipeline's lit descriptor and the
/// prepass's depth one, each drawing `impostor.wesl` with the instances where a mesh's bindings
/// would be and the atlas after, one pipeline a pass, view key and shape.
struct ImpostorPipeline {
    shader: Handle<Shader>,
    atlas: BindGroupLayoutDescriptor,
    prepass_moving: BindGroupLayoutDescriptor,
    prepass_still: BindGroupLayoutDescriptor,
    empty: BindGroupLayoutDescriptor,
    depth_clip_control: bool,
    built: HashMap<(PropPass, MeshPipelineKey, bool), CachedRenderPipelineId>,
}

fn start(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mesh: Res<MeshPipeline>,
    prepass: Res<PrepassPipeline>,
    mut layouts: ResMut<MeshVertexBufferLayouts>,
    (assets, work): (Res<AssetServer>, Res<Work>),
) {
    let model = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]])
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32; 3]])
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32; 2]])
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, vec![[0.0f32; 2]])
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.0f32; 4]]);
    let instances = BindGroupLayoutDescriptor::new(
        "prop_instances",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::VERTEX_FRAGMENT,
            (
                (0, storage_buffer_read_only_sized(false, None)),
                (100, storage_buffer_read_only_sized(false, None)),
                (101, storage_buffer_read_only_sized(false, None)),
                (102, uniform_buffer::<ClearingUniform>(false)),
                (103, storage_buffer_read_only_sized(false, None)),
                (104, storage_buffer_read_only_sized(false, None)),
                (108, storage_buffer_read_only_sized(false, None)),
            ),
        ),
    );
    let singled = BindGroupLayoutDescriptor::new(
        "prop_singled_instances",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::VERTEX_FRAGMENT,
            (
                (0, storage_buffer_read_only_sized(false, None)),
                (100, storage_buffer_read_only_sized(false, None)),
                (101, storage_buffer_read_only_sized(false, None)),
                (102, uniform_buffer::<ClearingUniform>(false)),
                (103, storage_buffer_read_only_sized(false, None)),
                (104, storage_buffer_read_only_sized(false, None)),
                (106, uniform_buffer::<u32>(false)),
                (107, storage_buffer_read_only_sized(false, None)),
                (108, storage_buffer_read_only_sized(false, None)),
            ),
        ),
    );
    let atlas = BindGroupLayoutDescriptor::new(
        "impostor_atlas",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (
                    100,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
                (
                    101,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
                (
                    102,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
                (103, sampler(SamplerBindingType::Filtering)),
            ),
        ),
    );
    let bake_instances = BindGroupLayoutDescriptor::new(
        "prop_bake_instances",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::VERTEX_FRAGMENT,
            (
                (0, storage_buffer_read_only_sized(false, None)),
                (100, storage_buffer_read_only_sized(false, None)),
                (101, storage_buffer_read_only_sized(false, None)),
                (102, uniform_buffer::<ClearingUniform>(false)),
                (105, storage_buffer_read_only_sized(false, None)),
                (108, storage_buffer_read_only_sized(false, None)),
            ),
        ),
    );
    let origin = InstanceRecord {
        position: [0.0; 3],
        yaw: 0.0,
        scale: 1.0,
        prop: 0,
        seed: 0,
        lean: [0.0, 0.0],
        housed: Housed::NOWHERE,
    };
    let whole = [0u32, 1.0f32.to_bits(), 1.0f32.to_bits(), 65535 << 1];
    let bake = BakeBindings {
        layout: bake_instances,
        instance: device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("prop_bake_instance"),
            contents: bytemuck::bytes_of(&origin.in_slab(0)),
            usage: BufferUsages::STORAGE,
        }),
        anchor: device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("prop_bake_anchor"),
            contents: &[0; 16],
            usage: BufferUsages::STORAGE,
        }),
        drawn: device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("prop_bake_drawn"),
            contents: &whole
                .iter()
                .flat_map(|word| word.to_le_bytes())
                .collect::<Vec<u8>>()
                .repeat((CELLS * CELLS) as usize),
            usage: BufferUsages::STORAGE,
        }),
    };
    let still = MeshTransforms {
        world_from_local: Affine3::IDENTITY,
        previous_world_from_local: Affine3::IDENTITY,
        flags: (MeshFlags::SHADOW_RECEIVER | MeshFlags::SIGN_DETERMINANT_MODEL_3X3).bits(),
    };
    let mut every = StorageBuffer::from(vec![MeshUniform::new(
        &still,
        0,
        default(),
        None,
        None,
        None,
        None,
        None,
    )]);
    every.write_buffer(&device, &queue);
    commands.insert_resource(PropPipeline {
        material: MaterialPipeline {
            mesh_pipeline: mesh.clone(),
        },
        prepass: prepass.clone(),
        instances,
        singled,
        layout: model.get_mesh_vertex_buffer_layout(&mut layouts),
        shader: crate::embedded_asset_handle!(work, assets.as_ref(), "instanced.wesl"),
        clearing: UniformBuffer::default(),
        mesh: every,
        built: HashMap::default(),
        bake,
        impostors: ImpostorPipeline {
            shader: crate::embedded_asset_handle!(work, assets.as_ref(), "impostor.wesl"),
            atlas,
            prepass_moving: prepass.view_layout_motion_vectors.clone(),
            prepass_still: prepass.view_layout_no_motion_vectors.clone(),
            empty: prepass.empty_layout.clone(),
            depth_clip_control: prepass.depth_clip_control_supported,
            built: HashMap::default(),
        },
    });
}

/// Binds what each view draws of each scenery: the scenery's instances, and those its commands
/// draw.
fn bind_props(
    device: Res<RenderDevice>,
    cache: Res<PipelineCache>,
    pipeline: Option<Res<PropPipeline>>,
    atlas: Option<Res<ImpostorAtlas>>,
    culls: Res<PropCulls>,
    arenas: Res<InstanceArenas>,
    (mut bindings, mut singled): (ResMut<PropBindings>, ResMut<SingledBindings>),
) {
    singled.0.retain(|(scenery, view, _), _| {
        culls
            .0
            .get(scenery)
            .is_some_and(|cull| cull.views.contains_key(view))
    });
    let Some(pipeline) = pipeline else {
        return;
    };
    let mut kept = std::mem::take(&mut bindings.instances);
    let (Some(mesh), Some(clearing), layout) = (
        pipeline.mesh.binding(),
        pipeline.clearing.binding(),
        cache.get_bind_group_layout(&pipeline.instances),
    ) else {
        return;
    };
    if let Some(atlas) = atlas
        && bindings.atlas.as_ref().map(|(grown, _)| *grown) != Some(atlas.grown)
    {
        bindings.atlas = Some((
            atlas.grown,
            device.create_bind_group(
                "impostor_atlas",
                &cache.get_bind_group_layout(&pipeline.impostors.atlas),
                &BindGroupEntries::with_indices((
                    (100, &atlas.albedo_view),
                    (101, &atlas.normal_view),
                    (102, &atlas.depth_view),
                    (103, &atlas.sampler),
                )),
            ),
        ));
    }
    for (scenery, cull) in &culls.0 {
        let (Some(records), Some((props, layers)), Some(anchors)) = (
            arenas.0.get(scenery).and_then(|arena| arena.slab.buffer()),
            cull.table.as_ref().and_then(|table| table.prop_bindings()),
            cull.anchors.as_ref().map(KeptBuffer::buffer),
        ) else {
            continue;
        };
        for (view, culled) in &cull.views {
            for (lit, drawn) in [(false, culled.drawn()), (true, culled.lit_drawn())] {
                let key = (*scenery, *view, lit);
                let group = KeptBindGroup::kept_or_made(
                    kept.remove(&key),
                    &device,
                    "prop_instances",
                    &layout,
                    &BindGroupEntries::with_indices((
                        (0, mesh.clone()),
                        (100, records.as_entire_binding()),
                        (101, drawn.as_entire_binding()),
                        (102, clearing.clone()),
                        (103, props.clone()),
                        (104, layers.clone()),
                        (108, anchors.as_entire_binding()),
                    )),
                );
                bindings.instances.insert(key, group);
            }
        }
    }
}

/// Bakes the impostors waiting whose parts' pipelines are built and materials bound, as many as a
/// frame sets going: each model drawn into the atlas's bake targets by its parts' own shaders, the
/// view bound as the lit pass binds it and the atlas's cells where the instances would be, and its
/// texels sent for.
fn draw_bakes(bakes: BakeQueue) {
    let BakeQueue {
        device,
        queue,
        cache,
        pipeline,
        atlas,
        models,
        materials,
        allocators,
        keys,
        prepass_keys,
        light_keys,
        views,
        lights,
        sceneries,
        mut orders,
        progress,
    } = bakes;
    // The views' own draws come first: bevy makes one pipeline at a time, so a bake's, and the
    // ones a bake readies for later draws, would hold up a pipeline a view is waiting on.
    if orders.bakes.is_empty() || progress.awaited_pipeline() {
        return;
    }
    let (Some(mut pipeline), Some(atlas)) = (pipeline, atlas) else {
        return;
    };
    let (Some(vertices), Some(indices), Some(mesh), Some(clearing)) = (
        models.vertices.buffer(),
        models.indices.buffer(),
        pipeline.mesh.buffer().cloned(),
        pipeline.clearing.buffer().cloned(),
    ) else {
        return;
    };
    // A view draws props by the layers it shares with a scenery, whether or not any prop stands
    // in it yet: a model is baked for what shows it from afar too, before the first prop stands.
    let draws_props = |layers: Option<&RenderLayers>| {
        let layers = layers.cloned().unwrap_or_default();
        sceneries
            .iter()
            .any(|scenery| layers.intersects(&scenery.layers))
    };
    let cameras: Vec<_> = views
        .iter()
        .filter(|(.., layers)| draws_props(*layers))
        .filter_map(|(view, group, _)| Some((view, *keys.get(&view.retained_view_entity)?, group)))
        .collect();
    let lit: HashSet<RetainedViewEntity> = lights
        .iter()
        .filter(|(_, layers)| draws_props(*layers))
        .map(|(view, _)| view.retained_view_entity)
        .collect();
    // The bake borrows one camera's view, the same one every frame while the cameras stay, so a
    // material's bake pipeline is made once rather than once for each camera it happened to borrow.
    let Some(&(_, view_key, view_group)) = cameras.iter().min_by_key(|(view, ..)| {
        let retained = view.retained_view_entity;
        (retained.main_entity.id(), retained.subview_index)
    }) else {
        return;
    };
    let warmth = Warmth {
        lit: cameras.iter().map(|(_, key, _)| *key).collect(),
        depth: cameras
            .iter()
            .filter_map(|(view, ..)| prepass_keys.get(&view.retained_view_entity))
            .chain(
                light_keys
                    .iter()
                    .filter(|(light, _)| lit.contains(*light))
                    .map(|(_, key)| key),
            )
            .copied()
            .collect(),
        ahead: Cell::new(KEPT_WAITING.saturating_sub(progress.compiling())),
    };
    warmth.warm_impostors(&mut pipeline, &cache);
    let jobs = std::mem::take(&mut orders.bakes);
    let mut encoder = device.create_command_encoder(&default());
    let mut baked = 0;
    for job in jobs {
        // Bakes whose pipelines came ready together would all be drawn, and all read back, on
        // one frame: they are drawn as they are set going, a few a frame.
        if baked == impostor::BAKES_PER_FRAME {
            orders.bakes.push(job);
            continue;
        }
        let Some(parts) = bake_parts(
            &mut pipeline,
            &cache,
            view_key,
            &warmth,
            &materials,
            &allocators,
            &job,
        ) else {
            orders.bakes.push(job);
            continue;
        };
        let cells = impostor::bake_cells(&job);
        let mut written = encase::StorageBuffer::new(Vec::<u8>::new());
        written
            .write(&cells)
            .expect("the cells write as a storage buffer");
        let cells = device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("prop_bake_cells"),
            contents: written.as_ref(),
            usage: BufferUsages::STORAGE,
        });
        let instances = device.create_bind_group(
            "prop_bake_instances",
            &cache.get_bind_group_layout(&pipeline.bake.layout),
            &BindGroupEntries::with_indices((
                (0, mesh.as_entire_binding()),
                (100, pipeline.bake.instance.as_entire_binding()),
                (101, pipeline.bake.drawn.as_entire_binding()),
                (102, clearing.as_entire_binding()),
                (105, cells.as_entire_binding()),
                (108, pipeline.bake.anchor.as_entire_binding()),
            )),
        );
        let targets = atlas.bake_targets();
        let mut pass = targets.begin(&mut encoder);
        pass.set_vertex_buffer(0, *vertices.slice(..));
        pass.set_index_buffer(*indices.slice(..), IndexFormat::Uint32);
        pass.set_bind_group(0, Some(&*view_group.main), &view_group.main_offsets);
        pass.set_bind_group(1, Some(&*view_group.binding_array), &[]);
        pass.set_bind_group(INSTANCE_GROUP as u32, Some(&*instances), &[]);
        for part in &parts {
            pass.set_pipeline(part.pipeline);
            pass.set_bind_group(MATERIAL_BIND_GROUP_INDEX as u32, Some(&*part.material), &[]);
            pass.draw_indexed(
                part.level.first_index..part.level.first_index + part.level.indices,
                part.first_vertex as i32,
                0..CELLS * CELLS,
            );
        }
        drop(pass);
        orders.readbacks.push(Readback::of(
            &device,
            &mut encoder,
            &atlas,
            job.key,
            job.frame(),
        ));
        baked += 1;
    }
    if baked > 0 {
        queue.submit([encoder.finish()]);
    }
}

/// What the bakes draw with.
#[derive(SystemParam)]
struct BakeQueue<'w, 's> {
    device: Res<'w, RenderDevice>,
    queue: Res<'w, RenderQueue>,
    cache: Res<'w, PipelineCache>,
    pipeline: Option<ResMut<'w, PropPipeline>>,
    atlas: Option<Res<'w, ImpostorAtlas>>,
    models: Res<'w, ModelArena>,
    materials: Res<'w, ErasedRenderAssets<PreparedMaterial>>,
    allocators: Res<'w, MaterialBindGroupAllocators>,
    keys: Res<'w, ViewKeyCache>,
    prepass_keys: Res<'w, ViewKeyPrepassCache>,
    light_keys: Res<'w, LightKeyCache>,
    views: Query<
        'w,
        's,
        (
            &'static ExtractedView,
            &'static MeshViewBindGroup,
            Option<&'static RenderLayers>,
        ),
        Without<LightEntity>,
    >,
    lights:
        Query<'w, 's, (&'static ExtractedView, Option<&'static RenderLayers>), With<LightEntity>>,
    sceneries: Query<'w, 's, &'static ExtractedPropArena>,
    orders: ResMut<'w, ImpostorOrders>,
    progress: Res<'w, RenderProgress>,
}

/// The keys of every view that draws props, lit, and of every depth view that does, the cameras'
/// prepasses and the lights', which every pipeline a model may draw with is queued for as the
/// model is baked: a model is baked as it is readied, so no pipeline compiles at its first draw. A
/// view that draws no props is left out: its pipelines would only hold up the ones the props
/// need, made one at a time. For the same reason they are asked for only as fast as they are
/// made: whatever a draw comes to need then waits behind [`KEPT_WAITING`] at most.
struct Warmth {
    lit: Vec<MeshPipelineKey>,
    depth: Vec<MeshPipelineKey>,
    /// How many pipelines may still be asked for ahead of their first draw this frame.
    ahead: Cell<usize>,
}

/// How many pipelines are kept waiting to be made by asking for them ahead of their first draw:
/// the one being made, and one to take its place before the next frame asks for more.
const KEPT_WAITING: usize = 2;

impl Warmth {
    fn warm(
        &self,
        pipeline: &mut PropPipeline,
        cache: &PipelineCache,
        kind: TypeId,
        properties: &Arc<MaterialProperties>,
    ) {
        let lit = self.lit.iter().map(|&view| (view, PropPass::Lit));
        let veil = self.veil();
        let depth = self.depth.iter().map(|&view| (view, PropPass::Depth));
        for (view, pass) in lit.chain(depth).chain(veil) {
            if self.may_ask(pipeline.asked(view, pass, kind, properties)) {
                pipeline.specialize(cache, view, pass, kind, properties);
            }
        }
    }

    /// Every round of the clearing's veil in every view that lights props.
    fn veil(&self) -> impl Iterator<Item = (MeshPipelineKey, PropPass)> + '_ {
        self.lit
            .iter()
            .flat_map(|&view| VeilRound::BOTH.map(|round| (view, PropPass::Veil(round))))
    }

    /// Whether a pipeline may be asked for now: one `asked` for already, which costs nothing to
    /// ask for again, or one of those this frame asks for ahead of their first draw.
    fn may_ask(&self, asked: bool) -> bool {
        let ahead = self.ahead.get();
        if !asked && ahead > 0 {
            self.ahead.set(ahead - 1);
        }
        asked || ahead > 0
    }

    fn warm_impostors(&self, pipeline: &mut PropPipeline, cache: &PipelineCache) {
        for proxy in [false, true] {
            let lit = self.lit.iter().map(|&view| (view, PropPass::Lit));
            let veil = self.veil();
            let depth = self.depth.iter().map(|&view| (view, PropPass::Depth));
            for (view, pass) in lit.chain(depth).chain(veil) {
                let asked = pipeline.impostors.built.contains_key(&(pass, view, proxy));
                if self.may_ask(asked) {
                    pipeline.specialize_impostors(cache, view, pass, proxy);
                }
            }
        }
    }
}

/// A part as a bake draws it: on its material's bake pipeline, in its material, the level the
/// bake draws of it.
struct BakePart<'a> {
    pipeline: &'a RenderPipeline,
    material: BindGroup,
    level: LevelRange,
    first_vertex: u32,
}

/// Every part of `job`'s model the bake draws, once each one's pipeline is asked for and built
/// and its material bound; a part no pass can draw is left out, as the lit pass leaves it out.
fn bake_parts<'a>(
    pipeline: &mut PropPipeline,
    cache: &'a PipelineCache,
    view: MeshPipelineKey,
    warmth: &Warmth,
    materials: &ErasedRenderAssets<PreparedMaterial>,
    allocators: &MaterialBindGroupAllocators,
    job: &BakeJob,
) -> Option<Vec<BakePart<'a>>> {
    let mut parts = Vec::new();
    for (part, material) in job.placed.parts.iter().zip(job.materials.iter()) {
        let prepared = materials.get(material.id())?;
        let Some(level) = impostor::bake_level(job.frame(), part) else {
            continue;
        };
        let bound = allocators
            .get(&material.type_id())?
            .get(prepared.binding.group)?
            .bind_group()?
            .clone();
        let (kind, properties) = (material.type_id(), &prepared.properties);
        if !warmth.may_ask(pipeline.asked(view, PropPass::Bake, kind, properties)) {
            return None;
        }
        let bake = pipeline.specialize(cache, view, PropPass::Bake, kind, properties);
        warmth.warm(pipeline, cache, kind, properties);
        let Some(id) = bake else {
            continue;
        };
        parts.push(BakePart {
            pipeline: cache.get_render_pipeline(id)?,
            material: bound,
            level: *level,
            first_vertex: part.first_vertex,
        });
    }
    Some(parts)
}

/// Forgets what the views drew last frame, for the queues to say what they draw this frame, and
/// notes which of the materials they drew with are no longer as they were.
fn forget_drawn(
    mut bindings: ResMut<PropBindings>,
    prepared: Res<ErasedRenderAssets<PreparedMaterial>>,
) {
    let PropBindings {
        drawn,
        kept,
        materials,
        renewed,
        ..
    } = &mut *bindings;
    kept.retain(|key, _| drawn.contains_key(key));
    drawn.clear();
    renewed.clear();
    if prepared.is_changed() {
        materials.retain(|id, was| {
            let stands = (prepared.get(*id))
                .is_some_and(|now| Arc::ptr_eq(&now.properties, &was.properties));
            if !stands {
                renewed.insert(*id);
            }
            stands
        });
    }
}

/// Writes where the props clear round the camera's subject this frame.
fn write_clearing(
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    clearing: Res<Clearing>,
    pipeline: Option<ResMut<PropPipeline>>,
) {
    let Some(mut pipeline) = pipeline else {
        return;
    };
    kept::hold_uniform(
        &mut pipeline.clearing,
        ClearingUniform::of(&clearing),
        &device,
        &queue,
    );
}

/// What the props draw with that the queues read.
#[derive(SystemParam)]
pub(super) struct PropQueue<'w, 's> {
    cache: Res<'w, PipelineCache>,
    pipeline: Option<ResMut<'w, PropPipeline>>,
    culls: Res<'w, PropCulls>,
    arenas: Res<'w, InstanceArenas>,
    materials: Res<'w, ErasedRenderAssets<PreparedMaterial>>,
    allocators: Res<'w, MaterialBindGroupAllocators>,
    bindings: ResMut<'w, PropBindings>,
    progress: Res<'w, RenderProgress>,
    sceneries: Query<'w, 's, (Entity, &'static MainEntity), With<ExtractedPropArena>>,
}

impl PropQueue<'_, '_> {
    /// Has `view` write the ids of the instances it shows this frame, for [`SingledProps`] to
    /// draw.
    pub(super) fn ids(&mut self, view: RetainedViewEntity) {
        self.drawn(view, singled_view(1), PropPass::Ids, false, false);
    }

    /// Has `view` mark the instances it outlines this frame, for [`SingledProps`] to draw.
    pub(super) fn marks(&mut self, view: RetainedViewEntity) {
        self.drawn(
            view,
            singled_view(MARK_SAMPLES),
            PropPass::Marks,
            false,
            false,
        );
    }

    /// The parts `view` draws of each scenery in `pass`, on the pipelines for the view's key
    /// `view_key`, as each is queued: each scenery with its entity in the render world and the
    /// main world, and the pipeline of the first part it draws. A light's view draws only the
    /// parts that cast shadows, no box standing in for a model is singled out, and the clearing's
    /// veil draws only the parts of props that fade, unless the clearing takes `everything`.
    fn drawn(
        &mut self,
        view: RetainedViewEntity,
        view_key: MeshPipelineKey,
        pass: PropPass,
        light: bool,
        everything: bool,
    ) -> Vec<(Entity, MainEntity, CachedRenderPipelineId)> {
        let PropQueue {
            cache,
            pipeline,
            culls,
            arenas,
            materials,
            allocators,
            bindings,
            progress,
            sceneries,
        } = self;
        let Some(pipeline) = pipeline.as_mut() else {
            return Vec::new();
        };
        let workings = Workings {
            cache,
            materials,
            allocators,
            atlas: bindings.atlas.as_ref().map(|(_, atlas)| atlas.clone()),
            progress,
        };
        let mut queued = Vec::new();
        for (entity, &main) in &*sceneries {
            let scenery = main.id();
            let Some(arena) = arenas.0.get(&scenery) else {
                continue;
            };
            let Some(cull) = culls.0.get(&scenery) else {
                if !arena.chunks.is_empty() {
                    progress.left_out();
                }
                continue;
            };
            let Some(seen) = cull.views.get(&view) else {
                continue;
            };
            let Some(table) = cull.table.as_ref() else {
                if !arena.chunks.is_empty() {
                    progress.left_out();
                }
                continue;
            };
            let key = (scenery, view, pass);
            let from = DrawnFrom {
                sighting: seen.sighting(),
                pass,
                view_key,
                light,
                everything,
                atlas: workings.atlas.as_ref().map(BindGroup::id),
            };
            let kept = (bindings.kept.get(&key)).filter(|kept| {
                kept.from == from
                    && kept.materials.is_disjoint(&bindings.renewed)
                    && (kept.groups.iter()).all(|group| group.current(allocators))
            });
            let parts = match kept {
                Some(kept) => kept.parts.clone(),
                None => {
                    let (parts, drawn_with) = workings.work_out(
                        pipeline,
                        table,
                        arena,
                        seen,
                        &from,
                        &mut bindings.materials,
                    );
                    let parts: Arc<[PartDraw]> = parts.into();
                    match drawn_with {
                        Some(DrawnWith { groups, materials }) => {
                            let kept = KeptParts {
                                from,
                                groups,
                                materials,
                                parts: parts.clone(),
                            };
                            bindings.kept.insert(key, kept);
                        }
                        None => {
                            bindings.kept.remove(&key);
                        }
                    }
                    parts
                }
            };
            let Some(first) = parts.first().map(|part| part.pipeline) else {
                continue;
            };
            bindings.drawn.insert(key, parts);
            queued.push((entity, main, first));
        }
        queued
    }

    /// How `scenery` looks in a light's `view`, told for a view that draws all of it now and none
    /// of whose parts looks otherwise on its own.
    fn still_in(&self, view: RetainedViewEntity, scenery: MainEntity) -> Option<Vec<Look>> {
        let culled = self.culls.0.get(&scenery.id())?.views.get(&view)?;
        let mut looks = vec![Look::Of(culled.looks())];
        if !culled.reaches_any() {
            return Some(looks);
        }
        let kept = (self.bindings.kept).get(&(scenery.id(), view, PropPass::Depth))?;
        for part in kept.parts.iter().filter(|part| part.reached_by(culled)) {
            let pipeline = self.cache.get_render_pipeline(part.pipeline)?;
            looks.push(Look::DrawnBy(pipeline.id()));
            match part.looks {
                PartLooks::Moving => return None,
                PartLooks::Material(material) => looks.push(Look::Of(material)),
                PartLooks::StandingIn => {}
            }
        }
        looks.sort_unstable();
        looks.dedup();
        Some(looks)
    }
}

/// What the queues work out the parts a view draws from, but for the pipelines.
struct Workings<'a> {
    cache: &'a PipelineCache,
    materials: &'a ErasedRenderAssets<PreparedMaterial>,
    allocators: &'a MaterialBindGroupAllocators,
    atlas: Option<BindGroup>,
    progress: &'a RenderProgress,
}

impl Workings<'_> {
    /// The parts `seen` draws of the scenery `arena` and `table` hold in `pass`, in the order they
    /// are drawn, and what they draw with, their materials as they are prepared told to
    /// `prepared_so_far`; nothing to draw with where any part is left out this frame, as what is
    /// drawn then is drawn only until it comes.
    fn work_out(
        &self,
        pipeline: &mut PropPipeline,
        table: &GpuDrawTable,
        arena: &GpuInstances,
        seen: &ViewCull,
        from: &DrawnFrom,
        prepared_so_far: &mut HashMap<UntypedAssetId, Prepared>,
    ) -> (Vec<PartDraw>, Option<DrawnWith>) {
        let (view_key, light, pass) = (from.view_key, from.light, from.pass);
        let whole = Cell::new(true);
        let left_out = || {
            whole.set(false);
            self.progress.left_out();
        };
        let mut groups = HashSet::new();
        let mut materials = HashSet::new();
        let props = &table.table().props;
        let mut parts: Vec<(Occluding, PartDraw)> = table
            .table()
            .buckets
            .iter()
            .filter(|bucket| seen.sees(bucket.prop))
            .filter_map(|bucket| {
                let Some(dressed) = arena.dressed.get(&bucket.prop) else {
                    left_out();
                    return None;
                };
                if light && dressed.shadows.get(bucket.part as usize) != Some(&true) {
                    return None;
                }
                if matches!(pass, PropPass::Veil(_)) && !(dressed.fades || from.everything) {
                    return None;
                }
                let material = dressed.materials.get(bucket.part as usize)?;
                let Some(prepared) = self.materials.get(material.id()) else {
                    left_out();
                    return None;
                };
                if light && !prepared.properties.shadows_enabled {
                    return None;
                }
                let Some(bound) = self
                    .allocators
                    .get(&material.type_id())
                    .and_then(|allocator| allocator.get(prepared.binding.group))
                    .and_then(|group| group.bind_group())
                    .cloned()
                else {
                    left_out();
                    return None;
                };
                groups.insert(BoundGroup {
                    kind: material.type_id(),
                    group: prepared.binding.group,
                    bound: bound.id(),
                });
                let id = pipeline.specialize(
                    self.cache,
                    view_key,
                    pass,
                    material.type_id(),
                    &prepared.properties,
                )?;
                let occluding = Occluding {
                    radius: props[bucket.prop as usize].radius,
                    solid: prepared.properties.alpha_mode == AlphaMode::Opaque,
                };
                materials.insert(material.id());
                let material_looks = prepared_so_far
                    .entry(material.id())
                    .or_insert_with(|| Prepared {
                        properties: prepared.properties.clone(),
                        looks: Stamp::next(),
                    })
                    .looks;
                let part = PartDraw {
                    prop: Some(bucket.prop),
                    looks: if dressed.moves {
                        PartLooks::Moving
                    } else {
                        PartLooks::Material(material_looks)
                    },
                    pipeline: id,
                    material: bound,
                    first_command: bucket.commands.start,
                    commands: bucket.commands.len() as u32,
                };
                Some((occluding, part))
            })
            .collect();
        // A light's view fills only depth, so what its parts cost is their bindings.
        parts.sort_by(|(one, part), (other, other_part)| {
            if light {
                part.binds_before(other_part)
            } else {
                one.before(part, other, other_part)
            }
        });
        let mut parts: Vec<PartDraw> = parts.into_iter().map(|(_, part)| part).collect();
        if let Some(atlas) = &self.atlas {
            let table = table.table();
            let singled = matches!(pass, PropPass::Ids | PropPass::Marks);
            for (proxy, command) in [(false, table.impostors), (true, table.proxies)] {
                if proxy && singled {
                    continue;
                }
                let Some(id) = pipeline.specialize_impostors(self.cache, view_key, pass, proxy)
                else {
                    left_out();
                    continue;
                };
                parts.push(PartDraw {
                    prop: None,
                    looks: PartLooks::StandingIn,
                    pipeline: id,
                    material: atlas.clone(),
                    first_command: command,
                    commands: 1,
                });
            }
        } else {
            left_out();
        }
        let drawn_with = whole.get().then(|| DrawnWith {
            groups: groups.into_iter().collect(),
            materials,
        });
        (parts, drawn_with)
    }
}

/// What the parts a view draws of a scenery in a pass were worked out from, but for the
/// materials: what the view sees, the pass, the view's key, whether it is a light's, whether the clearing takes
/// everything, and the impostor atlas's bind group.
#[derive(PartialEq)]
struct DrawnFrom {
    sighting: Sighting,
    pass: PropPass,
    view_key: MeshPipelineKey,
    light: bool,
    everything: bool,
    atlas: Option<BindGroupId>,
}

/// The parts a view drew of a scenery in a pass, kept to be drawn again while what they were
/// worked out from holds: the materials as they were prepared, and each material bind group
/// they draw with still the one its allocator holds.
struct KeptParts {
    from: DrawnFrom,
    groups: Vec<BoundGroup>,
    materials: HashSet<UntypedAssetId>,
    parts: Arc<[PartDraw]>,
}

/// The materials parts draw with, and the bind groups those are bound in.
struct DrawnWith {
    groups: Vec<BoundGroup>,
    materials: HashSet<UntypedAssetId>,
}

/// A material bind group parts draw with: the allocator of the material's kind, the group
/// among its own, and the bind group it held.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct BoundGroup {
    kind: TypeId,
    group: MaterialBindGroupIndex,
    bound: BindGroupId,
}

impl BoundGroup {
    fn current(&self, allocators: &MaterialBindGroupAllocators) -> bool {
        allocators
            .get(&self.kind)
            .and_then(|allocator| allocator.get(self.group))
            .and_then(|group| group.bind_group())
            .is_some_and(|bound| bound.id() == self.bound)
    }
}

fn queue_lit(
    mut queue: PropQueue,
    draws: Res<DrawFunctions<AlphaMask3d>>,
    mut phases: ResMut<ViewBinnedRenderPhases<AlphaMask3d>>,
    keys: Res<ViewKeyCache>,
    views: Query<&ExtractedView>,
    mut queued: Local<Queued>,
) {
    let draw_function = draws.read().id::<DrawLitProps>();
    queued.keep_only(views.iter().map(|view| view.retained_view_entity));
    for view in &views {
        let (Some(phase), Some(&key)) = (
            phases.get_mut(&view.retained_view_entity),
            keys.get(&view.retained_view_entity),
        ) else {
            queued.forget(view.retained_view_entity);
            continue;
        };
        let drawn = queue.drawn(view.retained_view_entity, key, PropPass::Lit, false, false);
        queued.queue(phase, view.retained_view_entity, &drawn, |pipeline| {
            (
                OpaqueNoLightmap3dBatchSetKey {
                    pipeline,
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

fn queue_prepass(
    mut queue: PropQueue,
    draws: Res<DrawFunctions<AlphaMask3dPrepass>>,
    mut phases: ResMut<ViewBinnedRenderPhases<AlphaMask3dPrepass>>,
    keys: Res<ViewKeyPrepassCache>,
    views: Query<&ExtractedView, Without<LightEntity>>,
    mut queued: Local<Queued>,
) {
    let draw_function = draws.read().id::<DrawPropDepth>();
    queued.keep_only(views.iter().map(|view| view.retained_view_entity));
    for view in &views {
        let (Some(phase), Some(&key)) = (
            phases.get_mut(&view.retained_view_entity),
            keys.get(&view.retained_view_entity),
        ) else {
            queued.forget(view.retained_view_entity);
            continue;
        };
        let drawn = queue.drawn(
            view.retained_view_entity,
            key,
            PropPass::Depth,
            false,
            false,
        );
        queued.queue(phase, view.retained_view_entity, &drawn, |pipeline| {
            (
                OpaqueNoLightmap3dBatchSetKey {
                    pipeline,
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

fn queue_shadows(
    mut queue: PropQueue,
    draws: Res<DrawFunctions<Shadow>>,
    mut phases: ResMut<ViewBinnedRenderPhases<Shadow>>,
    keys: Res<LightKeyCache>,
    views: Query<&ExtractedView, With<LightEntity>>,
    mut still: ResMut<StillCasters>,
    mut queued: Local<Queued>,
) {
    let draw_function = draws.read().id::<DrawPropDepth>();
    queued.keep_only(views.iter().map(|view| view.retained_view_entity));
    for view in &views {
        let (Some(phase), Some(&key)) = (
            phases.get_mut(&view.retained_view_entity),
            keys.get(&view.retained_view_entity),
        ) else {
            queued.forget(view.retained_view_entity);
            continue;
        };
        let drawn = queue.drawn(view.retained_view_entity, key, PropPass::Depth, true, false);
        for &(_, main, _) in &drawn {
            if let Some(looks) = queue.still_in(view.retained_view_entity, main) {
                still.tell(view.retained_view_entity, main, looks);
            }
        }
        queued.queue(phase, view.retained_view_entity, &drawn, |pipeline| {
            (
                ShadowBatchSetKey {
                    pipeline,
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

/// Queues the clearing's veil into the transparent pass of the view the frame clears round its
/// subject: the parts of what clears, in each round of the veil.
fn queue_veil(
    mut queue: PropQueue,
    draws: Res<DrawFunctions<Transparent3d>>,
    mut phases: ResMut<ViewSortedRenderPhases<Transparent3d>>,
    keys: Res<ViewKeyCache>,
    clearing: Res<Clearing>,
    views: Query<&ExtractedView>,
) {
    let Some(aim) = clearing.0 else {
        return;
    };
    let draw_function = |round: VeilRound| match round {
        VeilRound::Nearest => draws.read().id::<DrawPropVeilNearest>(),
        VeilRound::Lit => draws.read().id::<DrawPropVeil>(),
    };
    for view in &views {
        let retained = view.retained_view_entity;
        if retained.main_entity.id() != aim.camera {
            continue;
        }
        let (Some(phase), Some(&key)) = (phases.get_mut(&retained), keys.get(&retained)) else {
            continue;
        };
        for round in VeilRound::BOTH {
            let pass = PropPass::Veil(round);
            for (_, main, pipeline) in queue.drawn(retained, key, pass, false, aim.everything) {
                phase.add_transient(round.item(main, (pipeline, draw_function(round)), true));
            }
        }
    }
}

/// The sceneries each view of a phase was queued with, by the pipeline each was queued on.
#[derive(Default)]
struct Queued(HashMap<RetainedViewEntity, HashMap<MainEntity, CachedRenderPipelineId>>);

impl Queued {
    /// Forgets every view but `live`. Bevy drops the phase of a view that isn't drawn in a frame,
    /// such as the far cascade of a sun's shadows while the shadows take one, and starts it
    /// empty when the view is drawn again, so what was queued into the dropped phase is queued
    /// anew.
    fn keep_only(&mut self, live: impl IntoIterator<Item = RetainedViewEntity>) {
        let live: HashSet<RetainedViewEntity> = live.into_iter().collect();
        self.0.retain(|view, _| live.contains(view));
    }

    /// Forgets what was queued into `view`, whose phase can't be queued into this frame.
    fn forget(&mut self, view: RetainedViewEntity) {
        self.0.remove(&view);
    }

    /// Queues every one of `sceneries` into `phase` on its pipeline, taking out first what was
    /// queued on another pipeline or is gone.
    fn queue<P: BinnedPhaseItem>(
        &mut self,
        phase: &mut bevy::render::render_phase::BinnedRenderPhase<P>,
        view: RetainedViewEntity,
        sceneries: &[(Entity, MainEntity, CachedRenderPipelineId)],
        keys: impl Fn(CachedRenderPipelineId) -> (P::BatchSetKey, P::BinKey),
    ) {
        let queued = self.0.entry(view).or_default();
        queued.retain(|main, was| {
            let kept = sceneries
                .iter()
                .any(|(_, scenery, pipeline)| scenery == main && pipeline == was);
            if !kept {
                phase.remove(*main);
            }
            kept
        });
        for &(entity, main, pipeline) in sceneries {
            if queued.insert(main, pipeline) == Some(pipeline) {
                continue;
            }
            let (batch_set, bin) = keys(pipeline);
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

impl PropPipeline {
    /// Whether the pipeline [`PropPipeline::specialize`] gives for these has been asked for.
    fn asked(
        &self,
        view: MeshPipelineKey,
        pass: PropPass,
        kind: TypeId,
        properties: &MaterialProperties,
    ) -> bool {
        self.built
            .contains_key(&(pass, view, kind, properties.material_key.clone()))
    }

    /// The pipeline drawing a part in a material of the kind `kind` that `properties` describes,
    /// in `pass`, in a view of `view`'s key, queued the first time it is asked for.
    fn specialize(
        &mut self,
        cache: &PipelineCache,
        view: MeshPipelineKey,
        pass: PropPass,
        kind: TypeId,
        properties: &Arc<MaterialProperties>,
    ) -> Option<CachedRenderPipelineId> {
        let key = (pass, view, kind, properties.material_key.clone());
        if let Some(&id) = self.built.get(&key) {
            return id;
        }
        let descriptor = match pass {
            PropPass::Lit => self.lit(view, kind, properties, Lighting::Picture),
            PropPass::Veil(round) => self.lit(view, kind, properties, Lighting::Veil(round)),
            PropPass::Depth => self.depth(view, kind, properties),
            PropPass::Bake => self.bake(view, kind, properties),
            PropPass::Ids => self.ids(view, kind, properties),
            PropPass::Marks => self.marks(view, kind, properties),
        };
        let id = descriptor.map(|descriptor| cache.queue_render_pipeline(descriptor));
        self.built.insert(key, id);
        id
    }

    /// The pipeline bevy would draw a mesh of the model slab's layout in the material in, lit as
    /// `lighting` says.
    fn lit(
        &self,
        view: MeshPipelineKey,
        kind: TypeId,
        properties: &MaterialProperties,
        lighting: Lighting,
    ) -> Option<RenderPipelineDescriptor> {
        let bake = lighting == Lighting::Bake;
        let msaa = if bake {
            Msaa::Off
        } else {
            Msaa::from_samples(view.msaa_samples())
        };
        let alpha_key = match lighting {
            Lighting::Veil(_) => alpha_mode_pipeline_key(AlphaMode::Blend, &msaa) | veil::CUT_OUT,
            Lighting::Picture | Lighting::Bake => {
                alpha_mode_pipeline_key(properties.alpha_mode, &msaa)
            }
        };
        let mesh_key =
            view | MeshPipelineKey::from_primitive_topology_and_strip_index(
                PrimitiveTopology::TriangleList,
                None,
            ) | properties
                .mesh_pipeline_key_bits
                .downcast::<MeshPipelineKey>()
                | alpha_key;
        let mut descriptor = self
            .material
            .mesh_pipeline
            .specialize(mesh_key, &self.layout)
            .ok()?;
        let untouched = descriptor.vertex.shader.clone();
        let mut defs = vec![ShaderDefVal::UInt(
            "MATERIAL_BIND_GROUP".into(),
            MATERIAL_BIND_GROUP_INDEX as u32,
        )];
        if properties.bindless {
            defs.push("BINDLESS".into());
        }
        if bake {
            defs.push("IMPOSTOR_BAKE".into());
        }
        if let Some(shader) = properties.get_shader(MaterialVertexShader) {
            descriptor.vertex.shader = shader;
        }
        if let Some(shader) = properties.get_shader(MaterialFragmentShader) {
            descriptor.fragment.as_mut()?.shader = shader;
        }
        descriptor.layout.insert(
            MATERIAL_BIND_GROUP_INDEX,
            properties.material_layout.clone()?,
        );
        descriptor.vertex.shader_defs.extend(defs.iter().cloned());
        descriptor.fragment.as_mut()?.shader_defs.extend(defs);
        if let Some(specialize) = properties.user_specialize {
            specialize(
                &self.material,
                &mut descriptor,
                &self.layout,
                material_key(mesh_key, kind, properties),
            )
            .ok()?;
        }
        match lighting {
            Lighting::Picture => {
                descriptor.label = Some("prop_lit".into());
                if view.contains(MeshPipelineKey::DEPTH_PREPASS) {
                    shade_only_what_shows(&mut descriptor);
                }
            }
            Lighting::Veil(round) => {
                descriptor.label = Some("prop_veil".into());
                round.shape(&mut descriptor);
            }
            Lighting::Bake => descriptor.label = Some("prop_lit".into()),
        }
        Some(self.instanced(descriptor, &untouched))
    }

    /// The lit pipeline's shaders baking an impostor: drawing the atlas's cells where the
    /// instances would be, into a layer's albedo, normal and depth, sorted by the bake's own
    /// depth.
    fn bake(
        &self,
        view: MeshPipelineKey,
        kind: TypeId,
        properties: &MaterialProperties,
    ) -> Option<RenderPipelineDescriptor> {
        let mut descriptor = self.lit(view, kind, properties, Lighting::Bake)?;
        descriptor.label = Some("prop_bake".into());
        descriptor.layout[INSTANCE_GROUP] = self.bake.layout.clone();
        // Bevy's material shaders take a pixel's normal from the view's normal prepass where the
        // view has one; the bake borrows a camera's view, whose prepass holds whatever that camera
        // last drew there, never the model's own faces.
        let from_prepass = ShaderDefVal::from("LOAD_PREPASS_NORMALS");
        descriptor
            .vertex
            .shader_defs
            .retain(|def| *def != from_prepass);
        descriptor
            .fragment
            .as_mut()?
            .shader_defs
            .retain(|def| *def != from_prepass);
        let target = |format| {
            Some(ColorTargetState {
                format,
                blend: None,
                write_mask: ColorWrites::ALL,
            })
        };
        descriptor.fragment.as_mut()?.targets = vec![
            target(ALBEDO_FORMAT),
            target(NORMAL_FORMAT),
            target(DEPTH_FORMAT),
        ];
        descriptor.depth_stencil = Some(DepthStencilState {
            format: BAKE_DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: StencilState::default(),
            bias: DepthBiasState::default(),
        });
        descriptor.multisample = MultisampleState::default();
        Some(descriptor)
    }

    /// The pipeline bevy's prepass would write a mesh of the model slab's layout in the material
    /// with: to a camera's prepass or a light's shadow map, as `view`'s key says.
    fn depth(
        &self,
        view: MeshPipelineKey,
        kind: TypeId,
        properties: &Arc<MaterialProperties>,
    ) -> Option<RenderPipelineDescriptor> {
        let mut mesh_key =
            view | MeshPipelineKey::from_primitive_topology_and_strip_index(
                PrimitiveTopology::TriangleList,
                None,
            ) | properties
                .mesh_pipeline_key_bits
                .downcast::<MeshPipelineKey>()
                | MeshPipelineKey::MAY_DISCARD;
        if properties.get_shader(PrepassVertexShader).is_some()
            || properties.get_shader(PrepassFragmentShader).is_some()
        {
            mesh_key |= MeshPipelineKey::PREPASS_READS_MATERIAL;
        }
        let specializer = PrepassPipelineSpecializer {
            pipeline: self.prepass.clone(),
            properties: properties.clone(),
        };
        let mut descriptor = specializer
            .specialize(material_key(mesh_key, kind, properties), &self.layout)
            .ok()?;
        descriptor.label = Some("prop_depth".into());
        Some(self.instanced(descriptor, &self.prepass.default_prepass_shader))
    }

    /// The depth pipeline's stages writing each instance's id wherever its depth is the very one
    /// the view holds there: the stages that stood the instance in the view stand it here, so
    /// however a shader bends, sways or cuts its model, its id covers what the view shows of it
    /// and nothing else.
    fn ids(
        &self,
        view: MeshPipelineKey,
        kind: TypeId,
        properties: &Arc<MaterialProperties>,
    ) -> Option<RenderPipelineDescriptor> {
        let mut descriptor = self.singled(view, kind, properties, "PICK", id_target())?;
        descriptor.label = Some("prop_ids".into());
        shade_only_what_shows(&mut descriptor);
        Some(descriptor)
    }

    /// The depth pipeline's stages marking the whole shape of each instance a view outlines,
    /// as its shaders bend, sway and cut it, whatever stands before it: each set of instances in
    /// a channel of its own, where the shapes of a set add up.
    fn marks(
        &self,
        view: MeshPipelineKey,
        kind: TypeId,
        properties: &Arc<MaterialProperties>,
    ) -> Option<RenderPipelineDescriptor> {
        let mut descriptor = self.singled(view, kind, properties, "MARK", mark_target())?;
        descriptor.label = Some("prop_marks".into());
        descriptor.depth_stencil = None;
        Some(descriptor)
    }

    /// The depth pipeline of a material with its stages built for `singling` and writing
    /// `target`, the scenery's slot and its marks bound after the instances.
    fn singled(
        &self,
        view: MeshPipelineKey,
        kind: TypeId,
        properties: &Arc<MaterialProperties>,
        singling: &'static str,
        target: ColorTargetState,
    ) -> Option<RenderPipelineDescriptor> {
        let mut descriptor = self.depth(view, kind, properties)?;
        descriptor.layout[INSTANCE_GROUP] = self.singled.clone();
        let stages = descriptor.vertex.shader.clone();
        let defs = descriptor.vertex.shader_defs.clone();
        let fragment = descriptor.fragment.get_or_insert_with(|| FragmentState {
            shader: stages,
            shader_defs: defs,
            ..default()
        });
        fragment.targets = vec![Some(target)];
        fragment.shader_defs.push(singling.into());
        descriptor.vertex.shader_defs.push(singling.into());
        Some(descriptor)
    }

    /// The pipeline drawing the impostors, or the proxies where `proxy`, in `pass`, in a view of
    /// `view`'s key, queued the first time it is asked for. No impostor is baked by one.
    fn specialize_impostors(
        &mut self,
        cache: &PipelineCache,
        view: MeshPipelineKey,
        pass: PropPass,
        proxy: bool,
    ) -> Option<CachedRenderPipelineId> {
        let key = (pass, view, proxy);
        if let Some(&id) = self.impostors.built.get(&key) {
            return Some(id);
        }
        let descriptor = match pass {
            PropPass::Lit => self.impostors_lit(view, proxy, None)?,
            PropPass::Veil(round) => self.impostors_lit(view, proxy, Some(round))?,
            PropPass::Depth => self.impostors_depth(view, proxy),
            PropPass::Ids => self.impostors_ids(view, proxy),
            PropPass::Marks => self.impostors_marks(view, proxy),
            PropPass::Bake => return None,
        };
        let id = cache.queue_render_pipeline(descriptor);
        self.impostors.built.insert(key, id);
        Some(id)
    }

    /// The mesh pipeline's own lit descriptor, drawing the impostor stages with the instances
    /// where a mesh's bindings would be and the atlas after; for a round of the clearing's `veil`,
    /// shaped for it.
    fn impostors_lit(
        &self,
        view: MeshPipelineKey,
        proxy: bool,
        veil: Option<VeilRound>,
    ) -> Option<RenderPipelineDescriptor> {
        let mut mesh_key =
            view | MeshPipelineKey::from_primitive_topology_and_strip_index(
                PrimitiveTopology::TriangleList,
                None,
            ) | MeshPipelineKey::MAY_DISCARD;
        if veil.is_some() {
            mesh_key |=
                alpha_mode_pipeline_key(AlphaMode::Blend, &Msaa::from_samples(view.msaa_samples()));
        }
        let mut descriptor = self
            .material
            .mesh_pipeline
            .specialize(mesh_key, &self.layout)
            .ok()?;
        let mut defs = shape_defs(proxy);
        defs.push("STANDARD_MATERIAL_DIFFUSE_TRANSMISSION".into());
        descriptor.label = Some(if proxy { "proxy_lit" } else { "impostor_lit" }.into());
        descriptor.layout.truncate(INSTANCE_GROUP);
        descriptor.layout.push(self.instances.clone());
        descriptor.layout.push(self.impostors.atlas.clone());
        descriptor.vertex.shader = self.impostors.shader.clone();
        descriptor.vertex.buffers = Vec::new();
        descriptor.vertex.shader_defs.extend(defs.iter().cloned());
        let fragment = descriptor.fragment.as_mut()?;
        fragment.shader = self.impostors.shader.clone();
        fragment.shader_defs.extend(defs);
        descriptor.primitive.cull_mode = None;
        if let Some(round) = veil {
            round.shape(&mut descriptor);
        }
        Some(descriptor)
    }

    /// As bevy's prepass draws an opaque mesh, for the impostor stages: depth always, the normal
    /// and motion the view keeps, depth unclipped toward a directional light.
    fn impostors_depth(&self, view: MeshPipelineKey, proxy: bool) -> RenderPipelineDescriptor {
        let normal = view.contains(MeshPipelineKey::NORMAL_PREPASS);
        let moving = view.contains(MeshPipelineKey::MOTION_VECTOR_PREPASS);
        let unclipped = view.contains(MeshPipelineKey::UNCLIPPED_DEPTH_ORTHO);
        let emulated = unclipped && !self.impostors.depth_clip_control;
        let mut defs = shape_defs(proxy);
        defs.push("PREPASS_PIPELINE".into());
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
        defs.push("PREPASS_FRAGMENT".into());
        RenderPipelineDescriptor {
            label: Some(
                if proxy {
                    "proxy_depth"
                } else {
                    "impostor_depth"
                }
                .into(),
            ),
            layout: vec![
                if moving {
                    self.impostors.prepass_moving.clone()
                } else {
                    self.impostors.prepass_still.clone()
                },
                self.impostors.empty.clone(),
                self.instances.clone(),
                self.impostors.atlas.clone(),
            ],
            vertex: VertexState {
                shader: self.impostors.shader.clone(),
                shader_defs: defs.clone(),
                buffers: Vec::new(),
                ..default()
            },
            fragment: Some(FragmentState {
                shader: self.impostors.shader.clone(),
                shader_defs: defs,
                targets,
                ..default()
            }),
            primitive: PrimitiveState {
                topology: RawTopology::TriangleList,
                cull_mode: None,
                unclipped_depth: unclipped && self.impostors.depth_clip_control,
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

    /// The impostors' depth stages writing each instance's id where the depth its picture lies
    /// at is the one the view holds there, or nearer: the view holds nothing nearer than what it
    /// shows, so that is where it shows the picture.
    fn impostors_ids(&self, view: MeshPipelineKey, proxy: bool) -> RenderPipelineDescriptor {
        let mut descriptor = self.impostors_singled(view, proxy, "PICK", id_target());
        descriptor.label = Some("impostor_ids".into());
        if let Some(depth) = &mut descriptor.depth_stencil {
            depth.depth_write_enabled = Some(false);
        }
        descriptor
    }

    /// The impostors' depth stages marking the whole picture of each instance a view outlines.
    fn impostors_marks(&self, view: MeshPipelineKey, proxy: bool) -> RenderPipelineDescriptor {
        let mut descriptor = self.impostors_singled(view, proxy, "MARK", mark_target());
        descriptor.label = Some("impostor_marks".into());
        descriptor.depth_stencil = None;
        descriptor
    }

    /// The impostors' depth pipeline with its stages built for `singling` and writing `target`,
    /// the scenery's slot and its marks bound after the instances.
    fn impostors_singled(
        &self,
        view: MeshPipelineKey,
        proxy: bool,
        singling: &'static str,
        target: ColorTargetState,
    ) -> RenderPipelineDescriptor {
        let mut descriptor = self.impostors_depth(view, proxy);
        descriptor.layout[INSTANCE_GROUP] = self.singled.clone();
        descriptor.vertex.shader_defs.push(singling.into());
        if let Some(fragment) = &mut descriptor.fragment {
            fragment.shader_defs.push(singling.into());
            fragment.targets = vec![Some(target)];
        }
        descriptor
    }

    /// `descriptor` drawing the instances its commands list: from the arenas' instances where a
    /// mesh's bindings would be, through the shader of the game's that draws the material, in
    /// its instanced stages, else through the instanced stages of the world's own material in
    /// place of bevy's `untouched` vertex stage and the material's own fragment stage.
    fn instanced(
        &self,
        mut descriptor: RenderPipelineDescriptor,
        untouched: &Handle<Shader>,
    ) -> RenderPipelineDescriptor {
        if descriptor.vertex.shader == *untouched {
            descriptor.vertex.shader = self.shader.clone();
            if let Some(fragment) = descriptor.fragment.as_mut() {
                fragment.shader = self.shader.clone();
            }
        }
        descriptor.layout[INSTANCE_GROUP] = self.instances.clone();
        descriptor
    }
}

/// Has a pipeline of a view whose depth the same geometry was drawn into shade only the pixels
/// that show: each pixel's depth is left there, so a pixel of this pass shows only where its
/// depth is that very depth, and writes none. Testing for less, the GPU would run the whole
/// lighting for every face under a pixel that passes on its way to the nearest, as a shader that
/// drops pixels of its own keeps the depth test from running before it while it writes depth.
fn shade_only_what_shows(descriptor: &mut RenderPipelineDescriptor) {
    if let Some(depth) = &mut descriptor.depth_stencil {
        depth.depth_compare = Some(CompareFunction::Equal);
        depth.depth_write_enabled = Some(false);
    }
}

/// How a lit pipeline of a part's material lights it: on the view's picture, in a round of the
/// clearing's veil, or baking its model's impostor, which draws on one sample and drops its bare pixels
/// itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lighting {
    Picture,
    Veil(VeilRound),
    Bake,
}

/// The key the pipelines singling instances out are built for, whatever the view: depth alone,
/// on `samples` samples a pixel.
fn singled_view(samples: u32) -> MeshPipelineKey {
    MeshPipelineKey::DEPTH_PREPASS | MeshPipelineKey::from_msaa_samples(samples)
}

fn id_target() -> ColorTargetState {
    ColorTargetState {
        format: IDS_FORMAT,
        blend: None,
        write_mask: ColorWrites::ALL,
    }
}

/// Every shape marked in a set adds to the set's channel, which holds no more than whole.
fn mark_target() -> ColorTargetState {
    let adding = BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::One,
        operation: BlendOperation::Add,
    };
    ColorTargetState {
        format: MARKS_FORMAT,
        blend: Some(BlendState {
            color: adding,
            alpha: adding,
        }),
        write_mask: ColorWrites::ALL,
    }
}

fn material_key(
    mesh_key: MeshPipelineKey,
    kind: TypeId,
    properties: &MaterialProperties,
) -> ErasedMaterialPipelineKey {
    ErasedMaterialPipelineKey {
        mesh_key: ErasedMeshPipelineKey::new(mesh_key),
        material_key: properties.material_key.clone(),
        type_id: kind,
    }
}

/// Draws the parts a view draws of a scenery in a pass, each on its own pipeline in its material,
/// every level of a part in one indirect multi-draw over the view's commands.
struct DrawProps<D: DrawnPass>(std::marker::PhantomData<D>);

/// A pass a phase of bevy's draws the props in: the parts it draws, and whether it draws the
/// instances the view's prepass leaves lit, as the passes that light them do.
trait DrawnPass: Send + Sync + 'static {
    const PASS: PropPass;
    const LIT: bool;
}

struct LitPass;
struct DepthPass;
struct VeilNearestPass;
struct VeilPass;

impl DrawnPass for LitPass {
    const PASS: PropPass = PropPass::Lit;
    const LIT: bool = true;
}

impl DrawnPass for DepthPass {
    const PASS: PropPass = PropPass::Depth;
    const LIT: bool = false;
}

impl DrawnPass for VeilNearestPass {
    const PASS: PropPass = PropPass::Veil(VeilRound::Nearest);
    const LIT: bool = true;
}

impl DrawnPass for VeilPass {
    const PASS: PropPass = PropPass::Veil(VeilRound::Lit);
    const LIT: bool = true;
}

impl<P: PhaseItem, D: DrawnPass> RenderCommand<P> for DrawProps<D> {
    type Param = (
        SRes<PropBindings>,
        SRes<PropCulls>,
        SRes<ModelArena>,
        SRes<PipelineCache>,
        SRes<RenderProgress>,
        SRes<DrawnInPart>,
    );
    type ViewQuery = Read<ExtractedView>;
    type ItemQuery = ();

    fn render<'w>(
        item: &P,
        view: ROQueryItem<'w, '_, Self::ViewQuery>,
        _: Option<ROQueryItem<'w, '_, Self::ItemQuery>>,
        (bindings, culls, models, cache, progress, in_part): SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let (bindings, culls, models, cache, progress) = (
            bindings.into_inner(),
            culls.into_inner(),
            models.into_inner(),
            cache.into_inner(),
            progress.into_inner(),
        );
        let scenery = item.main_entity().id();
        let view = view.retained_view_entity;
        let (Some(parts), Some(instances), Some(culled), Some(vertices), Some(indices)) = (
            bindings.drawn.get(&(scenery, view, D::PASS)),
            bindings.instances.get(&(scenery, view, D::LIT)),
            culls.0.get(&scenery).and_then(|cull| cull.views.get(&view)),
            models.vertices.buffer(),
            models.indices.buffer(),
        ) else {
            progress.left_out();
            in_part.tell(view);
            return RenderCommandResult::Skip;
        };
        if !culled.reaches_any() {
            return RenderCommandResult::Success;
        }
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
        pass.set_bind_group(INSTANCE_GROUP, instances.group(), &[]);
        for part in parts.iter().filter(|part| part.reached_by(culled)) {
            let Some(drawn) = cache.get_render_pipeline(part.pipeline) else {
                progress.awaiting(cache.get_render_pipeline_state(part.pipeline));
                in_part.tell(view);
                continue;
            };
            pass.set_render_pipeline(drawn);
            pass.set_bind_group(MATERIAL_BIND_GROUP_INDEX, &part.material, &[]);
            pass.multi_draw_indexed_indirect(
                if D::LIT {
                    culled.lit_commands()
                } else {
                    culled.commands()
                },
                ViewCull::command_offset(part.first_command),
                part.commands,
            );
        }
        RenderCommandResult::Success
    }
}

/// What a view that singles instances out draws them with: the ids of those it shows, for what
/// it points at, and the marks of those it outlines.
#[derive(SystemParam)]
pub(super) struct SingledProps<'w> {
    bindings: Res<'w, PropBindings>,
    pipeline: Option<Res<'w, PropPipeline>>,
    culls: Res<'w, PropCulls>,
    arenas: Res<'w, InstanceArenas>,
    models: Res<'w, ModelArena>,
    cache: Res<'w, PipelineCache>,
    view: Res<'w, PrepassViewBindGroup>,
    progress: Res<'w, RenderProgress>,
    queue: Res<'w, RenderQueue>,
    singled: ResMut<'w, SingledBindings>,
}

/// What each view singles out of each scenery in each pass is drawn with: its slot and its
/// instances' marks, and the instances bound with them.
#[derive(Resource, Default)]
struct SingledBindings(HashMap<(Entity, RetainedViewEntity, PropPass), SingledBinding>);

#[derive(Default)]
struct SingledBinding {
    slot: Option<KeptBuffer>,
    marks: Option<KeptBuffer>,
    instances: Option<KeptBindGroup>,
}

impl SingledProps<'_> {
    /// Draws into `pass` the id of every instance the view `view` shows, of each of `sceneries`
    /// under its place among them as its slot: the parts [`PropQueue::ids`] readied, over the
    /// depth the view was drawn with, its uniforms at `offset`.
    pub(super) fn draw_ids(
        &mut self,
        device: &RenderDevice,
        pass: &mut wgpu::RenderPass,
        view: RetainedViewEntity,
        offset: &ViewUniformOffset,
        sceneries: &[Entity],
    ) {
        let none = [0u32];
        for (slot, scenery) in sceneries.iter().enumerate() {
            self.draw(
                device,
                pass,
                PropPass::Ids,
                view,
                offset,
                (*scenery, slot as u32, &none),
            );
        }
    }

    /// Draws into `pass` the whole shape of every instance the view `view` outlines of each
    /// scenery: the parts [`PropQueue::marks`] readied, of the instances `marked` holds in a set,
    /// two bits an instance, the first set's lower.
    pub(super) fn draw_marks(
        &mut self,
        device: &RenderDevice,
        pass: &mut wgpu::RenderPass,
        view: RetainedViewEntity,
        offset: &ViewUniformOffset,
        marked: &[(Entity, Vec<u32>)],
    ) {
        for (scenery, marks) in marked {
            self.draw(
                device,
                pass,
                PropPass::Marks,
                view,
                offset,
                (*scenery, 0, marks),
            );
        }
    }

    /// Draws a scenery's parts in `singling`, with its slot and its instances' marks bound: the
    /// view's listings the prepass's depth leaves for the ids, which only what shows writes, and
    /// all of them for the marks, which what is hidden writes too.
    fn draw(
        &mut self,
        device: &RenderDevice,
        pass: &mut wgpu::RenderPass,
        singling: PropPass,
        view: RetainedViewEntity,
        offset: &ViewUniformOffset,
        (scenery, slot, marks): (Entity, u32, &[u32]),
    ) {
        let (Some(pipeline), Some(vertices), Some(indices), Some(seen)) = (
            self.pipeline.as_deref(),
            self.models.vertices.buffer(),
            self.models.indices.buffer(),
            self.view.no_motion_vectors.as_ref(),
        ) else {
            return;
        };
        let (Some(mesh), Some(clearing), Some(parts)) = (
            pipeline.mesh.binding(),
            pipeline.clearing.binding(),
            self.bindings.drawn.get(&(scenery, view, singling)),
        ) else {
            return;
        };
        let (Some(records), Some(cull)) = (
            self.arenas
                .0
                .get(&scenery)
                .and_then(|arena| arena.slab.buffer()),
            self.culls.0.get(&scenery),
        ) else {
            return;
        };
        let (Some(culled), Some((props, layers)), Some(anchors)) = (
            cull.views.get(&view),
            cull.table.as_ref().and_then(|table| table.prop_bindings()),
            cull.anchors.as_ref().map(KeptBuffer::buffer),
        ) else {
            return;
        };
        let (drawn, commands) = if singling == PropPass::Ids {
            (culled.lit_drawn(), culled.lit_commands())
        } else {
            (culled.drawn(), culled.commands())
        };
        let binding = self.singled.0.entry((scenery, view, singling)).or_default();
        let slot = KeptBuffer::holding(
            binding.slot.take(),
            device,
            &self.queue,
            "prop_singled_slot",
            BufferUsages::UNIFORM,
            &slot.to_le_bytes(),
        );
        let marks = KeptBuffer::holding(
            binding.marks.take(),
            device,
            &self.queue,
            "prop_singled_marks",
            BufferUsages::STORAGE,
            &marks
                .iter()
                .flat_map(|word| word.to_le_bytes())
                .collect::<Vec<u8>>(),
        );
        let instances = KeptBindGroup::kept_or_made(
            binding.instances.take(),
            device,
            "prop_singled_instances",
            &self.cache.get_bind_group_layout(&pipeline.singled),
            &BindGroupEntries::with_indices((
                (0, mesh),
                (100, records.as_entire_binding()),
                (101, drawn.as_entire_binding()),
                (102, clearing),
                (103, props),
                (104, layers),
                (106, slot.buffer().as_entire_binding()),
                (107, marks.buffer().as_entire_binding()),
                (108, anchors.as_entire_binding()),
            )),
        );
        pass.set_vertex_buffer(0, *vertices.slice(..));
        pass.set_index_buffer(*indices.slice(..), IndexFormat::Uint32);
        pass.set_bind_group(0, Some(&**seen), &[offset.offset]);
        pass.set_bind_group(1, Some(&*self.view.empty_bind_group), &[]);
        pass.set_bind_group(INSTANCE_GROUP as u32, Some(&**instances.group()), &[]);
        for part in parts.iter().filter(|part| part.reached_by(culled)) {
            let Some(pipeline) = self.cache.get_render_pipeline(part.pipeline) else {
                self.progress
                    .awaiting(self.cache.get_render_pipeline_state(part.pipeline));
                continue;
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(MATERIAL_BIND_GROUP_INDEX as u32, Some(&*part.material), &[]);
            pass.multi_draw_indexed_indirect(
                commands,
                ViewCull::command_offset(part.first_command),
                part.commands,
            );
        }
        *binding = SingledBinding {
            slot: Some(slot),
            marks: Some(marks),
            instances: Some(instances),
        };
    }
}

/// The shader definitions telling the impostor stages which shape they draw.
fn shape_defs(proxy: bool) -> Vec<ShaderDefVal> {
    if proxy {
        vec!["PROXY".into()]
    } else {
        Vec::new()
    }
}
