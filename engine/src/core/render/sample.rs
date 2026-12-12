//! What each frame costs where it is spent. The render world reports its own time and counts for
//! every frame it draws, by frame number; the GPU's time comes back through bevy's render
//! diagnostics a few frames later, each batch stamped with the number of the frame it measured, so
//! a frame's picture is whole once both have landed.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use bevy::core_pipeline::core_3d::{AlphaMask3d, Opaque3d, Transparent3d};
use bevy::diagnostic::{DiagnosticsStore, FrameCount};
use bevy::mesh::Indices;
use bevy::pbr::Shadow;
use bevy::prelude::*;
use bevy::render::diagnostic::{DiagnosticsRecorder, RecordDiagnostics, RenderDiagnosticsPlugin};
use bevy::render::mesh::RenderMesh;
use bevy::render::render_asset::{ExtractedAssets, prepare_assets};
use bevy::render::render_phase::{
    BinnedPhaseItem, BinnedRenderPhase, ViewBinnedRenderPhases, ViewSortedRenderPhases,
};
use bevy::render::render_resource::{
    Buffer, BufferDescriptor, BufferUsages, CachedPipelineState, PipelineCache, PipelineDescriptor,
};
use bevy::render::renderer::{
    PendingCommandBuffers, RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue,
};
use bevy::render::texture::GpuImage;
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::render::world::gpu::cull;
use crate::core::timeline;
use crate::core::units::{Bytes, Millis};

/// Measures every frame the renderer draws, for whoever reads [`RenderReports`] and
/// [`gpu_reports`] on the main world.
pub struct FrameSamplingPlugin;

impl Plugin for FrameSamplingPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(RenderDiagnosticsPlugin)
            .init_resource::<RenderReports>()
            .init_resource::<DrawnViews>()
            .init_resource::<GpuReportsRead>();
    }

    // The recorder the frame stamps go through exists only once the renderer does.
    fn finish(&self, app: &mut App) {
        let reports = app.world().resource::<RenderReports>().clone();
        let drawn = app.world().resource::<DrawnViews>().clone();
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .insert_resource(reports)
            .insert_resource(drawn)
            .init_resource::<RenderFrame>()
            .init_resource::<UploadedBytes>()
            .init_resource::<PipelinesTimed>()
            .add_systems(RenderStartup, make_stamp)
            .add_systems(
                Render,
                (
                    begin_render.before(RenderSystems::ExtractCommands),
                    count_uploads
                        .in_set(RenderSystems::PrepareAssets)
                        .before(prepare_assets::<RenderMesh>)
                        .before(prepare_assets::<GpuImage>),
                    count_draws
                        .after(RenderSystems::PrepareResourcesFlush)
                        .before(RenderSystems::Render),
                    end_render.in_set(RenderSystems::PostCleanup),
                    time_pipelines.in_set(RenderSystems::Cleanup),
                ),
            )
            .add_systems(RenderGraph, stamp_frame.in_set(RenderGraphSystems::Begin));
    }
}

/// When the render world first saw each pipeline of the cache, in the cache's order, none once its
/// making was noted, and how many it found waiting last.
#[derive(Resource, Default)]
struct PipelinesTimed {
    seen: Vec<Option<Instant>>,
    waiting: usize,
}

/// Notes on the program's timeline how long each pipeline took from when it was asked for until
/// the GPU had it, by its label and the shader its first stage runs: bevy makes a pipeline on a
/// thread of its own, linking and validating its shaders there before the driver compiles them.
fn time_pipelines(cache: Res<PipelineCache>, mut timed: ResMut<PipelinesTimed>) {
    let waiting = cache.waiting_pipelines().count();
    let count = cache.pipelines().count();
    if waiting == 0 && timed.waiting == 0 && count == timed.seen.len() {
        return;
    }
    timed.waiting = waiting;
    let now = Instant::now();
    timed.seen.resize(count, Some(now));
    for (pipeline, seen) in cache.pipelines().zip(timed.seen.iter_mut()) {
        let Some(since) = *seen else {
            continue;
        };
        let made = match pipeline.state {
            CachedPipelineState::Ok(_) => "made",
            CachedPipelineState::Err(_) => "refused",
            CachedPipelineState::Queued | CachedPipelineState::Creating(_) => continue,
        };
        let (kind, label, shader) = match &pipeline.descriptor {
            PipelineDescriptor::RenderPipelineDescriptor(descriptor) => {
                ("render", &descriptor.label, &descriptor.vertex.shader)
            }
            PipelineDescriptor::ComputePipelineDescriptor(descriptor) => {
                ("compute", &descriptor.label, &descriptor.shader)
            }
            PipelineDescriptor::MeshPipelineDescriptor(descriptor) => {
                ("mesh", &descriptor.label, &descriptor.mesh.shader)
            }
        };
        let shader = shader
            .path()
            .map_or_else(|| "a shader made in code".to_owned(), ToString::to_string);
        timeline::since(
            format!(
                "{kind} pipeline {made}: {} [{shader}]",
                label.as_deref().unwrap_or("unlabelled")
            ),
            since,
        );
        *seen = None;
    }
}

