// The ground as the GPU draws it: patches of one shared grid, each laid over the samples of one
// level of the ground from its first, a sample each grid point, its heights read from the atlas
// slot its tile holds, or between the values of the finest tile above it that holds one while its
// own is on its way. Where a patch borders a coarser one, its points along that edge lie on the
// coarser one's edge, so the two meet without a crack. Positions are told from the view's
// origin, near the eye, so they keep their precision however far out on the ground it is.

struct TerrainPatch {
    // Where the patch's first sample lies, in metres from the view's origin.
    origin: vec2<f32>,
    // The metres between the samples of the patch's level.
    spacing: f32,
    // The stride of the patch across each edge, in samples of its level, as a power of two:
    // west in the lowest byte, then north, east and south.
    edges: u32,
    // The patch's first sample among its level's, and the last of the ground's.
    first: vec2<u32>,
    last: vec2<u32>,
    // The atlas slot the patch reads, how many levels above the patch's the tile it holds lies,
    // and that tile's first sample among its level's.
    slot: u32,
    shift: u32,
    slot_first: vec2<u32>,
    // The height in metres the slot keeps its heights over, and the metres of a step of them.
    base: f32,
    step: f32,
}

// What every patch of a terrain shares.
struct TerrainGround {
    // The cells along a patch's side.
    grid_cells: u32,
    // The widest a canopy's props are told to be, in metres.
    canopy_extent_max: f32,
    // How many pixels across a prop must span for the view to draw it rather than thin it away.
    grain_pixels: f32,
    // From where off the eye the props thin out toward the view's horizon, and the horizon: 0 and
    // 0 where they stand as far as the ground goes.
    horizon_start: f32,
    horizon: f32,
    // How far the surface's texels tell a point lies from the waterline at their most, in
    // metres, out on the water and back over dry ground.
    shore_reach: f32,
    shore_back: f32,
}

@group(2) @binding(100) var<uniform> ground: TerrainGround;
@group(2) @binding(101) var<storage, read> patches: array<TerrainPatch>;
// The patches each view shows, by their place among `patches`, the view's from its first instance.
@group(2) @binding(102) var<storage, read> shown: array<u32>;
// The ground's height at each sample, in steps of its slot's over its slot's base.
@group(2) @binding(103) var heights: texture_2d_array<u32>;
// What lies at each pixel of the ground: the terrain painting it, then the water of the area's
// that lies there wherever any does.
@group(2) @binding(106) var paints: texture_2d_array<u32>;
// The water's surface: its fall toward east and south as levels over the midpoint, how far it
// lies from the nearest dry ground, up to the shore's reach at the texel's most, and its height
// as the heights are kept, under the ground away from any water.
@group(2) @binding(108) var surfaces: texture_2d_array<u32>;

// Where a point of the shared grid lies on the patch a view shows: the patch, its sample, and,
// where it lies on an edge the patch shares with a coarser one, the way along that edge and the
// coarser one's stride, which is 1 elsewhere.
struct PatchPoint {
    ground_patch: TerrainPatch,
    sample: vec2<u32>,
    way: vec2<u32>,
    across: u32,
}

// A point of a patch on the ground: where it lies from the view's origin, and its normal.
struct GroundPoint {
    world: vec3<f32>,
    normal: vec3<f32>,
}

fn patch_of(instance: u32) -> TerrainPatch {
    return patches[shown[instance]];
}

// Where the point `grid` of the shared grid, from 0 to 1 across each way, lies on the patch the
// view shows as its `instance`th.
fn patch_point(grid: vec3<f32>, instance: u32) -> PatchPoint {
    let laid = patch_of(instance);
    let point = vec2<u32>(round(grid.xz * f32(ground.grid_cells)));
    let sample = laid.first + point;
    var west_east = 1u;
    if point.x == 0u {
        west_east = edge_stride(laid.edges, 0u);
    } else if point.x == ground.grid_cells {
        west_east = edge_stride(laid.edges, 2u);
    }
    var north_south = 1u;
    if point.y == 0u {
        north_south = edge_stride(laid.edges, 1u);
    } else if point.y == ground.grid_cells {
        north_south = edge_stride(laid.edges, 3u);
    }
    if west_east > 1u {
        return PatchPoint(laid, sample, vec2<u32>(0u, 1u), west_east);
    }
    if north_south > 1u {
        return PatchPoint(laid, sample, vec2<u32>(1u, 0u), north_south);
    }
    return PatchPoint(laid, sample, vec2<u32>(0u), 1u);
}

