import bevy_pbr::render::mesh_bindings::mesh;

import engine::core::render::world::clearing::{PICTURE, clear_at, dither};

// How a mesh's tag is laid out: its low bits how many of 255 pixels it drops for fading, the bits
// over them how many it drops round the camera's subject for clearing out of its way, a bit for
// being left out of the camera's picture whole, and the bits over all those another's to read.
const FADE_BITS: u32 = 8u;
const CLEARED_SHIFT: u32 = 8u;
const LEFT_OUT: u32 = 65536u;
const LOOK_SHIFT: u32 = 17u;

// Where the camera's subject shows on the picture, and how many pixels round it a thing in the way
// clears.
@group(3) @binding(110) var<storage, read> circle: vec4<f32>;

// Drops the pixel as its mesh's tag says: as many of 255 pixels as it has faded, everywhere; and
// on the camera's picture, as far as it has cleared out of the camera's way in the circle round
// the subject, or all of it where it is left out. The dither that picks them is the clearing's,
// which the picture's settling over the frames blends into a plain translucency.
fn thin(pixel: vec2<f32>, instance: u32) {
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
        clear_at(pixel, 1.0 - f32(cleared) / 255.0, circle.xy, circle.z);
    }
}
