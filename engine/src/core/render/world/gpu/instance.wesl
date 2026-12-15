// A prop drawn from the arenas: each instance a command draws is the culling kernel's, standing
// where its record says, turned about the up axis and grown by the scale the kernel drew it at,
// cleared where it hides the camera's subject when the kernel says it clears, and faded in as far
// as the kernel says where its model and its impostor give way to each other or it is lifted off.
// The model's vertices are the slab's, in the model's own metres.

import engine::core::render::world::variety::draws;
import engine::core::render::world::clearing::{Clearing, VEIL, clear_at, dither};
@if(MARK)
import bevy_pbr::render::mesh_view_bindings::view;

struct Instance {
    x: f32,
    y: f32,
    z: f32,
    yaw: f32,
    scale: f32,
    prop: u32,
    seed: u32,
    // Its chunk's anchor, by its place among `anchors`, which it stands east and south of.
    anchor: u32,
    // How far its up axis leans east and south once turned, as two signed normalized halves.
    lean: u32,
    // The part of a building it is or stands in: the building's place among its area's and one
    // in the upper bits, none for no building, and the storey in the lowest eight.
    housed: u32,
}

@group(2) @binding(100) var<storage, read> instances: array<Instance>;
// Where each chunk's anchor lies east and south of the views' origin.
@group(2) @binding(108) var<storage, read> anchors: array<vec2<f32>>;
// Each instance the commands draw, by its place among `instances`, its scale, whether it clears
// where it hides the camera's subject, and how far it fades in.
@group(2) @binding(101) var<storage, read> drawn: array<vec4<u32>>;

// A prop as the kernel reads it, for the sphere round its model and the box within it, and as
// the passes drawing its instances read it.
struct Prop {
    x: f32,
    y: f32,
    z: f32,
    radius: f32,
    extent: f32,
    first_part: u32,
    parts: u32,
    fades: u32,
    half_x: f32,
    half_y: f32,
    half_z: f32,
    impostor_command: u32,
    proxy_command: u32,
    // How translucent its materials are at most, which lights its leaves from behind as the
    // model's are lit.
    translucency: f32,
    // How far its instances vary in brightness, as a share of its own, and in hue, in radians,
    // either way.
    brightness: f32,
    hue: f32,
}

@group(2) @binding(103) var<storage, read> props: array<Prop>;

@group(2) @binding(102) var<uniform> clearing: Clearing;

// The slot of the instances' scenery among those the view draws, while the instances write their
// ids for a view that tells what it points at.
@if(PICK)
@group(2) @binding(106) var<uniform> slot: u32;

// The sets of outlined instances each of the arena's instances is in, two bits an instance, the
// first set's lower: while the instances of the sets draw their whole shapes for a view that
// outlines them, on several samples a pixel. An instance past the end is in neither.
@if(MARK)
@group(2) @binding(107) var<storage, read> marks: array<u32>;

// The sets holding the instance a command draws as its `index`th.
@if(MARK)
fn marks_of(index: u32) -> u32 {
    let instance = drawn[index].x;
    let word = instance >> 4u;
    if word >= arrayLength(&marks) {
        return 0u;
    }
    return (marks[word] >> ((instance & 15u) * 2u)) & 3u;
}

// Where a point at `world` of an instance the sets `held` hold shows on the picture: nowhere for
// an instance in neither, and without the jitter the view is drawn with from frame to frame, as
// the outline is laid over the picture the frames have settled into.
@if(MARK)
fn mark_clip(held: u32, world: vec3<f32>) -> vec4<f32> {
    if held == 0u {
        return vec4<f32>(0.0);
    }
    return view.unjittered_clip_from_world * vec4<f32>(world, 1.0);
}

// What a pixel of an instance the sets `held` hold writes: each set its own channel.
@if(MARK)
fn marked(held: u32) -> vec4<f32> {
    return vec4<f32>(f32(held & 1u), f32((held >> 1u) & 1u), 0.0, 1.0);
}

// The id of the instance a command draws as its `index`th: its place among the arena's plus one,
// under its scenery's slot, so 0 is nothing.
@if(PICK)
fn id_of(index: u32) -> u32 {
    return (slot << 24u) | (drawn[index].x + 1u);
}

