// Fog lying in banks on the ground, laid over what the camera sees, the sky included: thicker
// air, thickest at each bank's floor and thinning upward, so a pixel is fogged by how much of
// that air its line of sight crosses on the way to what it shows, and a hilltop rises out of a
// bank its foot stands in. The fog is lit by the sky it lies under, as the sky's picture shows
// it widely round the way looked, and by the sun and the moon, whose light it throws onward;
// under a dark sky, which has no light to give it, by the light each bank sheds itself.

import bevy_render::view::View;
import engine::core::render::world::sky_picture::sky_round;

struct HazeLight {
    toward: vec3<f32>,
    shed: vec3<f32>,
}

struct HazeBox {
    low: vec2<f32>,
    high: vec2<f32>,
    floor: f32,
    fall: f32,
    thickest: f32,
    edge: f32,
    glow: vec3<f32>,
}

struct Haze {
    lights: array<HazeLight, 2>,
    boxes: array<HazeBox, 32>,
    count: u32,
    under_sky: u32,
}

struct FullscreenVertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<uniform> haze: Haze;
@group(0) @binding(2) var depth: texture_depth_2d;
@group(0) @binding(3) var sky_picture: texture_2d<f32>;
@group(0) @binding(4) var sky_sampler: sampler;
// How far in from its sides each point of the box round a bank lies, in metres, a layer a bank.
@group(0) @binding(5) var shapes: texture_2d_array<f32>;
@group(0) @binding(6) var between: sampler;

const TAU: f32 = 6.2831855;
// The depth the sky is taken to lie at: far enough that a line of sight to it has left every
// bank it will ever leave.
const SKY_DEPTH: f32 = 1.0e-7;
// Less fog than this along a line of sight shows nothing.
const NO_FOG: f32 = 1.0e-4;
// How much of the light a droplet scatters goes on the way it came, -1 all back to 1 all on.
const ONWARD: f32 = 0.8;
// How far the way the fog reads the sky by is lifted off the horizon, as a share of the way's
// own length, and how coarse a size of the sky's picture it reads there: one whose pixels each
// span a good part of the sky.
const SKY_LIFT: f32 = 0.3;
const SKY_WIDELY: f32 = 4.5;
// The stretches a line of sight's way over a bank is gone along in: as many as tell one side of
// a bank from the next.
const STRETCHES: u32 = 16u;

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    if haze.count == 0u {
        discard;
    }
    let deep = max(textureLoad(depth, vec2<i32>(in.position.xy), 0), SKY_DEPTH);
    let clip = vec4<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0, deep, 1.0);
    let seen = view.world_from_clip * clip;
    let eye = view.world_position;
    let way = seen.xyz / seen.w - eye;
    var crossed = 0.0;
    var shed = vec3<f32>(0.0);
    for (var index = 0u; index < haze.count; index++) {
        let fog = fog_crossed(index, eye, way);
        crossed += fog;
        shed += haze.boxes[index].glow * fog;
    }
    if crossed < NO_FOG {
        discard;
    }
    let looking = normalize(way);
    var light = shed / crossed;
    if haze.under_sky != 0u {
        light += sky_round_about(looking);
    }
    for (var index = 0u; index < 2u; index++) {
        light += haze.lights[index].shed * thrown_on(dot(looking, haze.lights[index].toward));
    }
    let cover = 1.0 - exp(-crossed);
    return vec4<f32>(light * view.exposure * cover, cover);
}

// The fog of the `bank`th bank between the eye and the end of `way`. The way over the box round
// the bank is gone along in stretches, each short enough for the line to sink and to near the
// bank's sides evenly between its ends.
fn fog_crossed(bank: u32, eye: vec3<f32>, way: vec3<f32>) -> f32 {
    let air = haze.boxes[bank];
    let across = span(eye.x, way.x, air.low.x, air.high.x);
    let along = span(eye.z, way.z, air.low.y, air.high.y);
    let enter = max(max(across.x, along.x), 0.0);
    let leave = min(min(across.y, along.y), 1.0);
    if leave <= enter {
        return 0.0;
    }
    var last = crossing(bank, air, eye + way * enter);
    var crossed = 0.0;
    for (var stretch = 1u; stretch <= STRETCHES; stretch++) {
        let next = crossing(bank, air, eye + way * mix(enter, leave, f32(stretch) / f32(STRETCHES)));
        crossed += thick_between(last.falls, next.falls) * sides_between(last.inward, next.inward, air.edge);
        last = next;
    }
    return air.thickest * crossed * length(way) * (leave - enter) / f32(STRETCHES);
}

