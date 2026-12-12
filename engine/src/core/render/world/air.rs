//! The air over a flat world as a camera sees it: the sky where nothing stands, and the air between
//! the eye and whatever does, which hazes it and lights it with what the sun scatters on the way.
//!
//! The renderer's atmosphere lies round a world of its own, so the ground far along a flat world
//! would bend down round it, and the sun stand under its horizon there. It works the air's light
//! out round the eye of another camera, standing where the eye stands but no higher than the sky
//! is worked out from ([`FlatAir::from`]): the sky, the air's light on the world from above, and
//! how much of the sun gets through the air to each height. The camera that sees through the air reads those and gathers the air between the
//! eye and the world itself, along a straight way through air that lies level everywhere and
//! thins upward, so the sun stands as high over every place however far the ground runs.

use super::sky::SKY_SEEN_FROM;
use crate::core::work::Work;
use std::num::NonZeroU64;

use bevy::camera::visibility::VisibilitySystems;
use bevy::core_pipeline::core_3d::main_transparent_pass_3d;
use bevy::core_pipeline::{Core3d, Core3dSystems, FullscreenShader};
use bevy::light::Atmosphere;
use bevy::light::atmosphere::ScatteringMedium;
use bevy::pbr::resources::{
    AtmosphereSampler, AtmosphereTextures, AtmosphereTransform, AtmosphereTransforms,
    AtmosphereTransformsOffset, GpuAtmosphere,
};
use bevy::pbr::{
    ExtractedAtmosphere, GpuAtmosphereSettings, GpuLights, GpuScatteringMedium, LightMeta,
    ScatteringMediumSampler, ViewLightsUniformOffset, main_transmissive_pass_3d,
};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_component::{ComponentUniforms, DynamicUniformIndex};
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::binding_types::{
    sampler, storage_buffer_sized, texture_2d, texture_3d, texture_depth_2d, texture_storage_2d,
    texture_storage_3d, uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries,
    BindingResource, BlendComponent, BlendFactor, BlendOperation, BlendState, Buffer,
    BufferBinding, BufferDescriptor, BufferId, BufferUsages, CachedComputePipelineId,
    CachedRenderPipelineId, ColorTargetState, ColorWrites, ComputePassDescriptor,
    ComputePipelineDescriptor, Extent3d, FragmentState, PipelineCache, RenderPassDescriptor,
    RenderPipelineDescriptor, SamplerBindingType, ShaderStages, ShaderType, StorageTextureAccess,
    TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType, TextureUsages,
    TextureView, TextureViewDescriptor, TextureViewId,
};
use bevy::render::renderer::{RenderContext, RenderDevice, ViewQuery};
use bevy::render::settings::WgpuFeatures;
use bevy::render::sync_world::RenderEntity;
use bevy::render::view::{
    ExtractedView, ViewDepthStencilTexture, ViewTarget, ViewUniform, ViewUniformOffset,
    ViewUniforms,
};
use bevy::render::{Extract, ExtractSchedule, Render, RenderApp, RenderStartup, RenderSystems};
use bevy::transform::TransformSystems;

/// A camera that sees the world through the air the renderer's atmosphere works out round the eye
/// of the camera `from`, which stands where it stands as high as the sky is worked out from, over
/// `air`, the round air it works it out
/// over, which stands centred under it.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlatAir {
    pub from: Entity,
    pub air: Entity,
}

/// How far the eye moves along the ground before the air is stood under it again: the sky
/// over a flat world is alike everywhere, and the air, a world of its own round, is kept
/// centred under the eye to within this, so the way up the air tells never leans from the
/// world's by more than this of its round, a stretch too small to see.
const AIR_STEP: f32 = 256.0;

pub struct FlatAirPlugin;

impl Plugin for FlatAirPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "air.wesl");
        bevy::asset::embedded_asset!(app, "keep_air.wesl");
        app.add_systems(
            PostUpdate,
            stand_air_cameras
                .after(TransformSystems::Propagate)
                .before(VisibilitySystems::UpdateFrusta),
        );
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .add_systems(ExtractSchedule, extract_flat_air)
            .add_systems(RenderStartup, start_pipeline)
            .init_resource::<KeptAirs>()
            .add_systems(
                Render,
                (
                    queue_pipelines.in_set(RenderSystems::Queue),
                    (prepare_kept_airs, prepare_air_bind_groups)
                        .chain()
                        .in_set(RenderSystems::PrepareBindGroups),
                ),
            )
            .add_systems(
                Core3d,
                (
                    // Once the renderer's own sky has worked the air's tables out.
                    keep_air
                        .after(Core3dSystems::Prepass)
                        .in_set(Core3dSystems::MainPass),
                    // After the liquids, which write the depth of their surface for the air to
                    // lie on it.
                    draw_air
                        .after(main_transmissive_pass_3d)
                        .before(main_transparent_pass_3d)
                        .in_set(Core3dSystems::MainPass),
                ),
            );
    }
}

