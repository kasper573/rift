//! Bind groups kept while what they bind stands, and buffers written in place while their size
//! does, and only when what they hold changes. Making either every frame costs the frame the
//! making and the GPU's driver the letting go of the one before; a buffer written in place keeps
//! its bind groups, and only one made anew, as a buffer that grows is, takes new ones. And each
//! write costs a staging buffer of its own, made and let go.

use bevy::render::render_resource::encase::internal::WriteInto;
use bevy::render::render_resource::{
    BindGroup, BindGroupEntry, BindGroupLayout, BindingResource, Buffer, BufferInitDescriptor,
    BufferSize, BufferUsages, ShaderType, StorageBuffer, UniformBuffer,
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

/// A buffer and the bytes last written to it.
pub struct KeptBuffer {
    buffer: Buffer,
    contents: Vec<u8>,
}

impl KeptBuffer {
    /// `kept` holding `contents`: written over with them if it is their size and held others,
    /// else a buffer made of them, as `label` and `usage` say.
    pub fn holding(
        kept: Option<KeptBuffer>,
        device: &RenderDevice,
        queue: &RenderQueue,
        label: &'static str,
        usage: BufferUsages,
        contents: &[u8],
    ) -> KeptBuffer {
        match kept {
            Some(kept) if kept.contents == contents => kept,
            Some(mut kept) if kept.contents.len() == contents.len() => {
                queue.write_buffer(&kept.buffer, 0, contents);
                kept.contents.copy_from_slice(contents);
                kept
            }
            _ => KeptBuffer {
                buffer: device.create_buffer_with_data(&BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage: usage | BufferUsages::COPY_DST,
                }),
                contents: contents.to_vec(),
            },
        }
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }
}

/// Has `buffer` hold `value`, written only when it held another or nothing yet.
pub fn hold_uniform<T: ShaderType + WriteInto + PartialEq>(
    buffer: &mut UniformBuffer<T>,
    value: T,
    device: &RenderDevice,
    queue: &RenderQueue,
) {
    if buffer.buffer().is_none() || *buffer.get() != value {
        buffer.set(value);
        buffer.write_buffer(device, queue);
    }
}

/// Has `buffer` hold `value`, written only when it held another or nothing yet.
pub fn hold_storage<T: ShaderType + WriteInto + PartialEq>(
    buffer: &mut StorageBuffer<T>,
    value: T,
    device: &RenderDevice,
    queue: &RenderQueue,
) {
    if buffer.buffer().is_none() || *buffer.get() != value {
        buffer.set(value);
        buffer.write_buffer(device, queue);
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
