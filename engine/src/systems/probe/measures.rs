//! What a program measured of itself beside its frames: what it did since it started, what each of
//! its pools holds, what the GPU holds for it and which pictures it holds them for, how long each
//! of its systems ran, and what each of its views drew.

use std::collections::HashMap;

use bevy::diagnostic::FrameCount;
use bevy::prelude::*;
use bevy::render::renderer::RenderDevice;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::frames::ProbeSystemRuns;
use super::hitches::SystemTimes;
use crate::core::budget::{self, PoolHeld};
use crate::core::render::sample::{DrawnViews, ViewDrawn};
use crate::core::timeline::{self, Timeline};
use crate::core::units::Bytes;

/// What a program measured of itself, as it stands when asked.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ProbeMeasures {
    /// What the program did since it started.
    pub timeline: Timeline,
    /// What each pool of the program holds, and the most each held since the measures were last
    /// asked for.
    pub pools: Vec<PoolHeld>,
    /// What the program's allocator holds for everything allocated, pools and all, where it tells.
    pub heap: Option<Bytes>,
    /// What the GPU holds for the program's buffers and textures, by the label they were made
    /// under, the most first, where the GPU's allocator tells.
    pub gpu: Vec<GpuLabelHeld>,
    /// What the GPU's allocator has set aside for them, what it holds free among it included.
    pub gpu_reserved: Option<Bytes>,
    /// The pictures the program holds for the GPU to draw from, by where each comes from, the
    /// most first.
    pub pictures: Vec<PicturesHeld>,
    /// How many frames the program drew since the measures were last asked for.
    pub frames: u32,
    /// How long and how often each system, and every other span, ran over those frames, the
    /// longest first: none unless the measures asked for before these asked for systems.
    pub systems: Vec<ProbeSystemRuns>,
    /// What each view drew in each pass of the latest frame the render world counted.
    pub drawn: Vec<ViewDrawn>,
}

/// The buffers and textures the GPU holds that were made under one label.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct GpuLabelHeld {
    pub label: String,
    pub count: u32,
    pub bytes: Bytes,
}

/// The pictures a program holds from one source: the folder their files lie in, or for pictures
/// the program made itself, their size and format.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct PicturesHeld {
    pub from: String,
    pub count: u32,
    pub bytes: Bytes,
}

/// The frame the measures were last asked for on.
#[derive(Resource, Default)]
pub struct MeasuresAsked(u32);

/// The program's measures as they stand, every run of every system timed from now on where
/// `systems` asks for it.
pub fn measures(world: &mut World, systems: bool) -> ProbeMeasures {
    let frame = world.resource::<FrameCount>().0;
    let asked = std::mem::replace(
        &mut world.get_resource_or_insert_with(MeasuresAsked::default).0,
        frame,
    );
    let times = world.get_resource::<SystemTimes>().cloned();
    let ran = times
        .as_ref()
        .map(SystemTimes::take_every_run)
        .unwrap_or_default();
    if let Some(times) = &times {
        times.time_every_run(systems);
    }
    let (gpu, gpu_reserved) = gpu_held(world);
    ProbeMeasures {
        timeline: timeline::told(),
        pools: budget::pools(),
        heap: service::allocated_bytes().map(Bytes),
        gpu,
        gpu_reserved,
        pictures: pictures_held(world),
        frames: frame.wrapping_sub(asked),
        systems: ran,
        drawn: world
            .get_resource::<DrawnViews>()
            .map(DrawnViews::latest)
            .unwrap_or_default(),
    }
}

fn gpu_held(world: &World) -> (Vec<GpuLabelHeld>, Option<Bytes>) {
    let report = world
        .get_resource::<RenderDevice>()
        .and_then(|device| device.wgpu_device().generate_allocator_report());
    let Some(report) = report else {
        return (Vec::new(), None);
    };
    let mut by_label: HashMap<String, (u32, u64)> = HashMap::new();
    for allocation in report.allocations {
        let (count, bytes) = by_label.entry(allocation.name).or_default();
        *count += 1;
        *bytes += allocation.size;
    }
    let mut held: Vec<GpuLabelHeld> = by_label
        .into_iter()
        .map(|(label, (count, bytes))| GpuLabelHeld {
            label,
            count,
            bytes: Bytes(bytes),
        })
        .collect();
    held.sort_unstable_by(|a, b| b.bytes.0.cmp(&a.bytes.0).then(a.label.cmp(&b.label)));
    (held, Some(Bytes(report.total_reserved_bytes)))
}

fn pictures_held(world: &World) -> Vec<PicturesHeld> {
    let (Some(images), Some(server)) = (
        world.get_resource::<Assets<Image>>(),
        world.get_resource::<AssetServer>(),
    ) else {
        return Vec::new();
    };
    let mut by_source: HashMap<String, (u32, u64)> = HashMap::new();
    for (id, image) in images.iter() {
        let made = &image.texture_descriptor;
        let from = match server.get_path(id) {
            Some(path) => {
                let file = path.path();
                file.parent().unwrap_or(file).display().to_string()
            }
            None => format!(
                "made {}x{}x{} {:?}",
                made.size.width, made.size.height, made.size.depth_or_array_layers, made.format
            ),
        };
        let (across, down) = made.format.block_dimensions();
        let block = u64::from(made.format.block_copy_size(None).unwrap_or(0));
        let texels: u64 = (0..made.mip_level_count)
            .map(|level| {
                let size = made.size.mip_level_size(level, made.dimension);
                u64::from(size.width.div_ceil(across))
                    * u64::from(size.height.div_ceil(down))
                    * u64::from(size.depth_or_array_layers)
            })
            .sum();
        let (count, bytes) = by_source.entry(from).or_default();
        *count += 1;
        *bytes += texels * block;
    }
    let mut held: Vec<PicturesHeld> = by_source
        .into_iter()
        .map(|(from, (count, bytes))| PicturesHeld {
            from,
            count,
            bytes: Bytes(bytes),
        })
        .collect();
    held.sort_unstable_by(|a, b| b.bytes.0.cmp(&a.bytes.0).then(a.from.cmp(&b.from)));
    held
}