/// The eyes that see through the air, where everything stands, and the places of what stands
/// with them.
type AirPlaces = (
    Query<'static, 'static, (&'static FlatAir, &'static GlobalTransform)>,
    Query<'static, 'static, &'static GlobalTransform>,
    Query<'static, 'static, (&'static mut Transform, &'static mut GlobalTransform)>,
);

/// Stands every camera the air is worked out round where the eye it works it out for stands, no
/// higher than the sky is worked out from ([`SKY_SEEN_FROM`]), and the round air it works it out
/// over centred under the eye, in the frame the eye is drawn: once every transform is propagated,
/// so however late in the frame the eye is placed, its air is never worked out where it stood a
/// frame before, nor seen from the side of a round air still standing under where it stood.
pub(super) fn stand_air_cameras(
    hung: Query<&ChildOf>,
    airs: Query<&Atmosphere>,
    mut placed: ParamSet<AirPlaces>,
) {
    let eyes: Vec<(FlatAir, Vec3)> = (placed.p0().iter())
        .map(|(air, eye)| (*air, eye.translation()))
        .collect();
    for (air, eye) in eyes {
        let highest = airs.get(air.air).ok().and_then(|atmosphere| {
            let round = placed.p1().get(air.air).ok()?.affine();
            Some(
                round
                    .transform_point3(Vec3::Y * (atmosphere.inner_radius + SKY_SEEN_FROM))
                    .y,
            )
        });
        stand(&hung, &mut placed, air.from, |_| {
            eye.with_y(highest.map_or(eye.y, |highest| eye.y.min(highest)))
        });
        let under = (eye.xz() / AIR_STEP).round() * AIR_STEP;
        stand(&hung, &mut placed, air.air, |stood| {
            Vec3::new(under.x, stood.y, under.y)
        });
    }
}

/// Stands `entity` where `at` puts it in the world, given where it stands now, whatever it hangs
/// from: its own place and its place in the world alike, for this very frame.
fn stand(
    hung: &Query<&ChildOf>,
    placed: &mut ParamSet<AirPlaces>,
    entity: Entity,
    at: impl FnOnce(Vec3) -> Vec3,
) {
    let from = hung
        .get(entity)
        .ok()
        .and_then(|hung| placed.p1().get(hung.parent()).ok().copied())
        .unwrap_or_default();
    let mut stood = placed.p2();
    let Ok((mut transform, mut global)) = stood.get_mut(entity) else {
        return;
    };
    let within = from
        .affine()
        .inverse()
        .transform_point3(at(global.translation()));
    if transform.translation != within {
        transform.translation = within;
    }
    global.set_if_neq(from.mul_transform(*transform));
}

/// The render world's camera whose air a view sees through.
#[derive(Component, Clone, Copy)]
struct AirFrom(Entity);

#[derive(Resource)]
struct AirPipeline {
    air: BindGroupLayoutDescriptor,
    depth: BindGroupLayoutDescriptor,
    shader: Handle<Shader>,
    both_ways: bool,
    keep: BindGroupLayoutDescriptor,
    keeping: CachedComputePipelineId,
}

#[derive(Component, Clone, Copy)]
struct AirPipelineId(CachedRenderPipelineId);

/// The air each camera that works it out round an eye worked out the last time it drew, by the
/// render world's camera: a camera that works the air out draws only when the air has changed by
/// as much as it shows, so the eyes that see through it read it from here, whether it drew this
/// frame or rests.
#[derive(Resource, Default)]
struct KeptAirs(HashMap<Entity, KeptAir>);

/// A camera's air as it is kept: its atmosphere, the atmosphere's settings and transform and the
/// lights shining on it, each at its place in one buffer, the four tables worked out from them,
/// what the air is made of, and the copying that keeps them on a frame the camera draws.
struct KeptAir {
    uniforms: Buffer,
    places: UniformPlaces,
    tables: [TextureView; 4],
    sizes: TableSizes,
    medium: AssetId<ScatteringMedium>,
    keeping: Option<BindGroup>,
}

