// A sheet over the ground's pieces: a point on every point of a piece, lying a hair over the
// ground wherever the sheet's terrain paints it, or on the liquid wherever the sheet's liquid lies,
// weighted by how many of the four pixels round it name the sheet's terrain, or by how far the
// sheet's liquid leads the other liquids among them. Toward the rim of what a level draws, its
// points move onto those of the level above, as the ground's do.
import engine::core::render::world::gpu::terrain::{
    ground, levels, lie_at, paint_of, piece_point, place_of, shape_at, shore_of, liquid_level,
    liquid_of,
};

struct Sheet {
    color: vec4<f32>,
    // Which of the area's terrains the sheet lies over, or which of its liquids on liquid.
    index: u32,
    on_liquid: u32,
    // How many samples off a point its openness is sought.
    open_samples: u32,
    // The steepest fall the surface tells, in metres a metre.
    fall_most: f32,
    // For a sheet on liquid: whether a picture of the sky is bound for it to mirror, whether its
    // mirror looks for the land as well as the sky, and how much it bends what lies under it,
    // 0 for a player who has stilled that.
    under_sky: u32,
    mirrors_land: u32,
    bends: f32,
}

@group(2) @binding(110) var<uniform> drawn_sheet: Sheet;
// For each of the area's terrains its colour in the first row and its silt, in g, in the
// second; for each of its liquids how fast it fades each colour and its murk in the first row,
// and the colour of its depths in the second.
@group(2) @binding(111) var terrain_looks: texture_2d<f32>;
@group(2) @binding(112) var liquid_looks: texture_2d<f32>;
// The sky's picture, for a sheet on liquid to mirror, at every size.
@group(2) @binding(113) var sky_picture: texture_2d<f32>;
@group(2) @binding(114) var sky_picture_sampler: sampler;

const TAU: f32 = 6.2831855;
// How far above the ground a sheet on it lies, so it draws over the ground without fighting it.
const SHEET_LIFT: f32 = 0.02;
// The fall level of a surface that doesn't fall, the middle of what a 16 bit texel holds, and
// how many levels lie to each side of it: a level holds the fall's share of the steepest by its
// square root.
const FALL_MIDDLE: f32 = 32768.0;
const FALL_LEVELS: f32 = 32767.0;
// By how much of the pixels round a point the liquid named first leads one that ties with it.
const TIE_LEAD: f32 = 0.01;
// How far behind the shoreline dry ground lies before no shoreline runs near it, as a share of
// how far back the shore's texels reach.
const ASHORE: f32 = 0.95;

// A point of a sheet: where it lies, its normal, its uv over the tile of ground under it, how much
// liquid stands
// over the ground under it, less than nothing where the ground stands over the liquid's level,
// how heavily the sheet's terrain is painted there or how far the sheet's liquid leads the other
// liquids round it, more than nothing where the point is the sheet's and never nothing where
// liquids meet, how far it lies out from the shoreline, less than nothing on dry ground behind it,
// how far from the shoreline the liquid round it lies at its most, and how the liquid's surface
// falls there, in metres a metre toward east and south; and on liquid what the bed under
// it gives the liquid (its colour, and its silt in a) and what the liquids round it are like, the
// liquids meeting there blended: how fast they fade each colour with their murk in a, and the
// colour of their depths. Off liquid, all of those are nothing.
struct SheetPoint {
    world: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    depth: f32,
    weight: f32,
    shore: f32,
    open: f32,
    fall: vec2<f32>,
    bed: vec4<f32>,
    fading: vec4<f32>,
    depths: vec3<f32>,
}

// The point of the sheet on the point `grid` of the piece the view draws as its `instance`th.
fn sheet_point(grid: vec3<f32>, instance: u32) -> SheetPoint {
    let at = piece_point(grid, instance);
    var point = sheet_at(at.level, at.sample);
    var place = place_of(at.level, at.sample);
    if at.morphed > 0.0 {
        point = between(point, sheet_at(at.level + 1u, at.onto), at.morphed);
        place = mix(place, place_of(at.level + 1u, at.onto), at.morphed);
    }
    point.world = vec3<f32>(place.x, point.world.y, place.y);
    point.uv = sample_space_tile(at.level, place);
    return point;
}

// Where `place`, metres from the views' origin, lies over the tile of `level` under it: a tile's
// side each whole number.
fn sample_space_tile(level: u32, place: vec2<f32>) -> vec2<f32> {
    let laid = levels[level];
    return (((place - ground.anchor) * 2.0 + laid.rest) / laid.scale + vec2<f32>(laid.tile)) / 512.0;
}

