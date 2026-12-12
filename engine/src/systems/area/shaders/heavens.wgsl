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
    return heavens.drift;
}

// The field of cloud at a point of the world: how cloudy the sky is there, 0 clear to 1 thick, in
// x, and how far inside the cloud's edge the point lies in y, in the noise's own measure that
// the field is drawn from, negative outside it. The field lies at the clouds' height
// (`cloud_base`), drifting on the wind, and the sun casts its shadows where its rays carry them.
fn cloud_at(point: vec3<f32>) -> vec2<f32> {
    let edge = mix(heavens.cloud_edges.x, heavens.cloud_edges.y, saturate(cover_at(point.xz).x));
    let inside = cloud_read(point, 0) - edge;
    return vec2<f32>(smoothstep(0.0, heavens.cloud_softness, inside), inside);
}

// How much water the cloud at a point of the world holds, 0 none to 1 as much as a storm cloud's:
// none where there is no cloud.
fn cloud_water_at(point: vec3<f32>) -> f32 {
    let wet = cloud_read(point, 1);
    let edge = mix(heavens.cloud_edges.z, heavens.cloud_edges.w, saturate(cover_at(point.xz).y));
    return cloud_at(point).x * smoothstep(edge, edge + heavens.cloud_softness, wet);
}

// How cloud covers the sky over the ground at `at`, from the render origin, in x, and how much of
// it holds water in y: blended between the four points of the cover's grid round it, and past
// the grid as at its nearest edge.
fn cover_at(at: vec2<f32>) -> vec2<f32> {
    let columns = u32(heavens.cover_grid.w);
    let rows = arrayLength(&heavens.cover) / columns;
    let last = vec2<f32>(f32(columns - 1u), f32(rows - 1u));
    let place = clamp((at - heavens.cover_grid.xy) / heavens.cover_grid.z, vec2<f32>(0.0), last);
    let low = min(vec2<u32>(floor(place)), vec2<u32>(max(columns, 2u) - 2u, max(rows, 2u) - 2u));
    let high = min(low + 1u, vec2<u32>(columns - 1u, rows - 1u));
    let share = place - vec2<f32>(low);
    let north = mix(heavens.cover[low.y * columns + low.x].xy, heavens.cover[low.y * columns + high.x].xy, share.x);
    let south = mix(heavens.cover[high.y * columns + low.x].xy, heavens.cover[high.y * columns + high.x].xy, share.x);
    return mix(north, south, share.y);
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

// The noise the field is drawn from in `channel`, its cloud in 0 and its water in 1, where the
// point lies under it: read more than once and blended, so the clouds never show where the noise
// repeats. The cloud is read three times, finely twice and once coarser, so clouds of every size
// lie among each other, and moved by the broad noise's swell, so they gather in banks with clear
// sky between; the water is read twice.
fn cloud_read(point: vec3<f32>, channel: i32) -> f32 {
    let at = point.xz / heavens.cloud_tile;
    let first = field_read(at, 0, channel);
    let second = field_read(at, 1, channel);
    if channel != 0 {
        return 0.5 + (first + second - 1.0) * 0.70710678;
    }
    let coarser = field_read(at, 2, 0);
    let blended = 0.5 + (first + second + coarser - 1.5) * 0.57735027;
    let swell = field_read(at, 3, 2) + field_read(at, 4, 2);
    return blended + (swell - 1.0) * 0.70710678 * heavens.cloud_swing;
}

// The field's `channel` at `at`, in tiles from the render origin, by its read `read`.
fn field_read(at: vec2<f32>, read: i32, channel: i32) -> f32 {
    let turn = heavens.cloud_reads[2 * read];
    let shift = heavens.cloud_reads[2 * read + 1];
    return textureSampleLevel(cloud_picture, cloud_sampler, mat2x2<f32>(turn.xy, turn.zw) * at + shift.xy, 0.0)[channel];
}
