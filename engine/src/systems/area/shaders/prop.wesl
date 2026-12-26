// The header of a shader that draws a material of a prop: the prop's model is its mesh, as the
// game stands it in the world. The shader says where a vertex stands (`sway`, given where the
// model puts it in the world and its uv, with the weather the engine tells it of) and what
// colour a pixel is (`vfx`). Both read where the point lies in the model's own metres (`local`),
// where the prop stands (`origin`), how much it is grown (`size`), where a point of the model
// stands in the world as the prop stands, grown and turned (`in_world`), and the point's vertex
// colour (`tint`); a vertex also reads the ways the screen's right and up run in the world
// (`screen_right`, `screen_up`), to turn a card to face the camera. A pixel also reads the
// material lit (`sample`), the light falling there on a white face (`light`), the material's own
// colour unlit (`albedo`), the way its face turns (`normal`), the way to the eye (`toward_eye`)
// and where it lies in the world (`position`), where the weather's helpers tell how wet it
// lies (`wetness`) and how much of it lying snow hides (`snow_lying`, in `snow_color`). What
// `vfx` paints is fogged and finished like every pixel of the world, and the prop
// fades where it hides the camera's subject like everything else. Every prop is drawn from the
// arenas, each vertex passing on to the pixel where its instance stands, how much it is grown and
// how it is turned. For a view that tells what it points at, the pixel is the instance's id,
// drawn over the view's own depth, so it is written only where the view shows the instance; and
// for one that outlines instances, the sets holding it, wherever its shape lies, shown or hidden.
@if(PREPASS_PIPELINE)
import bevy_pbr::prepass::io::{Vertex, UncompressedVertex, VertexOutput, FragmentOutput};
@else
import bevy_pbr::render::forward_io::{Vertex, UncompressedVertex, VertexOutput, FragmentOutput};
import bevy_pbr::render::{mesh_functions, view_transformations::position_world_to_clip};
import bevy_pbr::render::mesh_view_bindings::view;
@if(PREPASS_PIPELINE)
import bevy_pbr::render::pbr_prepass_functions;
@if(PREPASS_PIPELINE)
import engine::core::render::world::prepass_write::prepass_output;
@else
import bevy_pbr::render::{pbr_fragment::pbr_input_from_standard_material, pbr_functions::{alpha_discard, main_pass_post_lighting_processing}};
@if(!PREPASS_PIPELINE)
import engine::core::render::world::shade::lighting;
@if(!PREPASS_PIPELINE)
import bevy_pbr::render::pbr_types::PbrInput;
@if(IMPOSTOR_BAKE)
import engine::core::render::world::gpu::impostor_bake::{BakeOutput, bake_clip, bake_right, bake_seen, bake_up, baked};

import engine::core::render::world::variety::varied;
import engine::core::render::world::clearing::{VEIL, VEIL_NEAREST};
import engine::core::render::world::gpu::instance::{
    clear_instance, placement, shown_of, turned, variety_of, world_of,
};
@if(!PREPASS_PIPELINE)
import engine::core::render::world::wear::worn;
@if(PICK)
import engine::core::render::world::gpu::instance::id_of;
@if(MARK)
import engine::core::render::world::gpu::instance::{mark_clip, marked, marks_of};

@if(PREPASS_PIPELINE)
import bevy_render::globals::Globals;
@else
import bevy_pbr::render::mesh_view_bindings::globals;
// The prepass binds the frame's globals right after the view, where the main pass binds them
// among the lights.
@if(PREPASS_PIPELINE)
@group(0) @binding(1) var<uniform> globals: Globals;

@group(3) @binding(101) var<uniform> params: Params;
@group(3) @binding(103) var<uniform> site: Site;

var<private> at_local: vec3<f32>;
var<private> stands: vec3<f32>;
var<private> grown: f32;
var<private> turning: vec4<f32>;
var<private> tinted: vec4<f32>;
var<private> lit: vec4<f32>;
var<private> shine: vec3<f32>;
var<private> own: vec4<f32>;
var<private> facing: vec3<f32>;
var<private> eye_way: vec3<f32>;
var<private> spot: vec3<f32>;
// How far the pixel's instance strays from its prop's colour; none where it isn't drawn lit.
var<private> variety: vec2<f32>;
// The cell of the atlas the vertex is baked into, when the shader bakes an impostor instead of
// drawing a frame.
@if(IMPOSTOR_BAKE)
var<private> bake_cell: u32;

