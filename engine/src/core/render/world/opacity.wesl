import bevy_pbr::render::mesh_bindings::mesh;

import engine::core::render::world::clearing::{Clearing, PICTURE, clear_at, dither};

// How a mesh's tag is laid out: its low bits how many of 255 pixels it drops for fading, the bits
// over them how many it drops round the camera's subject for clearing out of its way, a bit for
// being left out of the camera's picture whole, and the bits over all those another's to read.
const FADE_BITS: u32 = 8u;
const CLEARED_SHIFT: u32 = 8u;
const LEFT_OUT: u32 = 65536u;
const LOOK_SHIFT: u32 = 17u;

@group(3) @binding(110) var<storage, read> clearing: Clearing;

// Drops the pixel `pixel`, its surface at `world`, as its mesh's tag says: as many of 255 pixels as
// it has faded, everywhere; and on the camera's picture, as far as it has cleared where it is in
// the way of the camera's subject, or all of it where it is left out. The dither that picks them is the clearing's,
// which the picture's settling over the frames blends into a plain translucency.
fn thin(pixel: vec2<f32>, world: vec3<f32>, instance: u32) {
    let tag = mesh[instance].tag;
    let dropped = tag & ((1u << FADE_BITS) - 1u);
    if dropped != 0u && dither(pixel) * 255.0 < f32(dropped) {
        discard;
    }
    if PICTURE && (tag & LEFT_OUT) != 0u {
        discard;
    }
    let cleared = (tag >> CLEARED_SHIFT) & ((1u << FADE_BITS) - 1u);
    if cleared != 0u {
        clear_at(pixel, world, 1.0 - f32(cleared) / 255.0, clearing);
    }
}