// Where a line of sight is on its way over a bank: how far in from the bank's sides, in metres, and
// how many times over the bank's air has fallen to a third (by e) that high.
struct Crossing {
    inward: f32,
    falls: f32,
}

fn crossing(bank: u32, air: HazeBox, at: vec3<f32>) -> Crossing {
    let points = f32(textureDimensions(shapes).x);
    let share = clamp((at.xz - air.low) / (air.high - air.low), vec2<f32>(0.0), vec2<f32>(1.0));
    // The box's corners lie in the middle of the shape's outermost points.
    let uv = (share * (points - 1.0) + 0.5) / points;
    var out: Crossing;
    out.inward = textureSampleLevel(shapes, between, uv, bank, 0.0).r;
    // Ground under the floor is taken to lie at it.
    out.falls = max(at.y - air.floor, 0.0) / air.fall;
    return out;
}

// How thick the air stands from where it has fallen `entered` times to where it has `left`, of its
// thickest, by the closed form of its fall.
fn thick_between(entered: f32, left: f32) -> f32 {
    let rise = left - entered;
    // A level line crosses air of one thickness, where the closed form divides by nothing.
    if abs(rise) > 1.0e-3 {
        return (exp(-entered) - exp(-left)) / rise;
    }
    return exp(-(entered + left) / 2.0);
}

// How thick a bank thinning over `thins` metres in from its sides stands between a point `a`
// metres in from them and one `b` metres in, of how thick it stands in its middle.
fn sides_between(a: f32, b: f32, thins: f32) -> f32 {
    let edge = max(thins, 1.0e-3);
    let low = min(a, b);
    let high = max(a, b);
    if low >= edge {
        return 1.0;
    }
    if high <= 0.0 {
        return 0.0;
    }
    if high - low < 1.0e-3 * edge {
        return clamp(low / edge, 0.0, 1.0);
    }
    return (thinned_under(high, edge) - thinned_under(low, edge)) / (high - low);
}

fn thinned_under(inward: f32, edge: f32) -> f32 {
    let thinned = clamp(inward, 0.0, edge);
    return thinned * thinned / (2.0 * edge) + max(inward - edge, 0.0);
}

// The share of the way from `start`, going `step` along, that lies between `low` and `high`.
fn span(start: f32, step: f32, low: f32, high: f32) -> vec2<f32> {
    if abs(step) < 1e-6 {
        if start >= low && start <= high {
            return vec2<f32>(0.0, 1.0);
        }
        return vec2<f32>(1.0, 0.0);
    }
    let a = (low - start) / step;
    let b = (high - start) / step;
    return vec2<f32>(min(a, b), max(a, b));
}

// The light of the sky round `looking`, in candela per square metre: the sky's picture read
// toward the way flattened to the horizon, at a size so coarse that a read takes in a wide
// stretch of sky and no cloud's outline shows in the fog it lights.
fn sky_round_about(looking: vec3<f32>) -> vec3<f32> {
    let middle = normalize(vec3<f32>(looking.x, SKY_LIFT, looking.z));
    return textureSampleLevel(sky_picture, sky_sampler, sky_round(middle), SKY_WIDELY).rgb;
}

// How much of a light a droplet throws toward the eye, looking `cosine` of the way toward the
// light.
fn thrown_on(cosine: f32) -> f32 {
    let bent = 1.0 + ONWARD * ONWARD - 2.0 * ONWARD * cosine;
    return (1.0 - ONWARD * ONWARD) / (2.0 * TAU * bent * sqrt(bent));
}