/// The sizes of an air's four tables: how much of the sun gets through to each height, the light
/// the air throws on itself, the sky round the eye, and the air between the eye and the world.
type TableSizes = (UVec2, UVec2, UVec2, UVec3);

/// Where each of an air's uniforms lies in the buffer it is kept in, and the bytes it takes.
#[derive(Clone, Copy)]
struct UniformPlaces {
    atmosphere: (u64, NonZeroU64),
    settings: (u64, NonZeroU64),
    transform: (u64, NonZeroU64),
    lights: (u64, NonZeroU64),
    total: u64,
}

impl UniformPlaces {
    fn laid(alignment: u64) -> UniformPlaces {
        let mut end = 0;
        let mut place = |size: NonZeroU64| {
            let at = end;
            end = (at + size.get()).next_multiple_of(alignment);
            (at, size)
        };
        UniformPlaces {
            atmosphere: place(GpuAtmosphere::min_size()),
            settings: place(GpuAtmosphereSettings::min_size()),
            transform: place(AtmosphereTransform::min_size()),
            lights: place(GpuLights::min_size()),
            total: end,
        }
    }
}

impl KeptAir {
    fn new(device: &RenderDevice, sizes: TableSizes, medium: AssetId<ScatteringMedium>) -> Self {
        let limits = device.limits();
        let places = UniformPlaces::laid(u64::from(
            limits
                .min_uniform_buffer_offset_alignment
                .max(limits.min_storage_buffer_offset_alignment),
        ));
        let uniforms = device.create_buffer(&BufferDescriptor {
            label: Some("kept air"),
            size: places.total,
            usage: BufferUsages::UNIFORM | BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let table = |label: &'static str, size: Extent3d, dimension: TextureDimension| {
            device
                .create_texture(&TextureDescriptor {
                    label: Some(label),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension,
                    format: TextureFormat::Rgba16Float,
                    usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&TextureViewDescriptor::default())
        };
        let flat = |size: UVec2| Extent3d {
            width: size.x,
            height: size.y,
            depth_or_array_layers: 1,
        };
        let tables = [
            table("kept transmittance", flat(sizes.0), TextureDimension::D2),
            table("kept multiscattering", flat(sizes.1), TextureDimension::D2),
            table("kept sky view", flat(sizes.2), TextureDimension::D2),
            table(
                "kept aerial view",
                Extent3d {
                    width: sizes.3.x,
                    height: sizes.3.y,
                    depth_or_array_layers: sizes.3.z,
                },
                TextureDimension::D3,
            ),
        ];
        KeptAir {
            uniforms,
            places,
            tables,
            sizes,
            medium,
            keeping: None,
        }
    }

    fn uniform(&self, (offset, size): (u64, NonZeroU64)) -> BindingResource<'_> {
        BindingResource::Buffer(BufferBinding {
            buffer: &self.uniforms,
            offset,
            size: Some(size),
        })
    }
}

/// What a view's air binds, the kept air of the camera it sees through and the eye's own
/// view, kept while what they bind stands.
#[derive(Component)]
struct AirBindGroups {
    bound: (Entity, BufferId, TextureViewId, BufferId),
    air: BindGroup,
    depth: BindGroup,
}

const AIR: &str = "flat_air";
const KEEP_AIR: &str = "keep_air";
/// The threads of a workgroup that copies a table, across and down it.
const KEEPING_THREADS: u32 = 8;

type AirView = (
    &'static ExtractedCamera,
    &'static ViewTarget,
    &'static ViewUniformOffset,
    &'static AirBindGroups,
    &'static AirPipelineId,
);

/// What a camera that works the air out round an eye holds of it this frame, as the renderer's
/// own sky reads it.
type WorkedAir = (
    Entity,
    &'static ExtractedAtmosphere,
    &'static GpuAtmosphereSettings,
    &'static AtmosphereTextures,
);

/// A camera that works the air out, where its air's uniforms lie this frame.
type AirKeeping = (
    Entity,
    &'static DynamicUniformIndex<GpuAtmosphere>,
    &'static DynamicUniformIndex<GpuAtmosphereSettings>,
    &'static AtmosphereTransformsOffset,
    &'static ViewLightsUniformOffset,
);

/// Where the renderer keeps the uniforms of every camera's air this frame.
type AirUniforms<'w> = (
    Res<'w, ComponentUniforms<GpuAtmosphere>>,
    Res<'w, ComponentUniforms<GpuAtmosphereSettings>>,
    Res<'w, AtmosphereTransforms>,
    Res<'w, LightMeta>,
);

