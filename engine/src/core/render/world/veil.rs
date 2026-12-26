//! The clearing's veil over the world's meshes: each mesh that clears where it hides the camera's
//! subject is drawn again over the transparent pass of the view the frame clears round the
//! subject, in its own material, blended as translucent as the clearing keeps it, where its solid
//! passes leave out every pixel the clearing takes any of. The props the arenas hold draw their
//! own veil. Both draw theirs after everything else of the pass, as what clears stands before the
//! subject and all that shows round it, and in two rounds: the depth of the nearest of the veil's
//! surfaces at each pixel, then that surface alone, lit.

use std::sync::Arc;

use bevy::core_pipeline::core_3d::{Transparent3d, TransparentSortingInfo3d};
use bevy::material::MaterialProperties;
use bevy::material::key::{ErasedMaterialPipelineKey, ErasedMeshPipelineKey};
use bevy::mesh::{Mesh3d, MeshVertexBufferLayoutRef};
use bevy::pbr::{
    MATERIAL_BIND_GROUP_INDEX, MainPassTransparentDrawFunction, MaterialFragmentShader,
    MaterialPipeline, MaterialVertexShader, MeshPipeline, MeshPipelineKey, PreparedMaterial,
    RenderMaterialInstances, RenderMeshInstances, ViewKeyCache, alpha_mode_pipeline_key,
};
use bevy::prelude::*;
use bevy::render::erased_render_asset::ErasedRenderAssets;
use bevy::render::mesh::RenderMesh;
use bevy::render::mesh::allocator::MeshAllocator;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_phase::{DrawFunctionId, PhaseItemExtraIndex, ViewSortedRenderPhases};
use bevy::render::render_resource::{
    CachedRenderPipelineId, ColorWrites, PipelineCache, RenderPipelineDescriptor,
    SpecializedMeshPipeline, SpecializedMeshPipelineError, SpecializedMeshPipelines,
};
use bevy::render::sync_world::MainEntity;
use bevy::render::view::{ExtractedView, RenderVisibleEntities};
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::shader::ShaderDefVal;

use super::gpu::clearing::Clearing;
use super::shine;

pub(super) struct MeshVeilPlugin;

impl Plugin for MeshVeilPlugin {
    fn build(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<SpecializedMeshPipelines<VeilSpecializer>>()
            .add_systems(Render, queue_veil.in_set(RenderSystems::QueueMeshes));
    }
}

/// One of the two rounds the clearing's veil is drawn in, everything of the first before anything
/// of the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VeilRound {
    /// The depth of the veil's nearest surface at each pixel, and nothing of the picture.
    Nearest,
    /// That surface, lit, and blended as translucent as the clearing keeps it.
    Lit,
}

impl VeilRound {
    pub const BOTH: [VeilRound; 2] = [VeilRound::Nearest, VeilRound::Lit];

    /// Has `descriptor`, a pipeline lighting a surface blended over the picture, draw the round
    /// instead.
    pub fn shape(self, descriptor: &mut RenderPipelineDescriptor) {
        // Bevy's material shaders take a pixel's normal from the view's normal prepass where the
        // view has one, but the prepass leaves out every pixel the clearing takes any of, and
        // holds what lies behind there.
        let from_prepass = ShaderDefVal::from("LOAD_PREPASS_NORMALS");
        let mut defs = vec![ShaderDefVal::from("CLEARING_VEIL")];
        if self == VeilRound::Nearest {
            defs.push("CLEARING_VEIL_NEAREST".into());
        }
        let vertex = &mut descriptor.vertex.shader_defs;
        vertex.retain(|def| *def != from_prepass);
        vertex.extend(defs.iter().cloned());
        if let Some(fragment) = &mut descriptor.fragment {
            fragment.shader_defs.retain(|def| *def != from_prepass);
            fragment.shader_defs.extend(defs);
        }
        if self == VeilRound::Lit {
            return;
        }
        if let Some(depth) = &mut descriptor.depth_stencil {
            depth.depth_write_enabled = Some(true);
        }
        let targets = descriptor.fragment.iter_mut();
        for target in targets.flat_map(|fragment| fragment.targets.iter_mut().flatten()) {
            target.blend = None;
            target.write_mask = ColorWrites::empty();
        }
    }

    /// `main` drawn in the round, on `pipeline` by `draw_function`, over everything else of the
    /// transparent pass.
    pub fn item(
        self,
        main: MainEntity,
        (pipeline, draw_function): (CachedRenderPipelineId, DrawFunctionId),
        indexed: bool,
    ) -> Transparent3d {
        let (round, depth_bias) = match self {
            VeilRound::Nearest => (NEAREST_ROUND, f32::MAX / 2.0),
            VeilRound::Lit => (LIT_ROUND, f32::MAX),
        };
        Transparent3d {
            sorting_info: TransparentSortingInfo3d::Sorted {
                mesh_center: Vec3::ZERO,
                depth_bias,
            },
            distance: 0.0,
            pipeline,
            entity: (round, main),
            draw_function,
            batch_range: 0..1,
            extra_index: PhaseItemExtraIndex::None,
            indexed,
        }
    }
}

/// What a pipeline of the veil's is built with beside its blend: it still leaves out what its
/// material's picture cuts out, as the solid passes do, which bevy builds a blended pipeline not to.
/// Without it a leaf is veiled as the whole card it is cut from.
pub const CUT_OUT: MeshPipelineKey = MeshPipelineKey::MAY_DISCARD;

/// What stands for a round in the phase, which holds one item for each pair of a render world's
/// entity and a main world's: neither is any entity, so a thing drawn in both rounds and in the
/// pass itself is an item of its own in each. What draws an item goes by its main world's entity.
const NEAREST_ROUND: Entity = Entity::from_raw_u32(u32::MAX - 1).unwrap();
const LIT_ROUND: Entity = Entity::from_raw_u32(u32::MAX - 2).unwrap();