/// What the main world redid this frame for what it shows, counted by whoever does it: the vfx
/// materials painted anew, the bodies posed and the scenery's plans begun. A frame in which
/// nothing on screen changed counts none.
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct FrameWork {
    pub vfx_writes: u32,
    pub posed: u32,
    pub plans: u32,
}

/// Bytes the render world wrote to the GPU this frame on its own, beside the assets it prepared:
/// each writer adds what it wrote, and the frame's report takes it in.
#[derive(Resource, Default)]
pub struct UploadedBytes(pub u64);

/// What the render world measured of a frame, once it has drawn it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderReport {
    pub frame: u32,
    pub cpu_render_ms: Millis,
    pub draws: u32,
    pub instances: u32,
    pub upload_bytes: Bytes,
}

/// The render world's reports, in the order its frames finished, for the main world to take.
#[derive(Resource, Clone, Default)]
pub struct RenderReports(Arc<Mutex<Vec<RenderReport>>>);

impl RenderReports {
    pub fn take(&self) -> Vec<RenderReport> {
        std::mem::take(&mut *self.0.lock().expect("the render reports"))
    }
}

/// Whose eyes a view is: a camera's, or a light's, which draws what casts a shadow.
#[derive(
    Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum ViewsOf {
    Cameras,
    Lights,
}

impl ViewsOf {
    pub fn of(light: bool) -> ViewsOf {
        if light {
            ViewsOf::Lights
        } else {
            ViewsOf::Cameras
        }
    }
}

/// What the views of a kind drew of one kind of thing over a frame: how many views drew any, the
/// draws they issued, the triangles those came to where the render world knows them, and how many
/// of the things were tested against the views and how many drawn, where it knows that.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct ViewDrawn {
    pub views: ViewsOf,
    pub what: String,
    pub view_count: u32,
    pub draws: u32,
    pub triangles: u64,
    pub tested: u32,
    pub drawn: u32,
}

/// What every view drew, by whose views and what was drawn: counted by whoever draws it as the
/// render world prepares a frame, and kept whole of the latest frame for the main world to read.
#[derive(Resource, Clone, Default)]
pub struct DrawnViews(Arc<Mutex<DrawnFrames>>);

#[derive(Default)]
struct DrawnFrames {
    counting: Vec<ViewDrawn>,
    latest: Vec<ViewDrawn>,
}

/// What one view drew of one kind of thing, as whoever draws it counts it.
#[derive(Clone, Copy, Debug, Default)]
pub struct DrawnCount {
    pub draws: u32,
    pub triangles: u64,
    pub tested: u32,
    pub drawn: u32,
}

impl DrawnViews {
    /// Counts what one view of `views` drew of `what` this frame.
    pub fn count(&self, views: ViewsOf, what: &str, count: DrawnCount) {
        let mut frames = self.0.lock().expect("the drawn views");
        let at = match frames
            .counting
            .iter()
            .position(|drawn| drawn.views == views && drawn.what == what)
        {
            Some(at) => at,
            None => {
                frames.counting.push(ViewDrawn {
                    views,
                    what: what.to_owned(),
                    view_count: 0,
                    draws: 0,
                    triangles: 0,
                    tested: 0,
                    drawn: 0,
                });
                frames.counting.len() - 1
            }
        };
        let drawn = &mut frames.counting[at];
        drawn.view_count += 1;
        drawn.draws += count.draws;
        drawn.triangles += count.triangles;
        drawn.tested += count.tested;
        drawn.drawn += count.drawn;
    }

    /// What the views drew over the latest frame counted whole.
    pub fn latest(&self) -> Vec<ViewDrawn> {
        self.0.lock().expect("the drawn views").latest.clone()
    }

    fn end_frame(&self) {
        let mut frames = self.0.lock().expect("the drawn views");
        let mut counted = std::mem::take(&mut frames.counting);
        counted.sort_by(|a, b| (a.views, &a.what).cmp(&(b.views, &b.what)));
        frames.latest = counted;
    }
}