/// A view that sees through the air, what it binds for it and the camera it sees through.
type AirSeer = (
    Entity,
    &'static ViewDepthStencilTexture,
    &'static AirFrom,
    Option<&'static AirBindGroups>,
);

/// A camera, and the camera whose air it sees through, if any.
type SeeingCamera = (RenderEntity, Option<&'static FlatAir>);

fn extract_flat_air(
    mut commands: Commands,
    cameras: Extract<Query<SeeingCamera, With<Camera>>>,
    rendered: Extract<Query<RenderEntity>>,
) {
    for (view, air) in &cameras {
        match air.and_then(|air| rendered.get(air.from).ok()) {
            Some(from) => {
                commands.entity(view).insert(AirFrom(from));
            }
            None => {
                commands.entity(view).remove::<AirFrom>();
            }
        }
    }
}

fn start_pipeline(
    mut commands: Commands,
    assets: Res<AssetServer>,
    work: Res<Work>,
    device: Res<RenderDevice>,
    cache: Res<PipelineCache>,
) {
    let lut = || texture_2d(TextureSampleType::default());
    let kept = || texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly);
    let keep = BindGroupLayoutDescriptor::new(
        "keep_air_bind_group_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (
                uniform_buffer::<GpuAtmosphere>(true),
                uniform_buffer::<GpuAtmosphereSettings>(true),
                uniform_buffer::<AtmosphereTransform>(true),
                uniform_buffer::<GpuLights>(true),
                lut(),
                lut(),
                lut(),
                texture_3d(TextureSampleType::default()),
                storage_buffer_sized(false, Some(GpuAtmosphere::min_size())),
                storage_buffer_sized(false, Some(GpuAtmosphereSettings::min_size())),
                storage_buffer_sized(false, Some(AtmosphereTransform::min_size())),
                storage_buffer_sized(false, Some(GpuLights::min_size())),
                kept(),
                kept(),
                kept(),
                texture_storage_3d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
            ),
        ),
    );
    let keeping = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some(KEEP_AIR.into()),
        layout: vec![keep.clone()],
        shader: crate::embedded_asset_handle!(work, assets.as_ref(), "keep_air.wesl"),
        ..default()
    });
    commands.insert_resource(AirPipeline {
        // As the renderer's own sky binds its air, the eye's view in place of its own.
        air: BindGroupLayoutDescriptor::new(
            "flat_air_bind_group_layout",
            &BindGroupLayoutEntries::with_indices(
                ShaderStages::FRAGMENT,
                (
                    (0, uniform_buffer::<GpuAtmosphere>(false)),
                    (1, uniform_buffer::<GpuAtmosphereSettings>(false)),
                    (2, uniform_buffer::<AtmosphereTransform>(false)),
                    (3, uniform_buffer::<ViewUniform>(true)),
                    (4, uniform_buffer::<GpuLights>(false)),
                    (5, lut()),
                    (6, lut()),
                    (7, sampler(SamplerBindingType::Filtering)),
                    (8, lut()),
                    (9, lut()),
                    (10, lut()),
                    (11, texture_3d(TextureSampleType::default())),
                    (12, sampler(SamplerBindingType::Filtering)),
                ),
            ),
        ),
        depth: BindGroupLayoutDescriptor::new(
            "flat_air_depth_bind_group_layout",
            &BindGroupLayoutEntries::single(ShaderStages::FRAGMENT, texture_depth_2d()),
        ),
        shader: crate::embedded_asset_handle!(work, assets.as_ref(), "air.wesl"),
        both_ways: device
            .features()
            .contains(WgpuFeatures::DUAL_SOURCE_BLENDING),
        keep,
        keeping,
    });
}

