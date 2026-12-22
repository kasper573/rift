// The ground as the GPU draws it: pieces of one shared grid, each laid over the samples of one
// level of the ground's clipmap, a sample each grid point, its heights read from the level's
// layer, where a sample lies at its place in the level modulo the layer's side. Toward the rim
// of what a level draws its points move onto the samples of the level above and take that
// level's heights, so on the rim they are that level's points and the two meet without a crack.
// Samples are counted in whole numbers from an anchor near the views' origin, and every point's
// place is told from the anchor in the finest level's samples, so a float only ever holds how
// far off the anchor a point lies and the same sample lies at the same place whichever level
// tells it.

struct GroundPiece {
    // The piece's first sample, and the samples its points keep within: what the piece draws.
    first: vec2<i32>,
    low: vec2<i32>,
    high: vec2<i32>,
    level: u32,
}

// A level of the clipmap. Its samples are counted from the level's sample at or before the anchor.
struct GroundLevel {
    // The samples toward whose edges the level's points morph onto the level above.
    morph_low: vec2<i32>,
    morph_high: vec2<i32>,
    // The samples of the level that may be read: those on the ground that its layer holds.
    read_low: vec2<i32>,
    read_high: vec2<i32>,
    // Where the anchor's sample lies in the layer, and among the 512 a sheet's uv spans.
    wrap: vec2<u32>,
    tile: vec2<u32>,
    // How many of the finest samples the anchor lies past the level's sample at or before it.
    rest: vec2<f32>,
    // The finest samples between two of the level's, and the metres.
    scale: f32,
    spacing: f32,
    // Over how many samples in from the edges the level morphs: none for the coarsest drawn.
    morph: f32,
}

// What every piece of a terrain shares.
struct TerrainGround {
    // Where the anchor lies, in metres from the views' origin.
    anchor: vec2<f32>,
    // The cells along a piece's side, and the samples along a layer's.
    grid_cells: u32,
    side: u32,
    // The widest a canopy's props are told to be, in metres, and the most they are told to show
    // from the side.
    canopy_extent_max: f32,
    canopy_side_max: f32,
    // How many pixels across a prop must span for the view to draw it rather than thin it away.
    grain_pixels: f32,
    // How many props of one source a node of the tree they stand in holds at the most, and the
    // widest a node of them standing may be, as a share of how far off the eye it lies: as wide
    // a node the view draws props by, whichever stands.
    node_props: f32,
    split_share: f32,
    // From where off the eye the props thin out toward the view's horizon, and the horizon: 0 and
    // 0 where they stand as far as the ground goes.
    horizon_start: f32,
    horizon: f32,
    // How far the surface's texels tell a point lies from the shoreline at their most, in
    // metres, out on the liquid and back over dry ground.
    shore_reach: f32,
    shore_back: f32,
}

@group(2) @binding(100) var<uniform> ground: TerrainGround;
// The pieces each view draws, the view's from its first instance.
@group(2) @binding(101) var<storage, read> pieces: array<GroundPiece>;
@group(2) @binding(102) var<storage, read> levels: array<GroundLevel>;
// At each sample the ground's height and the height of the liquid's surface over it, under the
// ground away from any liquid, in metres.
@group(2) @binding(103) var heights: texture_2d_array<f32>;
// At each sample the liquid's surface: its fall toward east and south as levels over the
// midpoint, and how far it lies from the nearest dry ground, up to the shore's reach at the
// texel's most; then what lies on the pixel that begins there: the terrain painting it in the
// low byte, the liquid of the area's that lies there in the high one.
@group(2) @binding(108) var surfaces: texture_2d_array<u32>;

// Where a point of the shared grid lies on the piece a view draws: its level, its sample, how
// far it has morphed onto the level above, and the sample of that level it morphs onto.
struct PiecePoint {
    level: u32,
    sample: vec2<i32>,
    morphed: f32,
    onto: vec2<i32>,
}

// A point of a piece on the ground: where it lies from the views' origin, and its normal.
struct GroundPoint {
    world: vec3<f32>,
    normal: vec3<f32>,
}

fn level_of(instance: u32) -> u32 {
    return pieces[instance].level;
}

// Where the point `grid` of the shared grid, from 0 to 1 across each way, lies on the piece the
// view draws as its `instance`th.
fn piece_point(grid: vec3<f32>, instance: u32) -> PiecePoint {
    let piece = pieces[instance];
    let laid = levels[piece.level];
    let cell = vec2<i32>(round(grid.xz * f32(ground.grid_cells)));
    let sample = clamp(piece.first + cell, piece.low, piece.high);
    var morphed = 0.0;
    if laid.morph > 0.0 {
        let inside = min(sample - laid.morph_low, laid.morph_high - sample);
        morphed = clamp(1.0 - f32(min(inside.x, inside.y)) / laid.morph, 0.0, 1.0);
    }
    // The anchor's sample of the level above is half of this level's, so a sample is even among
    // the level's own when it is as even as the anchor's.
    let odd = (sample + vec2<i32>(laid.wrap)) & vec2<i32>(1);
    let onto = (sample - odd + (vec2<i32>(laid.wrap) & vec2<i32>(1))) >> vec2<u32>(1u);
    return PiecePoint(piece.level, sample, morphed, onto);
}