fn local() -> vec3<f32> {
    return at_local;
}

fn origin() -> vec3<f32> {
    return stands;
}

fn size() -> f32 {
    return grown;
}

fn in_world(at: vec3<f32>) -> vec3<f32> {
    return stands + turned(turning, at * grown);
}

fn tint() -> vec4<f32> {
    return tinted;
}

fn screen_right() -> vec3<f32> {
    @if(IMPOSTOR_BAKE) {
        return bake_right(bake_cell);
    }
    @else {
        return normalize(view.world_from_view[0].xyz);
    }
}

fn screen_up() -> vec3<f32> {
    @if(IMPOSTOR_BAKE) {
        return bake_up(bake_cell);
    }
    @else {
        return normalize(view.world_from_view[1].xyz);
    }
}

fn sample(at: vec2<f32>) -> vec4<f32> {
    return lit;
}

fn light() -> vec3<f32> {
    return shine;
}

fn albedo() -> vec4<f32> {
    return own;
}

fn normal() -> vec3<f32> {
    return facing;
}

fn toward_eye() -> vec3<f32> {
    return eye_way;
}

fn position() -> vec3<f32> {
    return spot;
}

// Where `world` lies in the model's own metres for an instance standing at `place.xyz`, grown
// `place.w` times and turned by the quaternion `turn`.
fn stand(place: vec4<f32>, turn: vec4<f32>, world: vec3<f32>) {
    let offset = world - place.xyz;
    let axis = -turn.xyz;
    let unturned = offset + 2.0 * cross(axis, cross(axis, offset) + turn.w * offset);
    at_local = unturned / place.w;
    stands = place.xyz;
    grown = place.w;
    turning = turn;
}

// The vertex output of a prop, with where its instance stands and how far it shows.
struct PropOutput {
    @builtin(position) @invariant position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) world_normal: vec3<f32>,
    @if(!MARK)
    @location(2) uv: vec2<f32>,
    // Read at each of a pixel's samples, so a marked shape's cut-out edge covers the share of the
    // pixel it does.
    @if(MARK)
    @location(2) @interpolate(perspective, sample) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(5) @interpolate(flat) place: vec4<f32>,
    @location(6) @interpolate(flat) turn: vec4<f32>,
    @location(7) unclipped_depth: f32,
    // How far the instance shows, and how far it fades in.
    @location(8) @interpolate(flat) shown: vec2<f32>,
    @if(IMPOSTOR_BAKE)
    @location(9) @interpolate(flat) cell: u32,
    @if(PICK)
    @location(10) @interpolate(flat) id: u32,
    @if(MARK)
    @location(11) @interpolate(flat) marks: u32,
    @if(!PREPASS_PIPELINE && !IMPOSTOR_BAKE)
    @location(12) @interpolate(flat) variety: vec2<f32>,
}

// The vertex of the instance the command draws as its `instance_index`th, its normal and tangent
// turned as the instance is, bevy's mesh data read at the first entry, which stands for every
// instance alike.
@vertex
fn vertex(vertex_in: Vertex) -> PropOutput {
    @if(IMPOSTOR_BAKE) {
        bake_cell = vertex_in.instance_index;
    }
    let placed = placement(vertex_in.instance_index);
    var vertex: UncompressedVertex;
    vertex.instance_index = 0u;
    vertex.position = vertex_in.position;
    @if(VERTEX_UVS_A) {
        vertex.uv = vertex_in.uv;
    }
    @if(VERTEX_UVS_B) {
        vertex.uv_b = vertex_in.uv_b;
    }
    @if(VERTEX_NORMALS && (!PREPASS_PIPELINE || NORMAL_PREPASS_OR_DEFERRED_PREPASS)) {
        vertex.normal = turned(placed.turn, vertex_in.normal);
    }
    @if(VERTEX_TANGENTS && (!PREPASS_PIPELINE || NORMAL_PREPASS_OR_DEFERRED_PREPASS)) {
        vertex.tangent = vec4<f32>(turned(placed.turn, vertex_in.tangent.xyz), vertex_in.tangent.w);
    }
    @if(VERTEX_COLORS) {
        vertex.color = vertex_in.color;
    }
    let world = world_of(placed, vertex_in.position);
    let place = vec4<f32>(placed.at, placed.scale);
    stand(place, placed.turn, world);
    var out = prop_output(vertex_output(vertex, world), place, placed.turn, shown_of(vertex_in.instance_index));
    @if(!PREPASS_PIPELINE && !IMPOSTOR_BAKE) {
        out.variety = variety_of(vertex_in.instance_index);
    }
    @if(PICK) {
        out.id = id_of(vertex_in.instance_index);
    }
    @if(MARK) {
        out.marks = marks_of(vertex_in.instance_index);
        out.position = mark_clip(out.marks, out.world_position.xyz);
    }
    return out;
}