fn queue_pipelines(
    mut commands: Commands,
    cache: Res<PipelineCache>,
    pipeline: Res<AirPipeline>,
    fullscreen: Res<FullscreenShader>,
    views: Query<(Entity, &ExtractedView), With<AirFrom>>,
    mut queued: Local<HashMap<TextureFormat, CachedRenderPipelineId>>,
) {
    for (entity, view) in &views {
        let id = *queued.entry(view.target_format).or_insert_with(|| {
            // What lies behind the air shows through it by how much of each colour the air lets
            // through, where the device blends by a second colour, and by their mean elsewhere.
            let behind = if pipeline.both_ways {
                BlendFactor::Src1
            } else {
                BlendFactor::SrcAlpha
            };
            cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("flat_air_pipeline".into()),
                layout: vec![pipeline.air.clone(), pipeline.depth.clone()],
                vertex: fullscreen.to_vertex_state(),
                fragment: Some(FragmentState {
                    shader: pipeline.shader.clone(),
                    shader_defs: if pipeline.both_ways {
                        vec!["DUAL_SOURCE_BLENDING".into()]
                    } else {
                        Vec::new()
                    },
                    targets: vec![Some(ColorTargetState {
                        format: view.target_format,
                        blend: Some(BlendState {
                            color: BlendComponent {
                                src_factor: BlendFactor::One,
                                dst_factor: behind,
                                operation: BlendOperation::Add,
                            },
                            alpha: BlendComponent {
                                src_factor: BlendFactor::Zero,
                                dst_factor: BlendFactor::One,
                                operation: BlendOperation::Add,
                            },
                        }),
                        write_mask: ColorWrites::ALL,
                    })],
                    ..default()
                }),
                ..default()
            })
        });
        commands.entity(entity).insert(AirPipelineId(id));
    }
}

/// Keeps a place for the air of every camera that works it out and draws this frame, and binds
/// what it copies from this frame into it; lets go of the air of a camera that is gone.
fn prepare_kept_airs(
    worked: Query<WorkedAir, With<ExtractedView>>,
    cameras: Query<(), With<ExtractedAtmosphere>>,
    mut kept: ResMut<KeptAirs>,
    pipeline: Option<Res<AirPipeline>>,
    cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    (atmospheres, settings, transforms, lights): AirUniforms,
) {
    kept.0.retain(|camera, _| cameras.contains(*camera));
    let Some(pipeline) = pipeline else {
        return;
    };
    let (Some(atmospheres), Some(settings), Some(transforms), Some(lights)) = (
        atmospheres.binding(),
        settings.binding(),
        transforms.uniforms().binding(),
        lights.view_gpu_lights.binding(),
    ) else {
        return;
    };
    for (camera, atmosphere, sizes, tables) in &worked {
        let sizes = (
            sizes.transmittance_lut_size,
            sizes.multiscattering_lut_size,
            sizes.sky_view_lut_size,
            sizes.aerial_view_lut_size,
        );
        let air = kept
            .0
            .entry(camera)
            .and_modify(|air| air.medium = atmosphere.medium)
            .or_insert_with(|| KeptAir::new(&device, sizes, atmosphere.medium));
        if air.sizes != sizes {
            *air = KeptAir::new(&device, sizes, atmosphere.medium);
        }
        let storage = |(offset, size): (u64, NonZeroU64)| {
            BindingResource::Buffer(BufferBinding {
                buffer: &air.uniforms,
                offset,
                size: Some(size),
            })
        };
        let keeping = device.create_bind_group(
            KEEP_AIR,
            &cache.get_bind_group_layout(&pipeline.keep),
            &BindGroupEntries::sequential((
                atmospheres.clone(),
                settings.clone(),
                transforms.clone(),
                lights.clone(),
                &tables.transmittance_lut.default_view,
                &tables.multiscattering_lut.default_view,
                &tables.sky_view_lut.default_view,
                &tables.aerial_view_lut.default_view,
                storage(air.places.atmosphere),
                storage(air.places.settings),
                storage(air.places.transform),
                storage(air.places.lights),
                &air.tables[0],
                &air.tables[1],
                &air.tables[2],
                &air.tables[3],
            )),
        );
        air.keeping = Some(keeping);
    }
}

