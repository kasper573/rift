//! The shadows the clouds cast, drawn by the GPU: in the frame the sheet of cloud lays them in
//! ([`CloudSheet::lay`]), before any view of it draws what the light falls on.

use std::sync::Arc;

use bevy::prelude::*;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::binding_types::{
    sampler, storage_buffer, storage_buffer_read_only, texture_2d,
};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayout, BindGroupLayoutEntries, Buffer, BufferDescriptor,
    BufferUsages, ComputePassDescriptor, ComputePipeline, PipelineCompilationOptions,
    PipelineLayoutDescriptor, RawComputePipelineDescriptor, RawFragmentState,
    RawRenderPipelineDescriptor, RawVertexState, RenderPassColorAttachment, RenderPassDescriptor,
    RenderPipeline, SamplerBindingType, ShaderModuleDescriptor, ShaderSource, ShaderStages,
    ShaderType, StorageBuffer, TextureSampleType,
};
use bevy::render::renderer::{
    RenderContext, RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue,
};
use bevy::render::texture::GpuImage;
use bevy::render::{Extract, ExtractSchedule, RenderApp, RenderStartup};

use super::clouds::{CloudSheet, LaidShadows, SHADOWS, SHADOWS_FORMAT, cloud_field};

pub struct CloudShadowsPlugin;

impl Plugin for CloudShadowsPlugin {
    fn build(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<ShadowsToDraw>()
            .add_systems(RenderStartup, make_pipeline)
            .add_systems(ExtractSchedule, take_laid)
            .add_systems(RenderGraph, draw_shadows.in_set(RenderGraphSystems::Begin));
    }
}

/// Shadows as the GPU draws them: where the field lies up the light's rays from the first corner of
/// the sheet they are drawn on, told from the render origin, and how far on that is at the end of
/// its first row and column; how much of the light a cloud takes that holds no water and one that
/// holds the most; from where to where, out from the sheet's middle, they even out to what they let
/// through together; and the field, as [`cloud_field`] reads it.
#[derive(ShaderType, Clone, Debug)]
pub struct CloudShadows {
    pub over: Vec2,
    pub across: Vec2,
    pub down: Vec2,
    pub shades: Vec2,
    pub evened: Vec2,
    pub cloud_tile: f32,
    pub cloud_softness: f32,
    pub cloud_edges: Vec4,
    pub cloud_reads: [Vec4; 10],
    pub cloud_swing: f32,
    pub cover_grid: Vec4,
    #[shader(size(runtime))]
    pub cover: Vec<Vec4>,
}

/// The shadows last laid, and whether they are yet to be drawn.
#[derive(Resource, Default)]
struct ShadowsToDraw {
    laid: Option<LaidShadows>,
    due: bool,
}

#[derive(Resource)]
struct ShadowsPipeline {
    field: BindGroupLayout,
    /// Sums up in `passed` what places spread over the sheet let through.
    sum_up: ComputePipeline,
    draw: RenderPipeline,
    passed: Buffer,
    /// `passed` as it is summed up, and as it is read then.
    summed: BindGroup,
    read: BindGroup,
}

/// How many places a side, spread over the sheet, tell what it lets through together, and how many
/// of them a side are worked out as a group.
const EVEN_SIDE: u32 = 256;
const EVEN_GROUP: u32 = 8;