/// Queues into the transparent pass of the view the frame clears round its subject every mesh
/// it sees that clears, on its material's pipelines built for each round of the veil.
#[allow(clippy::too_many_arguments)]
fn queue_veil(
    clearing: Res<Clearing>,
    cache: Res<PipelineCache>,
    mesh_pipeline: Res<MeshPipeline>,
    mut pipelines: ResMut<SpecializedMeshPipelines<VeilSpecializer>>,
    (meshes, materials, mesh_assets, allocator): (
        Res<RenderMeshInstances>,
        Res<RenderMaterialInstances>,
        Res<RenderAssets<RenderMesh>>,
        Res<MeshAllocator>,
    ),
    prepared: Res<ErasedRenderAssets<PreparedMaterial>>,
    keys: Res<ViewKeyCache>,
    mut phases: ResMut<ViewSortedRenderPhases<Transparent3d>>,
    views: Query<(&ExtractedView, &RenderVisibleEntities)>,
) {
    let Some(aim) = clearing.0 else {
        return;
    };
    for (view, visible) in &views {
        let retained = view.retained_view_entity;
        if retained.main_entity.id() != aim.camera {
            continue;
        }
        let (Some(phase), Some(&view_key), Some(seen)) = (
            phases.get_mut(&retained),
            keys.get(&retained),
            visible.get::<Mesh3d>(),
        ) else {
            continue;
        };
        let seen = (seen.entities_cpu_culling.iter().map(|&(_, main)| main))
            .chain(seen.entities_gpu_culling.keys().copied());
        for main in seen {
            let Some(mesh) = meshes.render_mesh_queue_data(main) else {
                continue;
            };
            if mesh.tag() & shine::CLEARS == 0 {
                continue;
            }
            let (Some(material), Some(render_mesh), Some(slabs)) = (
                materials.instances.get(&main),
                mesh_assets.get(mesh.mesh_asset_id()),
                allocator.mesh_slabs(&mesh.mesh_asset_id()),
            ) else {
                continue;
            };
            let Some(properties) = prepared
                .get(material.asset_id)
                .map(|prepared| prepared.properties.clone())
            else {
                continue;
            };
            let Some(draw_function) = properties.get_draw_function(MainPassTransparentDrawFunction)
            else {
                continue;
            };
            let msaa = Msaa::from_samples(view_key.msaa_samples());
            let mesh_key = view_key
                | MeshPipelineKey::from_bits_retain(render_mesh.key_bits.bits())
                | properties
                    .mesh_pipeline_key_bits
                    .downcast::<MeshPipelineKey>()
                | alpha_mode_pipeline_key(AlphaMode::Blend, &msaa)
                | CUT_OUT;
            let key = ErasedMaterialPipelineKey {
                type_id: material.asset_id.type_id(),
                mesh_key: ErasedMeshPipelineKey::new(mesh_key),
                material_key: properties.material_key.clone(),
            };
            let specializer = VeilSpecializer {
                pipeline: MaterialPipeline {
                    mesh_pipeline: mesh_pipeline.clone(),
                },
                properties,
            };
            for round in VeilRound::BOTH {
                let key = VeilKey {
                    round,
                    key: key.clone(),
                };
                let Ok(pipeline) =
                    pipelines.specialize(&cache, &specializer, key, &render_mesh.layout)
                else {
                    continue;
                };
                phase.add_transient(round.item(
                    main,
                    (pipeline, draw_function),
                    slabs.index_slab_id.is_some(),
                ));
            }
        }
    }
}

/// The key of a pipeline of the veil: its round, and its material's and mesh's.
#[derive(Clone, PartialEq, Eq, Hash)]
struct VeilKey {
    round: VeilRound,
    key: ErasedMaterialPipelineKey,
}

/// A material's pipeline as bevy's material specializer builds it, blended, as its key says, and
/// shaped for a round of the clearing's veil.
struct VeilSpecializer {
    pipeline: MaterialPipeline,
    properties: Arc<MaterialProperties>,
}

impl SpecializedMeshPipeline for VeilSpecializer {
    type Key = VeilKey;

    fn specialize(
        &self,
        VeilKey { round, key }: Self::Key,
        layout: &MeshVertexBufferLayoutRef,
    ) -> Result<RenderPipelineDescriptor, SpecializedMeshPipelineError> {
        let mut descriptor = self
            .pipeline
            .mesh_pipeline
            .specialize(key.mesh_key.downcast(), layout)?;
        let mut defs = vec![ShaderDefVal::UInt(
            "MATERIAL_BIND_GROUP".into(),
            MATERIAL_BIND_GROUP_INDEX as u32,
        )];
        if self.properties.bindless {
            defs.push("BINDLESS".into());
        }
        if let Some(shader) = self.properties.get_shader(MaterialVertexShader) {
            descriptor.vertex.shader = shader;
        }
        descriptor.vertex.shader_defs.extend(defs.iter().cloned());
        if let Some(fragment) = &mut descriptor.fragment {
            if let Some(shader) = self.properties.get_shader(MaterialFragmentShader) {
                fragment.shader = shader;
            }
            fragment.shader_defs.extend(defs);
        }
        if let Some(layout) = &self.properties.material_layout {
            descriptor
                .layout
                .insert(MATERIAL_BIND_GROUP_INDEX, layout.clone());
        }
        if let Some(specialize) = self.properties.user_specialize {
            specialize(&self.pipeline, &mut descriptor, layout, key)?;
        }
        descriptor.label = Some("mesh_veil".into());
        round.shape(&mut descriptor);
        Ok(descriptor)
    }
}
