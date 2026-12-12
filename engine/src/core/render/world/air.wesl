// The air over a flat world, laid over what a camera sees once its opaque world is drawn: the sky
// where nothing stands, and the air between the eye and whatever does, which hazes it and lights
// it with what the sun scatters on the way, as the air of a world whose ground lies level however
// far it runs. The air's own light is worked out round the eye by another camera, standing where
// the eye stands, over a round world (`group(0)`, the bindings of that camera's air as it last
// worked it out, with the eye's own view in place of that camera's): the sky as it shows from
// there holds for a flat world too, but a way through the air far along the ground would bend
// round that world and leave the sun under its horizon, so the air between the eye and the world
// is gathered here, along a straight way through air that thins only upward.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import bevy_pbr::atmosphere::{
    bindings::{atmosphere, atmosphere_transforms, view},
    functions::{
        sample_transmittance_lut, sample_sky_view_lut, sample_sun_radiance, sample_density_lut,
        sample_local_inscattering, direction_world_to_atmosphere, uv_to_ndc,
        ABSORPTION_DENSITY, SCATTERING_DENSITY,
    },
};

@if(DUAL_SOURCE_BLENDING)
enable dual_source_blending;

@group(1) @binding(0) var depth: texture_depth_2d;

// How many stretches the air between the eye and what it sees is gathered over at most, and how
// far into the air a way runs before it takes all of them: a nearer one takes its share of them,
// as the air changes little over a short way.
const STRETCHES: f32 = 12.0;
const STRETCHED: f32 = 20000.0;
// Where in each stretch the air is read, of the way from its near end to its far end: nearer the
// eye, where the light the stretch gives on is gathered most.
const READ_AT: f32 = 0.3;
// How little of what lies behind the air may still show before the rest of the way is left out.
const SEEN_THROUGH: f32 = 0.001;
const LEAST_THICKNESS: vec3<f32> = vec3(1e-12);
// The least height over the ground anything reads the air at, in the air's metres.
const LOWEST: f32 = 1.0;
// How much higher than the air's other camera an eye stands, in the air's metres, before it is
// higher at all: the two are told as how far each stands from the middle of a round world
// thousands of kilometres across, in single floats a metre or more apart there, and an eye a few
// metres over where the sky is worked out from sees the same sky.
const HIGHER: f32 = 16.0;

struct AirOutput {
    @if(DUAL_SOURCE_BLENDING)
    @location(0) @blend_src(0) light: vec4<f32>,
    @if(DUAL_SOURCE_BLENDING)
    @location(0) @blend_src(1) through: vec4<f32>,
    @else
    @location(0) light: vec4<f32>,
}

// The air's light along a way, and how much of each colour of what lies at its end shows
// through it.
struct Crossed {
    light: vec3<f32>,
    through: vec3<f32>,
}

@fragment
fn main(in: FullscreenVertexOutput) -> AirOutput {
    let seen = textureLoad(depth, vec2<i32>(in.position.xy), 0);
    let way = way_of(in.uv);
    let r = from_middle(view.world_position);
    var crossed: Crossed;
    if seen == 0.0 {
        crossed = sky_from(r, vec3(0.0, 1.0, 0.0), way);
    } else {
        let at = view.view_from_clip * vec4(uv_to_ndc(in.uv), seen, 1.0);
        crossed = level_air(r, way, length(at.xyz / at.w) * air_per_metre());
    }
    let light = crossed.light * view.exposure;
    @if(DUAL_SOURCE_BLENDING)
    return AirOutput(vec4(light, 0.0), vec4(crossed.through, 1.0));
    @if(!DUAL_SOURCE_BLENDING)
    return AirOutput(vec4(light, dot(crossed.through, vec3(1.0 / 3.0))));
}