// The point on the ground of the point `grid` of the piece the view draws as its `instance`th.
fn ground_point(grid: vec3<f32>, instance: u32) -> GroundPoint {
    let at = piece_point(grid, instance);
    var lie = lie_at(at.level, at.sample);
    var place = place_of(at.level, at.sample);
    if at.morphed > 0.0 {
        let above = lie_at(at.level + 1u, at.onto);
        lie = vec4<f32>(mix(normalize(lie.xyz), normalize(above.xyz), at.morphed), mix(lie.w, above.w, at.morphed));
        place = mix(place, place_of(at.level + 1u, at.onto), at.morphed);
    }
    return GroundPoint(vec3<f32>(place.x, lie.w, place.y), normalize(lie.xyz));
}

// Where the sample `sample` of `level` lies along the ground, in metres from the views' origin.
fn place_of(level: u32, sample: vec2<i32>) -> vec2<f32> {
    let laid = levels[level];
    return ground.anchor + (vec2<f32>(sample) * laid.scale - laid.rest) * 0.5;
}

// Where `at`, metres from the views' origin, lies among the samples of `level`.
fn sample_space(level: u32, at: vec2<f32>) -> vec2<f32> {
    let laid = levels[level];
    return ((at - ground.anchor) * 2.0 + laid.rest) / laid.scale;
}

// The sample of `level` nearest `sample` that may be read.
fn readable(level: u32, sample: vec2<i32>) -> vec2<i32> {
    return clamp(sample, levels[level].read_low, levels[level].read_high);
}

// The pixel of `level` nearest `pixel` that may be read: a pixel fills the cell from its sample
// to the next, so the last sample begins none.
fn readable_pixel(level: u32, pixel: vec2<i32>) -> vec2<i32> {
    return clamp(pixel, levels[level].read_low, levels[level].read_high - 1);
}

// The texel of the layer of `level` that holds `sample`.
fn texel_of(level: u32, sample: vec2<i32>) -> vec2<u32> {
    return (vec2<u32>(sample) + levels[level].wrap) & vec2<u32>(ground.side - 1u);
}

// The ground's normal at `sample` of `level`, in xyz, and its height in w.
fn lie_at(level: u32, sample: vec2<i32>) -> vec4<f32> {
    let east = height_of(level, sample + vec2<i32>(1, 0)) - height_of(level, sample - vec2<i32>(1, 0));
    let south = height_of(level, sample + vec2<i32>(0, 1)) - height_of(level, sample - vec2<i32>(0, 1));
    return vec4<f32>(-east, 2.0 * levels[level].spacing, -south, height_of(level, sample));
}

// The ground's height at `sample` of `level`, in metres.
fn height_of(level: u32, sample: vec2<i32>) -> f32 {
    return textureLoad(heights, texel_of(level, readable(level, sample)), level, 0).r;
}

// How high the liquid's surface stands at `sample` of `level`, in metres: under the ground away
// from liquid.
fn liquid_level(level: u32, sample: vec2<i32>) -> f32 {
    return textureLoad(heights, texel_of(level, readable(level, sample)), level, 0).g;
}

// The surface at `sample` of `level`: its fall and its shore.
fn shape_at(level: u32, sample: vec2<i32>) -> vec3<f32> {
    return vec3<f32>(textureLoad(surfaces, texel_of(level, readable(level, sample)), level, 0).rgb);
}

// The terrain painting the pixel `pixel` of `level`.
fn paint_of(level: u32, pixel: vec2<i32>) -> u32 {
    return textureLoad(surfaces, texel_of(level, readable_pixel(level, pixel)), level, 0).a & 0xffu;
}

// Which of the area's liquids the pixel `pixel` of `level` belongs to.
fn liquid_of(level: u32, pixel: vec2<i32>) -> u32 {
    return textureLoad(surfaces, texel_of(level, readable_pixel(level, pixel)), level, 0).a >> 8u;
}

// The shore level of a surface at the shore's reach.
const SHORE_MOST: f32 = 65535.0;

// How far out from the shoreline the point a surface is of lies, in metres, less than nothing
// behind it.
fn shore_of(shape: vec3<f32>) -> f32 {
    return shape.z / SHORE_MOST * (ground.shore_reach + ground.shore_back) - ground.shore_back;
}

// How far out from the shoreline the point `at` of `level`, metres from the views' origin, lies,
// in metres, less than nothing behind it: read from the nine samples of the ground round it,
// each weighing less the farther off, so the shoreline it tells runs smoothly between them,
// where a mesh's own points would have it turn at every one.
fn shore_at(level: u32, at: vec2<f32>) -> f32 {
    let sample = sample_space(level, at);
    let middle = floor(sample + 0.5);
    let off = sample - middle;
    let before = 0.5 * (0.5 - off) * (0.5 - off);
    let after = 0.5 * (0.5 + off) * (0.5 + off);
    let here = 0.75 - off * off;
    var told = 0.0;
    for (var down = -1; down <= 1; down++) {
        for (var across = -1; across <= 1; across++) {
            let there = vec2<i32>(middle) + vec2<i32>(across, down);
            let weight = select(select(after.x, here.x, across == 0), before.x, across < 0)
                * select(select(after.y, here.y, down == 0), before.y, down < 0);
            told += weight * shore_of(shape_at(level, there));
        }
    }
    return told;
}