// Where an instance stands: its place, the quaternion it is turned by, and its size.
struct Placement {
    at: vec3<f32>,
    turn: vec4<f32>,
    scale: f32,
}

// Where the instance a command draws as its `index`th stands.
fn placement(index: u32) -> Placement {
    let listed = drawn[index];
    let instance = instances[listed.x];
    let offset = anchors[instance.anchor];
    return Placement(
        vec3<f32>(instance.x + offset.x, instance.y, instance.z + offset.y),
        turn_of(instance),
        bitcast<f32>(listed.y),
    );
}

// The seed of the instance a command draws as its `index`th.
fn seed_of(index: u32) -> u32 {
    return instances[drawn[index].x].seed;
}

// The prop of the instance a command draws as its `index`th, by its place among the table's.
fn prop_of(index: u32) -> u32 {
    return instances[drawn[index].x].prop;
}

// How far the instance a command draws as its `index`th strays from its prop's colour: the
// share its brightness is scaled by and the angle its hue is turned by, two draws of its seed
// each within what its prop allows either way.
fn variety_of(index: u32) -> vec2<f32> {
    let prop = props[prop_of(index)];
    return draws(seed_of(index)) * vec2<f32>(prop.brightness, prop.hue);
}

// Whether the instance a command draws as its `index`th clears where it hides the camera's
// subject, 1 or 0, and how far it fades in.
fn shown_of(index: u32) -> vec2<f32> {
    let listed = drawn[index];
    return vec2<f32>(bitcast<f32>(listed.z), f32(listed.w) / 65535.0);
}

// Drops the pixel at `pixel` of an instance's model, its surface at `world`, as `shown_of` says
// in `shown`: the share of it not yet faded in, and where it clears, what of it hides the subject;
// how much of it the clearing keeps.
fn clear_instance(pixel: vec2<f32>, world: vec3<f32>, shown: vec2<f32>) -> f32 {
    if dither(pixel) >= shown.y {
        discard;
    }
    return cleared_instance(pixel, world, shown);
}

// Drops the pixel at `pixel` of an instance's impostor, its surface at `world`, as
// `clear_instance` drops its model's: the pixels the model keeps while the two fade into each
// other are the ones the impostor drops, so no pixel of the band shows both or neither.
fn clear_impostor(pixel: vec2<f32>, world: vec3<f32>, shown: vec2<f32>) -> f32 {
    if 1.0 - dither(pixel) > shown.y {
        discard;
    }
    return cleared_instance(pixel, world, shown);
}

// How much of the pixel `pixel` of an instance, its surface at `world`, the clearing keeps where
// `shown` says it clears; the clearing's veil draws nothing of one that doesn't.
fn cleared_instance(pixel: vec2<f32>, world: vec3<f32>, shown: vec2<f32>) -> f32 {
    if shown.x > 0.0 {
        return clear_at(pixel, world, clearing);
    }
    if VEIL {
        discard;
    }
    return 1.0;
}

// The quaternion an instance is turned by: about the up axis by its yaw, then along the shortest
// arc that leans its up axis as its record says.
fn turn_of(instance: Instance) -> vec4<f32> {
    let half = 0.5 * instance.yaw;
    let lean = unpack2x16snorm(instance.lean);
    let up = vec3<f32>(lean.x, sqrt(max(1.0 - dot(lean, lean), 0.0)), lean.y);
    let tilt = normalize(vec4<f32>(up.z, 0.0, -up.x, 1.0 + up.y));
    let yaw = vec4<f32>(0.0, sin(half), 0.0, cos(half));
    return vec4<f32>(tilt.w * yaw.xyz + yaw.w * tilt.xyz + cross(tilt.xyz, yaw.xyz), tilt.w * yaw.w - dot(tilt.xyz, yaw.xyz));
}

// `way` turned by the quaternion `turn`.
fn turned(turn: vec4<f32>, way: vec3<f32>) -> vec3<f32> {
    return way + 2.0 * cross(turn.xyz, cross(turn.xyz, way) + turn.w * way);
}

// Where a point of the model at `local` stands in the world, for an instance standing at `placed`.
fn world_of(placed: Placement, local: vec3<f32>) -> vec3<f32> {
    return placed.at + turned(placed.turn, local * placed.scale);
}