/// What the GPU measured of a frame: its passes' times, their sum, and the prop instances its
/// views drew, where any culled them.
#[derive(Clone, Debug, PartialEq)]
pub struct GpuReport {
    pub frame: u32,
    pub gpu_ms: Millis,
    pub passes: Vec<(String, Millis)>,
    pub props_drawn: Option<u32>,
    /// Those of them the camera views drew coarser than their size asked, for want of a model or
    /// an impostor still on its way.
    pub props_coarser: Option<u32>,
    /// The prop instances the lights' views drew into their shadow maps, where any culled them.
    pub props_cast: Option<u32>,
}

/// The GPU reports that have landed in the diagnostics since last asked.
pub fn gpu_reports(store: &DiagnosticsStore, read: &mut GpuReportsRead) -> Vec<GpuReport> {
    let Some(stamps) = store.get(&FRAME_STAMP_PATH) else {
        return Vec::new();
    };
    let batches: Vec<(Instant, u32)> = stamps
        .measurements()
        .filter(|stamp| read.0.is_none_or(|read| stamp.time > read))
        .map(|stamp| (stamp.time, stamp.value as u32))
        .collect();
    let Some((latest, _)) = batches.last() else {
        return Vec::new();
    };
    read.0 = Some(*latest);
    let counted = |name: &str, time: Instant| {
        let path = bevy::diagnostic::DiagnosticPath::from_components(["render", name]);
        store.get(&path).and_then(|drawn| {
            drawn
                .measurements()
                .filter(|measured| measured.time == time)
                .map(|measured| measured.value as u32)
                .reduce(|all, drawn| all + drawn)
        })
    };
    batches
        .into_iter()
        .map(|(time, frame)| {
            let passes: Vec<(String, Millis)> = store
                .iter()
                .filter(|diagnostic| {
                    let path = diagnostic.path().as_str();
                    path.starts_with("render/")
                        && path.ends_with("/elapsed_gpu")
                        && path.matches('/').count() == 2
                })
                .filter_map(|diagnostic| {
                    let pass = diagnostic.path().as_str();
                    let name = &pass["render/".len()..pass.len() - "/elapsed_gpu".len()];
                    let measured = diagnostic
                        .measurements()
                        .filter(|measurement| measurement.time == time)
                        .map(|measurement| measurement.value as f32)
                        .reduce(|all, pass| all + pass)?;
                    Some((name.to_owned(), Millis(measured)))
                })
                .collect();
            GpuReport {
                frame,
                gpu_ms: Millis(passes.iter().map(|(_, ms)| ms.0).sum()),
                passes,
                props_drawn: counted(cull::PROPS_DRAWN, time),
                props_coarser: counted(cull::PROPS_COARSER, time),
                props_cast: counted(cull::PROPS_CAST, time),
            }
        })
        .collect()
}

/// When the GPU reports were last read, so each batch is taken once.
#[derive(Resource, Default)]
pub struct GpuReportsRead(Option<Instant>);

const FRAME_STAMP: &str = "frame_number";

const FRAME_STAMP_PATH: bevy::diagnostic::DiagnosticPath =
    bevy::diagnostic::DiagnosticPath::const_new("render/frame_number");

#[derive(Resource, Default)]
struct RenderFrame {
    started: Option<Instant>,
    uploads: u64,
    draws: u32,
    instances: u32,
}

/// The number of the frame being drawn, for the diagnostics to read back with its GPU times.
#[derive(Resource)]
struct FrameStamp(Buffer);

fn make_stamp(mut commands: Commands, device: Res<RenderDevice>) {
    commands.insert_resource(FrameStamp(device.create_buffer(&BufferDescriptor {
        label: Some("frame stamp"),
        size: size_of::<u32>() as u64,
        usage: BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })));
}

fn begin_render(mut frame: ResMut<RenderFrame>) {
    *frame = RenderFrame {
        started: Some(Instant::now()),
        ..default()
    };
}