// The point on the ground of the point `grid` of the patch the view shows as its `instance`th.
fn ground_point(grid: vec3<f32>, instance: u32) -> GroundPoint {
    let at = patch_point(grid, instance);
    var lie: vec4<f32>;
    if at.across > 1u {
        let ends = edge_ends(at);
        let a = lie_at(at.ground_patch, ends.before, at.across);
        let b = lie_at(at.ground_patch, ends.after, at.across);
        lie = vec4<f32>(
            normalize(mix(normalize(a.xyz), normalize(b.xyz), ends.t)),
            mix(a.w, b.w, ends.t),
        );
    } else {
        lie = lie_at(at.ground_patch, at.sample, 1u);
    }
    return GroundPoint(world_at(at.ground_patch, at.sample, lie.w), normalize(lie.xyz));
}

// The samples either side of a point on an edge it shares with a coarser patch, which that patch
// has points on, and how far along from the first to the second it lies.
struct EdgeEnds {
    before: vec2<u32>,
    after: vec2<u32>,
    t: f32,
}

fn edge_ends(at: PatchPoint) -> EdgeEnds {
    let offset = dot(at.sample, at.way) % at.across;
    let before = at.sample - at.way * offset;
    return EdgeEnds(before, before + at.way * at.across, f32(offset) / f32(at.across));
}

// Where the sample `sample` of `patch`'s level lies from the view's origin, at `height`.
fn world_at(ground_patch: TerrainPatch, sample: vec2<u32>, height: f32) -> vec3<f32> {
    let along = vec2<f32>(min(sample, ground_patch.last) - ground_patch.first) * ground_patch.spacing;
    let at = ground_patch.origin + along;
    return vec3<f32>(at.x, height, at.y);
}

// Where `at`, metres from the view's origin, lies among the samples of `patch`'s level, counted
// from the patch's first: a float only ever holds how far into the patch a point lies, however far
// out in the ground the patch is, and the samples themselves are counted in whole numbers.
fn sample_space(ground_patch: TerrainPatch, at: vec2<f32>) -> vec2<f32> {
    return (at - ground_patch.origin) / ground_patch.spacing;
}

// The sample of `patch`'s level `off` samples from its first, kept within the ground.
fn sample_off(ground_patch: TerrainPatch, off: vec2<i32>) -> vec2<u32> {
    let sample = vec2<i32>(ground_patch.first) + off;
    return vec2<u32>(clamp(sample, vec2<i32>(0), vec2<i32>(ground_patch.last)));
}

// The stride of the patch across edge `edge` of a patch whose edges are `edges`.
fn edge_stride(edges: u32, edge: u32) -> u32 {
    return 1u << ((edges >> (edge * 8u)) & 0xffu);
}

// The ground's normal at `sample` of `patch`'s level, its neighbours `stride` samples off each
// way, in xyz, and its height in w.
fn lie_at(ground_patch: TerrainPatch, sample: vec2<u32>, stride: u32) -> vec4<f32> {
    let last = ground_patch.last;
    let at = min(sample, last);
    let east = height_of(ground_patch, min(at + vec2<u32>(stride, 0u), last))
        - height_of(ground_patch, at - vec2<u32>(min(at.x, stride), 0u));
    let south = height_of(ground_patch, min(at + vec2<u32>(0u, stride), last))
        - height_of(ground_patch, at - vec2<u32>(0u, min(at.y, stride)));
    let step = f32(stride) * ground_patch.spacing;
    return vec4<f32>(-east, 2.0 * step, -south, height_of(ground_patch, at));
}

// The ground's height at `sample` of `patch`'s level, in metres.
fn height_of(ground_patch: TerrainPatch, sample: vec2<u32>) -> f32 {
    return ground_patch.base + sampled(heights, ground_patch, sample).r * ground_patch.step;
}

