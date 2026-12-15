import bevy_pbr::render::mesh_bindings::mesh;

import engine::core::render::world::clearing::{Clearing, PICTURE, VEIL, clear_at, dither};

// How a mesh's tag is laid out: its low bits how many of 255 pixels it drops for fading, a bit for
// clearing where it hides the camera's subject, a bit for being left out of the camera's picture
// whole, and the bits over all those another's to read.
const FADE_BITS: u32 = 8u;
const CLEARS: u32 = 256u;
const LEFT_OUT: u32 = 512u;
const LOOK_SHIFT: u32 = 10u;

@group(3) @binding(110) var<storage, read> clearing: Clearing;

// Drops the pixel `pixel`, its surface at `world`, as its mesh's tag says: as many of 255 pixels as
// it has faded, everywhere, by a dither the picture's settling over the frames blends into a
// plain translucency; and on the camera's picture, where it clears, what of it hides the
// camera's subject, or all of it where it is left out. How much of it the clearing keeps; the
// clearing's veil draws nothing of a mesh that doesn't clear.
fn thin(pixel: vec2<f32>, world: vec3<f32>, instance: u32) -> f32 {
    let tag = mesh[instance].tag;
    let dropped = tag & ((1u << FADE_BITS) - 1u);
    if dropped != 0u && dither(pixel) * 255.0 < f32(dropped) {
        discard;
    }
    if PICTURE && (tag & LEFT_OUT) != 0u {
        discard;
    }
    if (tag & CLEARS) != 0u {
        return clear_at(pixel, world, clearing);
    }
    if VEIL {
        discard;
    }
    return 1.0;
}
