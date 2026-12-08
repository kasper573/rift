//! The air over a flat world as a camera sees it: the sky where nothing stands, and the air between
//! the eye and whatever does, which hazes it and lights it with what the sun scatters on the way.
//!
//! The renderer's atmosphere lies round a world of its own, so the ground far along a flat world
//! would bend down round it, and the sun stand under its horizon there. It works the air's light
//! out round the eye of another camera, standing where the eye stands ([`FlatAir::from`]): the
//! sky, the air's light on the world from above, and how much of the sun gets through the air to
//! each height. The camera that sees through the air reads those and gathers the air between the
//! eye and the world itself, along a straight way through air that lies level everywhere and
//! thins upward, so the sun stands as high over every place however far the ground runs.

use bevy::camera::visibility::VisibilitySystems;
use bevy::core_pipeline::core_3d::main_transparent_pass_3d;
use bevy::core_pipeline::{Core3d, Core3dSystems, FullscreenShader};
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
    sampler, texture_2d, texture_3d, texture_depth_2d, uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, BlendComponent,
    BlendFactor, BlendOperation, BlendState, CachedRenderPipelineId, ColorTargetState, ColorWrites,
    FragmentState, PipelineCache, RenderPassDescriptor, RenderPipelineDescriptor,
    SamplerBindingType, ShaderStages, TextureFormat, TextureSampleType,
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
/// of the camera `from`, which stands where it stands, over `air`, the round air it works it out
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
            .add_systems(Render, queue_pipelines.in_set(RenderSystems::Queue))
            .add_systems(
                Core3d,
                // After the waters, which write the depth of their surface for the air to lie
                // on it.
                draw_air
                    .after(main_transmissive_pass_3d)
                    .before(main_transparent_pass_3d)
                    .in_set(Core3dSystems::MainPass),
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

/// Stands every camera the air is worked out round where the eye it works it out for stands, and
/// the round air it works it out over centred under the eye, in the frame the eye is drawn: once
/// every transform is propagated, so however late in the frame the eye is placed, its air is
/// never worked out where it stood a frame before, nor seen from the side of a round air still
/// standing under where it stood.
fn stand_air_cameras(hung: Query<&ChildOf>, mut placed: ParamSet<AirPlaces>) {
    let eyes: Vec<(FlatAir, Vec3)> = (placed.p0().iter())
        .map(|(air, eye)| (*air, eye.translation()))
        .collect();
    for (air, eye) in eyes {
        stand(&hung, &mut placed, air.from, |_| eye);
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
    eye: BindGroupLayoutDescriptor,
    shader: Handle<Shader>,
    both_ways: bool,
}

#[derive(Component, Clone, Copy)]
struct AirPipelineId(CachedRenderPipelineId);

type AirView = (
    &'static ExtractedCamera,
    &'static ViewTarget,
    &'static ViewUniformOffset,
    &'static ViewDepthStencilTexture,
    &'static AirFrom,
    &'static AirPipelineId,
);

/// What the camera working the air out holds of it, as the renderer's own sky reads it.
type WorkedAir = (
    &'static ExtractedAtmosphere,
    &'static AtmosphereTextures,
    &'static DynamicUniformIndex<GpuAtmosphere>,
    &'static DynamicUniformIndex<GpuAtmosphereSettings>,
    &'static AtmosphereTransformsOffset,
    &'static ViewUniformOffset,
    &'static ViewLightsUniformOffset,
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

fn start_pipeline(mut commands: Commands, assets: Res<AssetServer>, device: Res<RenderDevice>) {
    let lut = || texture_2d(TextureSampleType::default());
    commands.insert_resource(AirPipeline {
        // As the renderer's own sky binds its air.
        air: BindGroupLayoutDescriptor::new(
            "flat_air_bind_group_layout",
            &BindGroupLayoutEntries::with_indices(
                ShaderStages::FRAGMENT,
                (
                    (0, uniform_buffer::<GpuAtmosphere>(true)),
                    (1, uniform_buffer::<GpuAtmosphereSettings>(true)),
                    (2, uniform_buffer::<AtmosphereTransform>(true)),
                    (3, uniform_buffer::<ViewUniform>(true)),
                    (4, uniform_buffer::<GpuLights>(true)),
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
        eye: BindGroupLayoutDescriptor::new(
            "flat_air_eye_bind_group_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (uniform_buffer::<ViewUniform>(true), texture_depth_2d()),
            ),
        ),
        shader: bevy::asset::load_embedded_asset!(assets.as_ref(), "air.wesl"),
        both_ways: device
            .features()
            .contains(WgpuFeatures::DUAL_SOURCE_BLENDING),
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
                layout: vec![pipeline.air.clone(), pipeline.eye.clone()],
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

fn draw_air(
    view: ViewQuery<AirView>,
    airs: Query<WorkedAir>,
    (pipeline, cache): (Option<Res<AirPipeline>>, Res<PipelineCache>),
    (view_uniforms, lights): (Res<ViewUniforms>, Res<LightMeta>),
    (atmospheres, settings, transforms): (
        Res<ComponentUniforms<GpuAtmosphere>>,
        Res<ComponentUniforms<GpuAtmosphereSettings>>,
        Res<AtmosphereTransforms>,
    ),
    (media, medium_sampler, lut_sampler): (
        Res<RenderAssets<GpuScatteringMedium>>,
        Res<ScatteringMediumSampler>,
        Res<AtmosphereSampler>,
    ),
    mut ctx: RenderContext,
) {
    let (camera, target, view_offset, depth, from, pipeline_id) = view.into_inner();
    let Ok((atmosphere, luts, atmosphere_index, settings_index, transform, air_view, air_lights)) =
        airs.get(from.0)
    else {
        return;
    };
    let (Some(pipeline), Some(medium)) = (pipeline, media.get(atmosphere.medium)) else {
        return;
    };
    let (
        Some(atmosphere_binding),
        Some(settings_binding),
        Some(transform_binding),
        Some(view_binding),
        Some(lights_binding),
    ) = (
        atmospheres.binding(),
        settings.binding(),
        transforms.uniforms().binding(),
        view_uniforms.uniforms.binding(),
        lights.view_gpu_lights.binding(),
    )
    else {
        return;
    };
    let Some(depth_view) = depth.attachment.depth_stencil_views().depth_only_view() else {
        return;
    };
    let Some(render_pipeline) = cache.get_render_pipeline(pipeline_id.0) else {
        return;
    };
    let air = ctx.render_device().create_bind_group(
        "flat_air_bind_group",
        &cache.get_bind_group_layout(&pipeline.air),
        &BindGroupEntries::with_indices((
            (0, atmosphere_binding),
            (1, settings_binding),
            (2, transform_binding),
            (3, view_binding.clone()),
            (4, lights_binding),
            (5, &medium.density_lut_view),
            (6, &medium.scattering_lut_view),
            (7, medium_sampler.sampler()),
            (8, &luts.transmittance_lut.default_view),
            (9, &luts.multiscattering_lut.default_view),
            (10, &luts.sky_view_lut.default_view),
            (11, &luts.aerial_view_lut.default_view),
            (12, &**lut_sampler),
        )),
    );
    let eye = ctx.render_device().create_bind_group(
        "flat_air_eye_bind_group",
        &cache.get_bind_group_layout(&pipeline.eye),
        &BindGroupEntries::sequential((view_binding, depth_view)),
    );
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
    pass.set_bind_group(
        0,
        &air,
        &[
            atmosphere_index.index(),
            settings_index.index(),
            transform.index(),
            air_view.offset,
            air_lights.offset,
        ],
    );
    pass.set_bind_group(1, &eye, &[view_offset.offset]);
    pass.draw(0..3, 0..1);
    drop(pass);
    if let Some(span) = span {
        span.end(ctx.command_encoder());
    }
}

const AIR: &str = "flat_air";