// The prop output of `out`, its instance standing at `place.xyz`, grown `place.w` times, turned
// by `turn` and showing as far as `shown` says.
fn prop_output(out: VertexOutput, place: vec4<f32>, turn: vec4<f32>, shown: vec2<f32>) -> PropOutput {
    var prop: PropOutput;
    prop.position = out.position;
    prop.world_position = out.world_position;
    @if(!PREPASS_PIPELINE || NORMAL_PREPASS_OR_DEFERRED_PREPASS) {
        prop.world_normal = out.world_normal;
    }
    @if(VERTEX_UVS_A) {
        prop.uv = out.uv;
    }
    @if(VERTEX_COLORS) {
        prop.color = out.color;
    }
    prop.place = place;
    prop.turn = turn;
    prop.shown = shown;
    @if(IMPOSTOR_BAKE) {
        prop.cell = bake_cell;
    }
    @if(PREPASS_PIPELINE && UNCLIPPED_DEPTH_ORTHO_EMULATION) {
        prop.unclipped_depth = out.unclipped_depth;
    }
    return prop;
}

// The vertex output bevy's functions read, of a prop's, its pixel standing where it says.
fn unpacked(prop: PropOutput) -> VertexOutput {
    stand(prop.place, prop.turn, prop.world_position.xyz);
    var out: VertexOutput;
    out.position = prop.position;
    out.world_position = prop.world_position;
    @if(!PREPASS_PIPELINE || NORMAL_PREPASS_OR_DEFERRED_PREPASS) {
        out.world_normal = prop.world_normal;
    }
    @if(VERTEX_UVS_A) {
        out.uv = prop.uv;
    }
    @if(VERTEX_COLORS) {
        out.color = prop.color;
    }
    @if(VERTEX_OUTPUT_INSTANCE_INDEX) {
        out.instance_index = 0u;
    }
    @if(PREPASS_PIPELINE && UNCLIPPED_DEPTH_ORTHO_EMULATION) {
        out.unclipped_depth = prop.unclipped_depth;
    }
    @if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS) {
        out.previous_world_position = prop.world_position;
    }
    return out;
}

// The vertex output of `vertex` standing at `placed` in the world, swayed.
fn vertex_output(vertex: UncompressedVertex, placed: vec3<f32>) -> VertexOutput {
    var out: VertexOutput;
    tinted = vec4<f32>(1.0);
    @if(VERTEX_UVS_A) {
        out.uv = vertex.uv;
    }
    @if(VERTEX_UVS_B) {
        out.uv_b = vertex.uv_b;
    }
    @if(VERTEX_COLORS) {
        tinted = vertex.color;
        out.color = vertex.color;
    }
    var uv = vec2<f32>(0.5);
    @if(VERTEX_UVS_A) {
        uv = vertex.uv;
    }
    read_weather();
    @if(IMPOSTOR_BAKE) {
        still_weather();
    }
    let world = vec4<f32>(sway(placed, uv), 1.0);
    out.world_position = world;
    @if(IMPOSTOR_BAKE) {
        out.position = bake_clip(bake_cell, world.xyz);
    }
    @else {
        out.position = position_world_to_clip(world.xyz);
    }
    @if(PREPASS_PIPELINE) {
        @if(UNCLIPPED_DEPTH_ORTHO_EMULATION) {
            out.unclipped_depth = out.position.z;
            out.position.z = min(out.position.z, 1.0);
        }
        @if(NORMAL_PREPASS_OR_DEFERRED_PREPASS && VERTEX_NORMALS) {
            out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex.instance_index);
        }
        @if(NORMAL_PREPASS_OR_DEFERRED_PREPASS && VERTEX_TANGENTS) {
            out.world_tangent = mesh_functions::mesh_tangent_local_to_world(mesh_functions::get_world_from_local(vertex.instance_index), vertex.tangent, vertex.instance_index);
        }
        @if(MOTION_VECTOR_PREPASS) {
            out.previous_world_position = world;
        }
    }
    @else {
        @if(VERTEX_NORMALS) {
            out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex.instance_index);
        }
        @if(VERTEX_TANGENTS) {
            out.world_tangent = mesh_functions::mesh_tangent_local_to_world(mesh_functions::get_world_from_local(vertex.instance_index), vertex.tangent, vertex.instance_index);
        }
    }
    @if(VERTEX_OUTPUT_INSTANCE_INDEX) {
        out.instance_index = vertex.instance_index;
    }
    return out;
}