// The point of the sheet over the sample `sample` of `level`: its height alone in `world`.
fn sheet_at(level: u32, sample: vec2<i32>) -> SheetPoint {
    var point: SheetPoint;
    let lie = lie_at(level, sample);
    if drawn_sheet.on_liquid == 0u {
        point.weight = painted(level, sample);
        point.world = vec3<f32>(0.0, lie.w + SHEET_LIFT, 0.0);
        point.normal = normalize(lie.xyz);
        return point;
    }
    point = lying_round(level, sample);
    let stands = liquid_level(level, sample);
    let shape = shape_at(level, sample);
    let spacing = levels[level].spacing;
    point.world = vec3<f32>(0.0, stands, 0.0);
    point.depth = stands - lie.w;
    let kept = (shape.xy - FALL_MIDDLE) / FALL_LEVELS;
    point.fall = sign(kept) * kept * kept * drawn_sheet.fall_most;
    point.normal = normalize(vec3<f32>(point.fall.x, 1.0, point.fall.y));
    point.shore = shore_of(shape);
    point.open = point.shore;
    // Only a point near a shoreline has liquid round it that may lie no farther out than it. The
    // openness is sought as many metres off as the finest level's samples it is told in.
    let samples = max(u32(f32(drawn_sheet.open_samples) * 0.5 / spacing), 1u);
    if point.shore > -ground.shore_back * ASHORE && point.shore < f32(samples) * spacing {
        for (var way = 0; way < 8; way++) {
            let turn = f32(way) * TAU / 8.0;
            let off = vec2<i32>(round(vec2<f32>(cos(turn), sin(turn)) * f32(samples)));
            point.open = max(point.open, shore_of(shape_at(level, sample + off)));
        }
    }
    return point;
}

// The point `t` of the way from `a` to `b`.
fn between(a: SheetPoint, b: SheetPoint, t: f32) -> SheetPoint {
    var point: SheetPoint;
    point.world = mix(a.world, b.world, t);
    point.normal = normalize(mix(a.normal, b.normal, t));
    point.depth = mix(a.depth, b.depth, t);
    point.weight = mix(a.weight, b.weight, t);
    point.shore = mix(a.shore, b.shore, t);
    point.open = mix(a.open, b.open, t);
    point.fall = mix(a.fall, b.fall, t);
    point.bed = mix(a.bed, b.bed, t);
    point.fading = mix(a.fading, b.fading, t);
    point.depths = mix(a.depths, b.depths, t);
    return point;
}

// The share of the four paint pixels round the sample `sample` of `level` that the sheet's
// terrain paints.
fn painted(level: u32, sample: vec2<i32>) -> f32 {
    let laid = levels[level];
    var total = 0.0;
    var count = 0.0;
    for (var corner = 0; corner < 4; corner++) {
        let pixel = sample + vec2<i32>(corner % 2, corner / 2) - 1;
        if all(pixel >= laid.read_low) && all(pixel < laid.read_high) {
            count += 1.0;
            total += select(0.0, 1.0, paint_of(level, pixel) == drawn_sheet.index);
        }
    }
    return select(0.0, total / count, count > 0.0);
}

// What lies round the sample `sample` of `level` of a sheet on liquid, of the four pixels round it: how far
// the sheet's liquid leads the others among them, what their terrains give the liquid and what
// their liquids are like. Two liquids that share the pixels evenly tie, and the one named first
// in the area leads by a hair, so every point is one liquid's alone.
fn lying_round(level: u32, sample: vec2<i32>) -> SheetPoint {
    let laid = levels[level];
    var point: SheetPoint;
    var named: array<u32, 4>;
    var count = 0u;
    for (var corner = 0; corner < 4; corner++) {
        let pixel = sample + vec2<i32>(corner % 2, corner / 2) - 1;
        if all(pixel >= laid.read_low) && all(pixel < laid.read_high) {
            let liquid = i32(min(liquid_of(level, pixel), textureDimensions(liquid_looks).x - 1u));
            let terrain = i32(min(paint_of(level, pixel), textureDimensions(terrain_looks).x - 1u));
            named[count] = u32(liquid);
            count += 1u;
            point.bed += vec4<f32>(
                textureLoad(terrain_looks, vec2<i32>(terrain, 0), 0).rgb,
                textureLoad(terrain_looks, vec2<i32>(terrain, 1), 0).g,
            );
            point.fading += textureLoad(liquid_looks, vec2<i32>(liquid, 0), 0);
            point.depths += textureLoad(liquid_looks, vec2<i32>(liquid, 1), 0).rgb;
        }
    }
    var own = 0.0;
    var rival = 0.0;
    var rival_liquid = drawn_sheet.index;
    for (var one = 0u; one < count; one++) {
        var alike = 0.0;
        for (var other = 0u; other < count; other++) {
            alike += select(0.0, 1.0, named[other] == named[one]);
        }
        if named[one] == drawn_sheet.index {
            own = alike;
        } else if alike > rival || (alike == rival && named[one] < rival_liquid) {
            rival = alike;
            rival_liquid = named[one];
        }
    }
    let share = 1.0 / max(f32(count), 1.0);
    point.weight = (own - rival) * share;
    if rival > 0.0 {
        point.weight += select(-TIE_LEAD, TIE_LEAD, drawn_sheet.index < rival_liquid);
    }
    point.bed *= share;
    point.fading *= share;
    point.depths *= share;
    return point;
}
