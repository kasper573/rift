//! The draw path the world moves onto: what it draws lives on the GPU and is drawn indirectly,
//! queued straight into bevy's opaque, prepass and shadow phases with pipelines built on the mesh
//! pipeline's view layouts, so it is lit, shadowed, occluded and smoothed like every mesh.

pub mod arena;
pub mod canopy;
pub mod clearing;
pub mod clipmap;
pub mod cull;
pub mod draw;
pub mod grass;
pub mod impostor;
pub mod kept;
pub mod kind;
pub mod pick;
pub mod prop_draw;
pub mod residency;
mod shown;
pub mod slab;
pub mod surface;
pub mod upload;