@if(PICK)
@fragment
fn fragment(prop: PropOutput) -> @location(0) u32 {
    return prop.id;
}
@elif(MARK)
@fragment
fn fragment(prop: PropOutput) -> @location(0) vec4<f32> {
    pbr_prepass_functions::prepass_sample_color_and_alpha_discard(unpacked(prop));
    return marked(prop.marks);
}
@elif(PREPASS_PIPELINE && PREPASS_FRAGMENT)
@fragment
fn fragment(prop: PropOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    clear_instance(prop.position.xy, prop.world_position.xyz, prop.shown);
    return prepass_output(unpacked(prop), is_front);
}
@elif(PREPASS_PIPELINE)
@fragment
fn fragment(prop: PropOutput) {
    pbr_prepass_functions::prepass_sample_color_and_alpha_discard(unpacked(prop));
}
@elif(IMPOSTOR_BAKE)
@fragment
fn fragment(prop: PropOutput, @builtin(front_facing) is_front: bool) -> BakeOutput {
    let in = unpacked(prop);
    let pbr_input = prepare(in, is_front);
    shine = vec3<f32>(1.0);
    eye_way = bake_seen(prop.cell);
    read_weather();
    still_weather();
    return baked(vfx(uv_of(in)).rgb, false, facing, prop.position.z);
}
@else
@fragment
fn fragment(prop: PropOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    let kept = clear_instance(prop.position.xy, prop.world_position.xyz, prop.shown);
    var out: FragmentOutput;
    if VEIL_NEAREST {
        _ = prepare(unpacked(prop), is_front);
        return out;
    }
    variety = prop.variety;
    out = shade(unpacked(prop), is_front);
    if VEIL {
        out.color.a = kept;
    }
    return out;
}

// The pixel the shader paints, where `stand` has said its piece stands.
@if(!PREPASS_PIPELINE)
fn shade(in: VertexOutput, is_front: bool) -> FragmentOutput {
    let pbr_input = prepare(in, is_front);
    shine = lighting(pbr_input).rgb;
    lit = vec4<f32>(shine * lit.rgb, lit.a);
    read_weather();
    var out: FragmentOutput;
    out.color = main_pass_post_lighting_processing(pbr_input, vfx(uv_of(in)));
    return out;
}

// The pixel's piece as its material gives it, before its light: what `vfx` reads of it, and
// bevy's input for lighting a white face there, so the light alone is what `light` tells.
@if(!PREPASS_PIPELINE)
fn prepare(in: VertexOutput, is_front: bool) -> PbrInput {
    tinted = vec4<f32>(1.0);
    @if(VERTEX_COLORS) {
        tinted = in.color;
    }
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let worn_base = worn(alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    ), in);
    let base = vec4<f32>(varied(worn_base.rgb, variety), worn_base.a);
    own = vec4<f32>(base.rgb / max(tinted.rgb, vec3<f32>(0.001)), base.a);
    facing = pbr_input.N;
    eye_way = pbr_input.V;
    spot = in.world_position.xyz;
    lit = base;
    pbr_input.material.base_color = vec4<f32>(1.0, 1.0, 1.0, base.a);
    return pbr_input;
}

fn uv_of(in: VertexOutput) -> vec2<f32> {
    var uv = vec2<f32>(0.5);
    @if(VERTEX_UVS_A) {
        uv = in.uv;
    }
    return uv;
}

// Stills the weather, so a baked impostor shows the model at rest: no wind, no rain, no flash,
// nobody treading, and the time at its start.
@if(IMPOSTOR_BAKE)
fn still_weather() {
    weather.wind = vec2<f32>(0.0);
    weather.gusts = vec2<f32>(0.0);
    weather.time = 0.0;
    weather.treads = 0u;
    weather.rain = 0.0;
    weather.flash = 0.0;
    rain_most = vec2<f32>(0.0);
    snow_most = vec2<f32>(0.0);
}
