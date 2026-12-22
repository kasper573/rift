import bevy_pbr::render::mesh_bindings::mesh;

import engine::core::render::world::clearing::{Clearing, PICTURE, VEIL, clear_at, dither};

// How a mesh's tag is laid out: its low bits how many of 255 pixels it drops for fading, the next
// how far of 255 it stands in the camera's subject's way, a bit for being left out of the
// camera's picture whole, and the bits over all those another's to read.
const FADE_BITS: u32 = 8u;
const CLEARS_SHIFT: u32 = 8u;
const LEFT_OUT: u32 = 65536u;
const LOOK_SHIFT: u32 = 17u;

@group(3) @binding(110) var<storage, read> clearing: Clearing;

// Drops the pixel `pixel`, its surface at `world`, as its mesh's tag says: as many of 255 pixels as
// it has faded, everywhere, by a dither the picture's settling over the frames blends into a
// plain translucency; and on the camera's picture, where it clears, what of it hides the
// camera's subject as far as it stands in their way, or all of it where it is left out. How much
// of it the clearing keeps.
fn thin(pixel: vec2<f32>, world: vec3<f32>, instance: u32) -> f32 {
    let tag = mesh[instance].tag;
    let dropped = tag & ((1u << FADE_BITS) - 1u);
    if dropped != 0u && dither(pixel) * 255.0 < f32(dropped) {
        discard;
    }
    if PICTURE && (tag & LEFT_OUT) != 0u {
        discard;
    }
    let in_the_way = f32((tag >> CLEARS_SHIFT) & 255u) / 255.0;
    return clear_at(pixel, world, clearing, in_the_way);
}
