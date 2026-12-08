//! Bind groups kept while what they bind stands, and buffers written in place while their size
//! does. Making either every frame costs the frame the making and the GPU's driver the letting go
//! of the one before; a buffer written in place keeps its bind groups, and only one made anew, as
//! a buffer that grows is, takes new ones.

use bevy::render::render_resource::{
    BindGroup, BindGroupEntry, BindGroupLayout, BindingResource, Buffer, BufferInitDescriptor,
    BufferSize, BufferUsages,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};

/// A bind group and what it binds.
pub struct KeptBindGroup {
    bound: Vec<Bound>,
    group: BindGroup,
}

impl KeptBindGroup {
    /// `kept` if it binds `entries` on `layout`, else the group they make.
    pub fn kept_or_made(
        kept: Option<KeptBindGroup>,
        device: &RenderDevice,
        label: &'static str,
        layout: &BindGroupLayout,
        entries: &[BindGroupEntry<'_>],
    ) -> KeptBindGroup {
        let bound: Vec<Bound> = std::iter::once(Bound::Layout((**layout).clone()))
            .chain(entries.iter().map(Bound::of))
            .collect();
        match kept {
            Some(kept) if kept.bound == bound && !bound.contains(&Bound::Unknown) => kept,
            _ => KeptBindGroup {
                bound,
                group: device.create_bind_group(label, layout, entries),
            },
        }
    }

    pub fn group(&self) -> &BindGroup {
        &self.group
    }
}

/// `kept` with `contents` written over it if it is their size, else a buffer made of them, as
/// `label` and `usage` say.
pub fn written_in_place(
    kept: Option<Buffer>,
    device: &RenderDevice,
    queue: &RenderQueue,
    label: &'static str,
    usage: BufferUsages,
    contents: &[u8],
) -> Buffer {
    match kept {
        Some(kept) if kept.size() == contents.len() as u64 => {
            queue.write_buffer(&kept, 0, contents);
            kept
        }
        _ => device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some(label),
            contents,
            usage: usage | BufferUsages::COPY_DST,
        }),
    }
}

/// What a bind group binds at one of its bindings, each resource by its identity, which no other
/// resource shares while this one stands; and a kind of binding these don't tell apart, which
/// never matches.
#[derive(PartialEq)]
enum Bound {
    Layout(wgpu::BindGroupLayout),
    Buffers(u32, Vec<(wgpu::Buffer, u64, Option<BufferSize>)>),
    Samplers(u32, Vec<wgpu::Sampler>),
    Views(u32, Vec<wgpu::TextureView>),
    Unknown,
}

impl Bound {
    fn of(entry: &BindGroupEntry<'_>) -> Bound {
        let buffers = |bindings: &[wgpu::BufferBinding<'_>]| {
            bindings
                .iter()
                .map(|binding| (binding.buffer.clone(), binding.offset, binding.size))
                .collect()
        };
        match &entry.resource {
            BindingResource::Buffer(binding) => {
                Bound::Buffers(entry.binding, buffers(std::slice::from_ref(binding)))
            }
            BindingResource::BufferArray(bindings) => {
                Bound::Buffers(entry.binding, buffers(bindings))
            }
            BindingResource::Sampler(sampler) => {
                Bound::Samplers(entry.binding, vec![(*sampler).clone()])
            }
            BindingResource::SamplerArray(samplers) => Bound::Samplers(
                entry.binding,
                samplers.iter().map(|sampler| (*sampler).clone()).collect(),
            ),
            BindingResource::TextureView(view) => {
                Bound::Views(entry.binding, vec![(*view).clone()])
            }
            BindingResource::TextureViewArray(views) => Bound::Views(
                entry.binding,
                views.iter().map(|view| (*view).clone()).collect(),
            ),
            _ => Bound::Unknown,
        }
    }
}