fn count_uploads(
    mut frame: ResMut<RenderFrame>,
    meshes: Option<Res<ExtractedAssets<RenderMesh>>>,
    images: Option<Res<ExtractedAssets<GpuImage>>>,
) {
    let meshes: u64 = meshes
        .iter()
        .flat_map(|meshes| meshes.extracted.iter())
        .map(|(_, mesh)| {
            let indices = match mesh.indices() {
                Some(Indices::U16(indices)) => indices.len() * size_of::<u16>(),
                Some(Indices::U32(indices)) => indices.len() * size_of::<u32>(),
                None => 0,
            };
            (mesh.get_vertex_buffer_size() + indices) as u64
        })
        .sum();
    let images: u64 = images
        .iter()
        .flat_map(|images| images.extracted.iter())
        .map(|(_, image)| image.data.as_ref().map_or(0, |data| data.len() as u64))
        .sum();
    frame.uploads += meshes + images;
}

fn count_draws(
    mut frame: ResMut<RenderFrame>,
    views: Res<DrawnViews>,
    opaque: Option<Res<ViewBinnedRenderPhases<Opaque3d>>>,
    alpha_mask: Option<Res<ViewBinnedRenderPhases<AlphaMask3d>>>,
    shadow: Option<Res<ViewBinnedRenderPhases<Shadow>>>,
    transparent: Option<Res<ViewSortedRenderPhases<Transparent3d>>>,
) {
    let mut counted = (0, 0);
    let mut add = |views_of: ViewsOf, what: &str, (draws, instances): (u32, u32)| {
        counted.0 += draws;
        counted.1 += instances;
        if draws > 0 {
            views.count(
                views_of,
                what,
                DrawnCount {
                    draws,
                    drawn: instances,
                    ..default()
                },
            );
        }
    };
    if let Some(opaque) = opaque {
        for phase in opaque.0.values() {
            add(ViewsOf::Cameras, "opaque phase", binned(phase));
        }
    }
    if let Some(alpha_mask) = alpha_mask {
        for phase in alpha_mask.0.values() {
            add(ViewsOf::Cameras, "alpha mask phase", binned(phase));
        }
    }
    if let Some(shadow) = shadow {
        for phase in shadow.0.values() {
            add(ViewsOf::Lights, "shadow phase", binned(phase));
        }
    }
    if let Some(transparent) = transparent {
        for phase in transparent.0.values() {
            let items = phase.items.len() as u32;
            add(ViewsOf::Cameras, "transparent phase", (items, items));
        }
    }
    frame.draws = counted.0;
    frame.instances = counted.1;
}

/// The draws and instances of a view's binned phase: a draw per bin of batchable meshes, and one
/// per mesh that batches with nothing.
fn binned<BPI: BinnedPhaseItem>(phase: &BinnedRenderPhase<BPI>) -> (u32, u32) {
    let mut draws = phase.batchable_meshes.len();
    let mut instances = phase
        .batchable_meshes
        .values()
        .map(|bin| bin.entities().len())
        .sum::<usize>();
    let single: usize = phase
        .unbatchable_meshes
        .values()
        .map(|bin| bin.entities.len())
        .chain(phase.non_mesh_items.values().map(|bin| bin.entities.len()))
        .sum();
    draws += single;
    instances += single;
    (draws as u32, instances as u32)
}

fn stamp_frame(
    recorder: Option<Res<DiagnosticsRecorder>>,
    stamp: Option<Res<FrameStamp>>,
    frame_count: Option<Res<FrameCount>>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut pending: ResMut<PendingCommandBuffers>,
) {
    let (Some(recorder), Some(stamp), Some(frame_count)) = (recorder, stamp, frame_count) else {
        return;
    };
    queue.write_buffer(&stamp.0, 0, &frame_count.0.to_le_bytes());
    let mut encoder = device.create_command_encoder(&default());
    recorder.record_u32(&mut encoder, &stamp.0.slice(..), FRAME_STAMP);
    pending.push_encoder(encoder, "frame stamp");
}

fn end_render(
    mut frame: ResMut<RenderFrame>,
    mut written: ResMut<UploadedBytes>,
    frame_count: Option<Res<FrameCount>>,
    reports: Res<RenderReports>,
    drawn: Res<DrawnViews>,
    mut rendered: Local<bool>,
) {
    if !std::mem::replace(&mut *rendered, true) {
        timeline::mark("first frame rendered");
    }
    drawn.end_frame();
    frame.uploads += std::mem::take(&mut written.0);
    let (Some(started), Some(frame_count)) = (frame.started.take(), frame_count) else {
        return;
    };
    reports
        .0
        .lock()
        .expect("the render reports")
        .push(RenderReport {
            frame: frame_count.0,
            cpu_render_ms: Millis(started.elapsed().as_secs_f32() * 1000.0),
            draws: frame.draws,
            instances: frame.instances,
            upload_bytes: Bytes(frame.uploads),
        });
}
