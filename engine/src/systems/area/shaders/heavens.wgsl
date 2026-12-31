// The heavens as a shader under the open sky reads them: the light the world is lit by, the moon
// and the night, and the field of cloud drifting over the area, which holds water and rains.

@group(3) @binding(103) var<storage, read> heavens: Heavens;
@group(3) @binding(104) var cloud_picture: texture_2d<f32>;
@group(3) @binding(105) var cloud_sampler: sampler;

struct Heavens {
    toward: vec3<f32>,
    shining: f32,
    color: vec4<f32>,
    moon: vec3<f32>,
    night: f32,
    sun: vec3<f32>,
    sun_color: vec4<f32>,
    turned: mat3x3<f32>,
    twinkling: f32,
    moon_size: f32,
    air: array<vec4<f32>, AIR_WAYS>,
    cloud_base: f32,
    cloud_afar: f32,
    origin: vec2<f32>,
    cloud_tile: f32,
    drift: vec2<f32>,
    // Where in the noise cloud begins under a clear sky and under a full cover, in x and y, and
    // where cloud begins holding water when none of it does and when most does, in z and w.
    cloud_edges: vec4<f32>,
    cloud_softness: f32,
    // The field's reads, two to a read: its turn and scale by columns, then where it reads the
    // render origin; and how far the broad noise's swells move where cloud begins.
    cloud_reads: array<vec4<f32>, 10>,
    cloud_swing: f32,
    rain_lean: vec2<f32>,
    // How cloud covers the sky over the ground: a grid of points, the first's place from the
    // render origin in xy, how far apart they lie in z and how many to a row in w; and each
    // point's cover and how much of its cloud holds water, in x and y, row by row.
    cover_grid: vec4<f32>,
    cover: array<vec4<f32>>,
}

fn light_way() -> vec3<f32> {
    return heavens.toward;
}

fn light_color() -> vec3<f32> {
    return heavens.color.rgb * heavens.shining;
}

fn moon_way() -> vec3<f32> {
    return heavens.moon;
}

fn moon_size() -> f32 {
    return heavens.moon_size;
}

fn sun_way() -> vec3<f32> {
    return heavens.sun;
}

fn sun_color() -> vec3<f32> {
    return heavens.sun_color.rgb;
}

fn sky_turned(way: vec3<f32>) -> vec3<f32> {
    return heavens.turned * way;
}

fn twinkles() -> f32 {
    return heavens.twinkling;
}

// How far under the horizon the air's dimming is eased out over, as a share of straight up.
const HORIZON_EASE: f32 = 0.01;

// The air is told as how much of itself a light crosses along `AIR_WAYS` ways, each climbing
// the square of its share of the way from the horizon to straight up.
fn through_air(way: vec3<f32>) -> vec3<f32> {
    let rise = normalize(way).y;
    let at = sqrt(max(rise, 0.0)) * f32(AIR_WAYS - 1u);
    let low = min(u32(at), AIR_WAYS - 2u);
    let crossed = mix(heavens.air[low].rgb, heavens.air[low + 1u].rgb, at - f32(low));
    return exp(-crossed) * smoothstep(-HORIZON_EASE, 0.0, rise);
}

fn night() -> f32 {
    return heavens.night;
}

fn cloud_base() -> f32 {
    return heavens.cloud_base;
}

fn cloud_drift() -> vec2<f32> {
    return heavens.drift + cloud_follows;
}

// How far the wind carries the rain sideways for every metre it falls (x east, z south).
fn rain_lean() -> vec2<f32> {
    return heavens.rain_lean;
}

// How hard it rains at a point of the world, 0 none to 1 a cloudburst: as hard as the rain field
// tells of the ground under the point, which already falls from the cloud upwind of it as the lie
// of the land shares the downpour out. The rain seen falling is so the rain that wets the ground,
// rings the water and is heard, wherever the clouds' own edges lie between the field's cells.
fn rain_under(point: vec3<f32>) -> f32 {
    return rain_field(point.xz).z;
}

// How hard it snows at a point of the world, 0 none to 1 the heaviest fall, as `rain_under` tells
// the rain: what falls there as snow where the air is cold enough, the rest falling as rain.
fn snow_under(point: vec3<f32>) -> f32 {
    return rain_field(point.xz).w;
}