// How high the water's surface stands at `sample` of `patch`'s level, in metres: under the
// ground away from water.
fn water_level(ground_patch: TerrainPatch, sample: vec2<u32>) -> f32 {
    return ground_patch.base + shape_at(ground_patch, sample).w * ground_patch.step;
}

// The value of `values` at `sample` of `patch`'s level: from its own tile's slot exactly, or
// between the values of the coarser tile its slot holds.
fn sampled(values: texture_2d_array<u32>, ground_patch: TerrainPatch, sample: vec2<u32>) -> vec4<f32> {
    if ground_patch.shift == 0u {
        let local = sample - ground_patch.slot_first + 1u;
        return vec4<f32>(textureLoad(values, local, ground_patch.slot, 0));
    }
    let local = vec2<f32>(sample - (ground_patch.slot_first << vec2<u32>(ground_patch.shift)))
        / f32(1u << ground_patch.shift) + 1.0;
    let low = vec2<u32>(floor(local));
    let t = local - floor(local);
    let a = vec4<f32>(textureLoad(values, low, ground_patch.slot, 0));
    let b = vec4<f32>(textureLoad(values, low + vec2<u32>(1u, 0u), ground_patch.slot, 0));
    let c = vec4<f32>(textureLoad(values, low + vec2<u32>(0u, 1u), ground_patch.slot, 0));
    let d = vec4<f32>(textureLoad(values, low + vec2<u32>(1u, 1u), ground_patch.slot, 0));
    return mix(mix(a, b, t.x), mix(c, d, t.x), t.y);
}

// The surface at `sample` of `patch`'s level: its fall, its shore and its height in steps.
fn shape_at(ground_patch: TerrainPatch, sample: vec2<u32>) -> vec4<f32> {
    return sampled(surfaces, ground_patch, sample);
}

// What lies at the pixel `pixel` of `patch`'s level: the terrain, then the water.
fn lying_at(ground_patch: TerrainPatch, pixel: vec2<u32>) -> vec4<u32> {
    let local = (pixel >> vec2<u32>(ground_patch.shift)) - ground_patch.slot_first + 1u;
    return textureLoad(paints, local, ground_patch.slot, 0);
}

// The terrain painting the pixel `pixel` of `patch`'s level.
fn paint_of(ground_patch: TerrainPatch, pixel: vec2<u32>) -> u32 {
    return lying_at(ground_patch, pixel).r;
}

// Which of the area's waters the pixel `pixel` of `patch`'s level belongs to.
fn water_of(ground_patch: TerrainPatch, pixel: vec2<u32>) -> u32 {
    return lying_at(ground_patch, pixel).g;
}

// The shore level of a surface at the shore's reach.
const SHORE_MOST: f32 = 65535.0;

// How far out from the waterline the point a surface is of lies, in metres, less than nothing
// behind it.
fn shore_of(shape: vec4<f32>) -> f32 {
    return shape.z / SHORE_MOST * (ground.shore_reach + ground.shore_back) - ground.shore_back;
}

// How far out from the waterline the point `at` of `patch`, metres from the view's origin, lies,
// in metres, less than nothing behind it: read from the nine samples of the ground round it,
// each weighing less the farther off, so the waterline it tells runs smoothly between them,
// where a mesh's own points would have it turn at every one.
fn shore_at(ground_patch: TerrainPatch, at: vec2<f32>) -> f32 {
    let sample = sample_space(ground_patch, at);
    let middle = floor(sample + 0.5);
    let off = sample - middle;
    let before = 0.5 * (0.5 - off) * (0.5 - off);
    let after = 0.5 * (0.5 + off) * (0.5 + off);
    let here = 0.75 - off * off;
    var told = 0.0;
    for (var down = -1; down <= 1; down++) {
        for (var across = -1; across <= 1; across++) {
            let there = sample_off(ground_patch, vec2<i32>(middle) + vec2<i32>(across, down));
            let weight = select(select(after.x, here.x, across == 0), before.x, across < 0)
                * select(select(after.y, here.y, down == 0), before.y, down < 0);
            told += weight * shore_of(shape_at(ground_patch, there));
        }
    }
    return told;
}