fn make_pipeline(mut commands: Commands, device: Res<RenderDevice>) {
    let field = device.create_bind_group_layout(
        CLOUD_SHADOWS,
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE | ShaderStages::FRAGMENT,
            (
                storage_buffer_read_only::<CloudShadows>(false),
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
            ),
        ),
    );
    let code = format!(
        "const SIDE: f32 = {:?};\nconst EVEN_SIDE: u32 = {EVEN_SIDE};\n\
         const EVEN_GROUP: u32 = {EVEN_GROUP};\n{}\n{}",
        SHADOWS as f32,
        include_str!("cloud_shadows.wgsl"),
        cloud_field("shadows"),
    );
    let module = device.create_and_validate_shader_module(ShaderModuleDescriptor {
        label: Some(CLOUD_SHADOWS),
        source: ShaderSource::Wgsl(code.into()),
    });
    let passed = device.create_buffer(&BufferDescriptor {
        label: Some(CLOUD_SHADOWS),
        size: u32::min_size().get(),
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let holding = |entry| {
        let layout = device.create_bind_group_layout(CLOUD_SHADOWS, &[entry]);
        let entries = BindGroupEntries::single(passed.as_entire_binding());
        let bound = device.create_bind_group(CLOUD_SHADOWS, &layout, &entries);
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some(CLOUD_SHADOWS),
            bind_group_layouts: &[Some(&field), Some(&layout)],
            ..default()
        });
        (pipeline_layout, bound)
    };
    let summed = storage_buffer::<u32>(false).build(0, ShaderStages::COMPUTE);
    let (sum_layout, summed) = holding(summed);
    let read = storage_buffer_read_only::<u32>(false).build(0, ShaderStages::FRAGMENT);
    let (draw_layout, read) = holding(read);
    let sum_up = device.create_compute_pipeline(&RawComputePipelineDescriptor {
        label: Some(CLOUD_SHADOWS),
        layout: Some(&sum_layout),
        module: &module,
        entry_point: Some("sum_up"),
        compilation_options: PipelineCompilationOptions::default(),
        cache: None,
    });
    let draw = device.create_render_pipeline(&RawRenderPipelineDescriptor {
        label: Some(CLOUD_SHADOWS),
        layout: Some(&draw_layout),
        vertex: RawVertexState {
            module: &module,
            entry_point: Some("corner"),
            compilation_options: PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(RawFragmentState {
            module: &module,
            entry_point: Some("shadow"),
            compilation_options: PipelineCompilationOptions::default(),
            targets: &[Some(SHADOWS_FORMAT.into())],
        }),
        primitive: default(),
        depth_stencil: None,
        multisample: default(),
        multiview_mask: None,
        cache: None,
    });
    commands.insert_resource(ShadowsPipeline {
        field,
        sum_up,
        draw,
        passed,
        summed,
        read,
    });
}

fn take_laid(sheet: Extract<Option<Res<CloudSheet>>>, mut to_draw: ResMut<ShadowsToDraw>) {
    let laid = sheet.as_ref().and_then(|sheet| sheet.laid());
    let same = |was: &LaidShadows, now: &LaidShadows| {
        Arc::ptr_eq(&was.shadows, &now.shadows) && was.onto == now.onto
    };
    let drawn = match (&to_draw.laid, &laid) {
        (Some(was), Some(now)) => same(was, now),
        (_, None) => true,
        (None, Some(_)) => false,
    };
    to_draw.due |= !drawn;
    to_draw.laid = laid;
}

fn draw_shadows(
    mut to_draw: ResMut<ShadowsToDraw>,
    pipeline: Option<Res<ShadowsPipeline>>,
    images: Res<RenderAssets<GpuImage>>,
    queue: Res<RenderQueue>,
    mut ctx: RenderContext,
) {
    let (true, Some(laid), Some(pipeline)) = (to_draw.due, &to_draw.laid, pipeline) else {
        return;
    };
    let (Some(field), Some(onto)) = (images.get(laid.field), images.get(laid.onto)) else {
        return;
    };
    let device = ctx.render_device().clone();
    let mut told = StorageBuffer::from(&*laid.shadows);
    told.write_buffer(&device, &queue);
    let Some(told) = told.binding() else {
        return;
    };
    let bound = device.create_bind_group(
        CLOUD_SHADOWS,
        &pipeline.field,
        &BindGroupEntries::sequential((told, &field.texture_view, &field.sampler)),
    );
    let recorder = ctx.diagnostic_recorder();
    let recorder = recorder.as_deref();
    let span = recorder.map(|recorder| recorder.time_span(ctx.command_encoder(), CLOUD_SHADOWS));
    let encoder = ctx.command_encoder();
    encoder.clear_buffer(&pipeline.passed, 0, None);
    let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
        label: Some(CLOUD_SHADOWS),
        ..default()
    });
    pass.set_pipeline(&pipeline.sum_up);
    pass.set_bind_group(0, &bound, &[]);
    pass.set_bind_group(1, &pipeline.summed, &[]);
    let groups = EVEN_SIDE / EVEN_GROUP;
    pass.dispatch_workgroups(groups, groups, 1);
    drop(pass);
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some(CLOUD_SHADOWS),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: &onto.texture_view,
            depth_slice: None,
            resolve_target: None,
            ops: default(),
        })],
        ..default()
    });
    pass.set_pipeline(&pipeline.draw);
    pass.set_bind_group(0, &bound, &[]);
    pass.set_bind_group(1, &pipeline.read, &[]);
    pass.draw(0..3, 0..1);
    drop(pass);
    if let Some(span) = span {
        span.end(ctx.command_encoder());
    }
    to_draw.due = false;
}

const CLOUD_SHADOWS: &str = "cloud_shadows";