/// Binds every view that sees through the air to the air its camera keeps, anew only when what
/// it binds has changed.
fn prepare_air_bind_groups(
    mut commands: Commands,
    seers: Query<AirSeer>,
    kept: Res<KeptAirs>,
    (pipeline, cache): (Option<Res<AirPipeline>>, Res<PipelineCache>),
    device: Res<RenderDevice>,
    view_uniforms: Res<ViewUniforms>,
    (media, medium_sampler, lut_sampler): (
        Res<RenderAssets<GpuScatteringMedium>>,
        Res<ScatteringMediumSampler>,
        Res<AtmosphereSampler>,
    ),
) {
    let (Some(pipeline), Some(view_buffer)) = (pipeline, view_uniforms.uniforms.buffer()) else {
        return;
    };
    for (seer, depth, from, bound) in &seers {
        let (Some(air), Some(depth_view)) = (
            kept.0.get(&from.0),
            depth.attachment.depth_stencil_views().depth_only_view(),
        ) else {
            continue;
        };
        let Some(medium) = media.get(air.medium) else {
            continue;
        };
        let now = (from.0, air.uniforms.id(), depth_view.id(), view_buffer.id());
        if bound.is_some_and(|bound| bound.bound == now) {
            continue;
        }
        let view_binding = BindingResource::Buffer(BufferBinding {
            buffer: view_buffer,
            offset: 0,
            size: Some(ViewUniform::min_size()),
        });
        let air_group = device.create_bind_group(
            "flat_air_bind_group",
            &cache.get_bind_group_layout(&pipeline.air),
            &BindGroupEntries::with_indices((
                (0, air.uniform(air.places.atmosphere)),
                (1, air.uniform(air.places.settings)),
                (2, air.uniform(air.places.transform)),
                (3, view_binding),
                (4, air.uniform(air.places.lights)),
                (5, &medium.density_lut_view),
                (6, &medium.scattering_lut_view),
                (7, medium_sampler.sampler()),
                (8, &air.tables[0]),
                (9, &air.tables[1]),
                (10, &air.tables[2]),
                (11, &air.tables[3]),
                (12, &**lut_sampler),
            )),
        );
        let depth_group = device.create_bind_group(
            "flat_air_depth_bind_group",
            &cache.get_bind_group_layout(&pipeline.depth),
            &BindGroupEntries::single(depth_view),
        );
        commands.entity(seer).insert(AirBindGroups {
            bound: now,
            air: air_group,
            depth: depth_group,
        });
    }
}

/// Copies the air a camera works out round an eye into the place it is kept in, once the
/// camera has worked it out.
fn keep_air(
    view: ViewQuery<AirKeeping>,
    kept: Res<KeptAirs>,
    pipeline: Option<Res<AirPipeline>>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (camera, atmosphere, settings, transform, lights) = view.into_inner();
    let Some(air) = kept.0.get(&camera) else {
        return;
    };
    let (Some(pipeline), Some(keeping)) = (pipeline, &air.keeping) else {
        return;
    };
    let Some(keep) = cache.get_compute_pipeline(pipeline.keeping) else {
        return;
    };
    let widest = air
        .sizes
        .0
        .max(air.sizes.1)
        .max(air.sizes.2)
        .max(air.sizes.3.xy());
    let mut pass = ctx
        .command_encoder()
        .begin_compute_pass(&ComputePassDescriptor {
            label: Some(KEEP_AIR),
            timestamp_writes: None,
        });
    pass.set_pipeline(keep);
    pass.set_bind_group(
        0,
        keeping,
        &[
            atmosphere.index(),
            settings.index(),
            transform.index(),
            lights.offset,
        ],
    );
    pass.dispatch_workgroups(
        widest.x.div_ceil(KEEPING_THREADS),
        widest.y.div_ceil(KEEPING_THREADS),
        1,
    );
}

fn draw_air(
    view: ViewQuery<AirView>,
    (pipeline, cache): (Option<Res<AirPipeline>>, Res<PipelineCache>),
    mut ctx: RenderContext,
) {
    let (camera, target, view_offset, bound, pipeline_id) = view.into_inner();
    if pipeline.is_none() {
        return;
    }
    let Some(render_pipeline) = cache.get_render_pipeline(pipeline_id.0) else {
        return;
    };
    let recorder = ctx.diagnostic_recorder();
    let recorder = recorder.as_deref();
    let span = recorder.map(|recorder| recorder.time_span(ctx.command_encoder(), AIR));
    let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
        label: Some(AIR),
        color_attachments: &[Some(target.get_color_attachment())],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    if let Some(viewport) = camera.viewport.as_ref() {
        pass.set_camera_viewport(viewport);
    }
    pass.set_render_pipeline(render_pipeline);
    pass.set_bind_group(0, &bound.air, &[view_offset.offset]);
    pass.set_bind_group(1, &bound.depth, &[]);
    pass.draw(0..3, 0..1);
    drop(pass);
    if let Some(span) = span {
        span.end(ctx.command_encoder());
    }
}
