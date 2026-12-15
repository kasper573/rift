//! The clearing's veil over the world's meshes: each mesh that clears where it hides the camera's
//! subject is drawn again over the transparent pass of the view the frame clears round the
//! subject, in its own material, blended as translucent as the clearing keeps it, where its solid
//! passes leave out every pixel the clearing takes any of. The props the arenas hold draw their
//! own veil.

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
use bevy::render::render_phase::{PhaseItemExtraIndex, ViewSortedRenderPhases};
use bevy::render::render_resource::{
    PipelineCache, RenderPipelineDescriptor, SpecializedMeshPipeline, SpecializedMeshPipelineError,
    SpecializedMeshPipelines,
};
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

/// The shader definition the stages drawing the clearing's veil are built with.
pub const VEIL_DEF: &str = "CLEARING_VEIL";

/// Has a pipeline of the clearing's veil take each pixel's normal from its own face. Bevy's
/// material shaders take it from the view's normal prepass where the view has one, but the prepass
/// leaves out every pixel the clearing takes any of, and holds what lies behind there.
pub fn face_its_own_way(descriptor: &mut RenderPipelineDescriptor) {
    let from_prepass = ShaderDefVal::from("LOAD_PREPASS_NORMALS");
    descriptor
        .vertex
        .shader_defs
        .retain(|def| *def != from_prepass);
    if let Some(fragment) = &mut descriptor.fragment {
        fragment.shader_defs.retain(|def| *def != from_prepass);
    }
}

/// Queues into the transparent pass of the view the frame clears round its subject every mesh
/// it sees that clears, on its material's pipeline built for the veil, sorted as standing where
/// the subject does, as what clears stands round it.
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
        let seen = seen.entities_cpu_culling.iter().copied().chain(
            seen.entities_gpu_culling
                .iter()
                .map(|(main, &entity)| (entity, *main)),
        );
        for (entity, main) in seen {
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
                | alpha_mode_pipeline_key(AlphaMode::Blend, &msaa);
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
            let Ok(pipeline) = pipelines.specialize(&cache, &specializer, key, &render_mesh.layout)
            else {
                continue;
            };
            phase.add_transient(Transparent3d {
                sorting_info: TransparentSortingInfo3d::Sorted {
                    mesh_center: aim.target,
                    depth_bias: 0.0,
                },
                distance: 0.0,
                pipeline,
                entity: (entity, main),
                draw_function,
                batch_range: 0..1,
                extra_index: PhaseItemExtraIndex::None,
                indexed: slabs.index_slab_id.is_some(),
            });
        }
    }
}

/// A material's pipeline as bevy's material specializer builds it, for the clearing's veil:
/// blended, as its key says, with the veil's stages, its normals from its own faces.
struct VeilSpecializer {
    pipeline: MaterialPipeline,
    properties: Arc<MaterialProperties>,
}

impl SpecializedMeshPipeline for VeilSpecializer {
    type Key = ErasedMaterialPipelineKey;

    fn specialize(
        &self,
        key: Self::Key,
        layout: &MeshVertexBufferLayoutRef,
    ) -> Result<RenderPipelineDescriptor, SpecializedMeshPipelineError> {
        let mut descriptor = self
            .pipeline
            .mesh_pipeline
            .specialize(key.mesh_key.downcast(), layout)?;
        let mut defs = vec![
            ShaderDefVal::UInt(
                "MATERIAL_BIND_GROUP".into(),
                MATERIAL_BIND_GROUP_INDEX as u32,
            ),
            VEIL_DEF.into(),
        ];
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
        face_its_own_way(&mut descriptor);
        Ok(descriptor)
    }
}
