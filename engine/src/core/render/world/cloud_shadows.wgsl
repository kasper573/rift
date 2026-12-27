// The shadows the field of cloud casts along a light's rays: how much of the light each texel of
// the sheet laid over it lets through.

struct CloudShadows {
    // Where the field lies up the light's rays from the sheet's first corner, from the render
    // origin (x east, z south), and how far on that is at the end of its first row and column.
    over: vec2<f32>,
    across: vec2<f32>,
    down: vec2<f32>,
    // How much of the light a cloud takes that holds no water, and one that holds the most.
    shades: vec2<f32>,
    // How far out from the sheet's middle, 0 there to 1 at its rim, its shadows begin evening out
    // and where they have.
    evened: vec2<f32>,
    cloud_tile: f32,
    cloud_softness: f32,
    cloud_edges: vec4<f32>,
    cloud_reads: array<vec4<f32>, 10>,
    cloud_swing: f32,
    cover_grid: vec4<f32>,
    cover: array<vec4<f32>>,
}

@group(0) @binding(0) var<storage, read> shadows: CloudShadows;
@group(0) @binding(1) var cloud_picture: texture_2d<f32>;
@group(0) @binding(2) var cloud_sampler: sampler;

// What the places that tell what the sheet lets through together let through, summed up in steps of
// `STEP`: as they add to it, and as the sheet reads it.
@group(1) @binding(0) var<storage, read_write> passing: atomic<u32>;
@group(1) @binding(0) var<storage, read> passed: u32;

const STEP: f32 = 1.0 / 65535.0;
// How many steps a texel of the sheet tells the light it lets through in.
const TEXEL_STEPS: f32 = 255.0;

@compute @workgroup_size(EVEN_GROUP, EVEN_GROUP)
fn sum_up(@builtin(global_invocation_id) place: vec3<u32>) {
    let at = (vec2<f32>(place.xy) + 0.5) / f32(EVEN_SIDE);
    atomicAdd(&passing, u32(lit(at) / STEP + 0.5));
}

// The corners of a triangle over the whole sheet.
@vertex
fn corner(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let at = vec2<f32>(vec2<u32>((index << 1u) & 2u, index & 2u));
    return vec4<f32>(at * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn shadow(@builtin(position) position: vec4<f32>) -> @location(0) f32 {
    let at = position.xy / SIDE;
    let off = abs(at * 2.0 - 1.0);
    let evened = smoothstep(shadows.evened.x, shadows.evened.y, max(off.x, off.y));
    let even = f32(passed) * STEP / f32(EVEN_SIDE * EVEN_SIDE);
    // Cut off rather than rounded, so that what a thin cloud takes of the light is never lost.
    return floor(mix(lit(at), even, evened) * TEXEL_STEPS) / TEXEL_STEPS;
}

// How much of the light reaches the ground at `at` of the sheet, 0 to 1 across it and down.
fn lit(at: vec2<f32>) -> f32 {
    let over = shadows.over + shadows.across * at.x + shadows.down * at.y;
    let point = vec3<f32>(over.x, 0.0, over.y);
    let cloud = cloud_and_water_at(point);
    return 1.0 - shadows.shades.x * cloud.x - (shadows.shades.y - shadows.shades.x) * cloud.y;
}