// The sky the way `way` shows from `r` from the middle of the round world the air is worked out
// over, `up` there. From where the air's other camera worked it out, as it did. An eye drawn back
// higher than that camera stands sees the sky over its horizon as from where the camera stands,
// as a flat world has no empty space round it to darken it, and under its horizon the air it
// crosses down to the floor, past which no world lies.
fn sky_from(r: f32, up: vec3<f32>, way: vec3<f32>) -> Crossed {
    let worked = worked_from();
    if r <= worked + HIGHER {
        return sky(r, up, way);
    }
    if way.y >= 0.0 {
        return sky(worked, up, way);
    }
    return level_air(r, way, (r - atmosphere.inner_radius) / -way.y);
}

// How far from the middle of the round world the air's other camera stood as it worked the air
// out.
fn worked_from() -> f32 {
    return from_middle(atmosphere_transforms.world_from_atmosphere[3].xyz);
}

// How far over the middle of the round world the air is worked out over `at` stands, in the air's
// metres: its height over the air's floor, as a flat world's air lies level under every place.
// The air stands centred under the eye whose air it is worked out for, but the tables an eye
// reads are those its other camera last worked out, which may stand elsewhere along the ground,
// so only the height is told: what lies along the ground of the world's middle tells nothing of
// how high a place stands.
fn from_middle(at: vec3<f32>) -> f32 {
    return max((atmosphere.world_to_atmosphere * vec4(at, 1.0)).y, atmosphere.inner_radius);
}

// The sky the way `way` from `r` from the middle of the round world the air is worked out over,
// `up` there: the sky's light as the air's other camera worked it out, and the sun's disc dimmed
// by the air it shines through.
fn sky(r: f32, up: vec3<f32>, way: vec3<f32>) -> Crossed {
    let through = sample_transmittance_lut(r, dot(way, up));
    let light = sample_sky_view_lut(r, direction_world_to_atmosphere(way))
        + sample_sun_radiance(way) * through;
    return Crossed(light, through);
}

// The air along `way` for `reach` of the air's metres from `r` from the middle of the world: air
// lying level, thinning upward, under suns that stand as high over every place of it.
fn level_air(r: f32, way: vec3<f32>, reach: f32) -> Crossed {
    let floor = atmosphere.inner_radius;
    let high = r - floor;
    let top = atmosphere.outer_radius - floor;
    var crossed = Crossed(vec3(0.0), vec3(1.0));
    // The way runs through the air only below its top: from where it comes down into the air
    // when the eye stands over it, to where it climbs out of it.
    var enter = 0.0;
    var leave = reach;
    if high > top {
        if way.y >= 0.0 {
            return crossed;
        }
        enter = (high - top) / -way.y;
    }
    if way.y > 0.0 {
        leave = min(leave, max(top - high, 0.0) / way.y);
    }
    let span = leave - enter;
    if span <= 0.0 {
        return crossed;
    }
    let stretches = max(ceil(STRETCHES * saturate(span / STRETCHED)), 1.0);
    var near = enter;
    for (var stretch = 1.0; stretch <= stretches; stretch += 1.0) {
        // Shorter stretches near where the way enters the air, where its light is gathered most.
        let share = stretch / stretches;
        let far = enter + span * share * share;
        let along = mix(near, far, READ_AT);
        let at = vec3(0.0, floor + max(high + way.y * along, LOWEST), 0.0);
        let scattering = sample_density_lut(at.y, SCATTERING_DENSITY);
        let thickness = sample_density_lut(at.y, ABSORPTION_DENSITY) + scattering;
        let through = exp(-thickness * (far - near));
        let light = sample_local_inscattering(scattering, way, at);
        crossed.light += crossed.through * (light - light * through)
            / max(thickness, LEAST_THICKNESS);
        crossed.through *= through;
        near = far;
        if all(crossed.through < vec3(SEEN_THROUGH)) {
            break;
        }
    }
    return crossed;
}

// The way into the world a place on the eye's view looks, a unit vector.
fn way_of(uv: vec2<f32>) -> vec3<f32> {
    let near = view.view_from_clip * vec4(uv_to_ndc(uv), 1.0, 1.0);
    return normalize((view.world_from_view * vec4(near.xyz / near.w, 0.0)).xyz);
}

// How many of the air's metres a metre of the world stands for.
fn air_per_metre() -> f32 {
    return length(atmosphere.world_to_atmosphere[0].xyz);
}
