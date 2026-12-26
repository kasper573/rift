import engine::core::render::world::wear::worn;
import engine::core::render::world::variety::varied;
import bevy_pbr::render::{
    forward_io::VertexOutput,
    mesh_view_bindings::{lights, view},
    mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_VOLUMETRIC_BIT,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
    pbr_types::PbrInput,
};

// How brightly a glowing face shines, in candela per square metre: well over what the sun lights
// a white face to, so it blooms.
const GLOW_NITS: f32 = 3000.0;
// A vertex colour's alpha under this marks a face that glows with its own colour instead of being
// lit.
const GLOWING: f32 = 0.5;
// How much shorter than a unit the normal handed to Bevy's lighting is, see `lighting`.
const HAIR_SHORT: f32 = 0.999999;

// DEPRECATED: a temporary stand-in for Bevy's `apply_pbr_lighting`, to be deleted once
// https://github.com/bevyengine/bevy/pull/26335 ships in the Bevy this engine builds on; every
// world shader lights through it until then. Bevy takes pow(1 - N·V, 5) with N·V unclamped above,
// so a face turned square to the camera now and then rounds it past 1: a pow of a negative base is
// undefined in WGSL and comes out NaN, which bloom spreads into a flash over the screen. A normal a hair short of a unit keeps N·V
// under 1 and lights alike otherwise.
fn lighting(input: PbrInput) -> vec4<f32> {
    var shortened = input;
    shortened.N = input.N * HAIR_SHORT;
    return apply_pbr_lighting(shortened);
}

// The way toward the light that casts the world's shadows, the sun by day and the moon by night:
// of the sky's lights, the one whose shafts show in the air. Straight up where none shines.
// A fragment shader finds it once, before anything branches: llvmpipe faults reading the lights
// inside a branch that only some of a draw's pixels take.
fn caster_way() -> vec3<f32> {
    var way = vec3<f32>(0.0, 1.0, 0.0);
    for (var index = 0u; index < lights.n_directional_lights; index++) {
        let light = &lights.directional_lights[index];
        way = (*light).direction_to_light;
        if ((*light).flags & DIRECTIONAL_LIGHT_FLAGS_VOLUMETRIC_BIT) != 0u {
            break;
        }
    }
    return way;
}

// A pixel of a standard material lit, before the fog and finish every pixel of the world gets.
struct Lit {
    input: PbrInput,
    color: vec4<f32>,
}

// A pixel of a standard material in the world's light, or glowing with its own colour when its
// vertices say so, not yet fogged or finished.
fn lit(in: VertexOutput, is_front: bool) -> Lit {
    return lit_varied(in, is_front, vec2<f32>(0.0));
}

// Whether the vertices of a pixel mark it as glowing. Asked of them rather than of the material's
// colour, whose alpha `alpha_discard` makes whole once the pixel is kept.
fn glows(in: VertexOutput) -> bool {
    @if(VERTEX_COLORS) {
        return in.color.a < GLOWING;
    }
    return false;
}

// The light a glowing pixel of `color` sheds toward the eye, before the fog.
fn glow_of(color: vec3<f32>) -> vec3<f32> {
    return color * GLOW_NITS * view.exposure;
}

// `lit`, the material's colour strayed as an instance's `variety` says.
fn lit_varied(in: VertexOutput, is_front: bool, variety: vec2<f32>) -> Lit {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let worn_base = worn(alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    ), in);
    pbr_input.material.base_color = vec4<f32>(varied(worn_base.rgb, variety), worn_base.a);
    let base = pbr_input.material.base_color;
    var color: vec4<f32>;
    if glows(in) {
        pbr_input.material.base_color.a = 1.0;
        color = vec4<f32>(glow_of(base.rgb), 1.0);
    } else {
        color = lighting(pbr_input);
    }
    var out: Lit;
    out.input = pbr_input;
    out.color = color;
    return out;
}

// Drops the pixel where a standard material's picture is cut out, and lights nothing.
fn cut_out(in: VertexOutput, is_front: bool) {
    let pbr_input = pbr_input_from_standard_material(in, is_front);
    _ = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );
}

// A lit pixel fogged and finished the way every pixel of the world is.
fn finished(pixel: Lit) -> vec4<f32> {
    return main_pass_post_lighting_processing(pixel.input, pixel.color);
}

// The colour of a pixel of a standard material in the world's light, or glowing with its own
// colour when its vertices say so; fogged and finished the way every pixel of the world is.
fn lit_color(in: VertexOutput, is_front: bool) -> vec4<f32> {
    return finished(lit(in, is_front));
}

// `lit_color`, the material's colour strayed as an instance's `variety` says.
fn varied_lit_color(in: VertexOutput, is_front: bool, variety: vec2<f32>) -> vec4<f32> {
    return finished(lit_varied(in, is_front, variety));
}
