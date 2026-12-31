import bevy_pbr::render::{
    mesh_types::{MESH_FLAGS_SHADOW_RECEIVER_BIT, MESH_FLAGS_SIGN_DETERMINANT_MODEL_3X3_BIT},
    mesh_view_bindings::{globals, view},
    pbr_functions::{calculate_view, main_pass_post_lighting_processing},
    pbr_lighting::perceptualRoughnessToRoughness,
    pbr_types::{pbr_input_new, STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT},
    view_transformations::position_world_to_clip,
};
@if(SCREEN_SPACE_AMBIENT_OCCLUSION)
import bevy_pbr::render::mesh_view_bindings::screen_space_ambient_occlusion_texture;
@if(SCREEN_SPACE_AMBIENT_OCCLUSION)
import bevy_pbr::ssao::utils::ssao_multibounce;
import engine::core::render::world::gpu::terrain::{
    ground, ground_point, level_of, levels, paint_of, piece_point, sample_space, shore_at,
    liquid_level, liquid_of,
};
import engine::core::render::world::shade::{caster_way, lighting};

// The terrains' pictures as one stack; for each terrain its colour and tile in the first row of
// `layers`, its picture's place in the stack in the second, with how wide its mottle's patches lie,
// in metres, and how strong, how it looks soaked and whether its picture is patterned in the third, in the fourth how far into a
// stretch of its pictures' cells the view's origin lies, in tiles, and how many tiles the stretch
// spans, and in the fifth how far into its mottle lattice's repeat the origin lies, in patches,
// and how many patches the repeat spans;
// and how rough and how reflective the ground is dry.
@group(3) @binding(100) var pictures: texture_2d_array<f32>;
@group(3) @binding(101) var pictures_sampler: sampler;
@group(3) @binding(103) var layers: texture_2d<f32>;
@group(3) @binding(104) var<uniform> finish: vec2<f32>;
// What the props standing over each level's window look like from above, a texel a square of the
// level's samples at its place modulo the layer's side, the four bands of their extent in four
// layers, a level's after those of the level under it: their colour with how much of the ground
// they cover, and how wide they are and how far apart they stand, each as a share of the widest
// told.
@group(3) @binding(105) var canopy: texture_2d_array<f32>;
@group(3) @binding(106) var canopy_props: texture_2d_array<f32>;
@group(3) @binding(107) var canopy_sampler: sampler;
// For each of the area's liquids how fast it fades each colour, in the first row.
@group(3) @binding(108) var liquids: texture_2d<f32>;

// The deepest ground under the liquid's level that may yet lie behind the shoreline, where the
// liquid's map ends over it, in metres.
const BESIDE: f32 = 1.0;
// How far behind such a shoreline the ground lies wet, in metres.
const LAPPED_BACK: f32 = 0.3;
// How deep under liquid wet ground has lost its gloss, in metres.
const GLOSS_DROWNS: f32 = 0.03;
// How high over a shoreline the ground lies wet, in metres: a hand's height.
const LAPPED: f32 = 0.12;
// The light the liquid's surface gathers on a bed just under it, in times the light that falls
// there, how wide its net is in metres, and how deep the brightest of it lies: nearer the
// surface the light has not yet gathered, deeper it has spread again.
const NET_BRIGHTEST: f32 = 0.6;
// The net is two patterns crossing, the second's cells NET_NARROWS as wide as the first's: each
// fills WORLD_REPEAT with a whole number of them.
const NET_SPAN: f32 = 0.5714286;
const NET_NARROWS: f32 = 0.7;
const NET_GATHERS: f32 = 0.35;
// How rough lying snow is to the light.
const SNOW_ROUGHNESS: f32 = 0.85;
// The shortest normal the canopy is lit by: none at all has no way to face.
const LEAST_LIT: f32 = 0.001;
// The least cosine between the ground's way up and the way to the eye the canopy reckons its
// slant by: past it the ground is seen edge on, and the slant would grow without end.
const STEEPEST_SLANT: f32 = 0.02;
// The lattice of a picture's cells: each row of cells stands `LATTICE_RISE` cells above the one
// below and `LATTICE_LEAN` of a cell along, near a regular hexagonal lattice's 0.866 and 0.5 but
// rational, so the lattice repeats every `STRETCH_CELLS` cells along and every `STRETCH_ROWS` rows
// up, those rows leaning `STRETCH_ROWS_LEAN` cells back: the stretch the view's origin is told
// within, so the cells stay where they lie on the ground however far out the origin moves.
const LATTICE_RISE: f32 = 0.875;
const LATTICE_LEAN: f32 = 0.5;
const STRETCH_CELLS: f32 = 56.0;
const STRETCH_ROWS: f32 = 64.0;
const STRETCH_ROWS_LEAN: f32 = 32.0;
// How sharply a cell's share falls toward its edges: higher keeps the blend between cells narrow.
const CELL_EDGE_SHARPNESS: f32 = 6.0;
// How sharply the picture passes from laid from above to laid from the side as the ground
// steepens: higher keeps the blend to the slopes near the middle, round 45°. Under the least
// share, the side is left out, so gentle ground reads one picture alone.
const FACES_SHARPNESS: f32 = 6.0;
// How many octaves a mottle strays by, each as strong as the last by the persistence, and where
// each octave's lattice lies against the last's, so their points don't fall together.
const MOTTLE_OCTAVES: u32 = 4u;
const MOTTLE_PERSISTENCE: f32 = 0.6;
const MOTTLE_OCTAVE_OFFSET: vec2<f32> = vec2<f32>(0.37, 0.61);
// As a pixel spans this share of a patch and on, an octave of the mottle fades, gone by the last.
const MOTTLE_CALM_FROM: f32 = 0.15;
const MOTTLE_CALM: f32 = 0.5;
const SIDE_LEAST: f32 = 0.02;

struct Vertex {
    @builtin(instance_index) instance: u32,
    @location(0) position: vec3<f32>,
}

struct Placed {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) @interpolate(flat) instance: u32,
    // How high the liquid's surface stands over the point, in metres.
    @location(3) liquid: f32,
}

// What the terrains lay at a point: their colour, and how they look soaked, the share of their
// colour left in x and how rough they lie in y, as far as rain wets them in z.
struct Laid {
    color: vec3<f32>,
    wet: vec3<f32>,
}

@vertex
fn vertex(in: Vertex) -> Placed {
    let point = ground_point(in.position, in.instance);
    let world = vec4<f32>(point.world, 1.0);
    let at = piece_point(in.position, in.instance);
    var liquid = liquid_level(at.level, at.sample);
    if at.morphed > 0.0 {
        liquid = mix(liquid, liquid_level(at.level + 1u, at.onto), at.morphed);
    }
    return Placed(position_world_to_clip(point.world), world, point.normal, in.instance, liquid);
}

@fragment
fn fragment(in: Placed) -> @location(0) vec4<f32> {
    read_weather();
    let caster = caster_way();
    var input = pbr_input_new();
    input.material.flags |= STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT;
    input.material.metallic = 0.0;
    input.material.perceptual_roughness = finish.x;
    input.material.reflectance = vec3<f32>(finish.y);
    input.flags = MESH_FLAGS_SHADOW_RECEIVER_BIT | MESH_FLAGS_SIGN_DETERMINANT_MODEL_3X3_BIT;
    input.frag_coord = in.clip;
    input.world_position = in.world_position;
    input.world_normal = normalize(in.world_normal);
    input.N = input.world_normal;
    input.is_orthographic = view.clip_from_view[3].w == 1.0;
    input.V = calculate_view(in.world_position, input.is_orthographic);
    // As bevy's standard material reads its occlusion: from the view's ambient occlusion under
    // a white base, before the ground paints its own colour in.
    @if(SCREEN_SPACE_AMBIENT_OCCLUSION) {
        let ssao_at = vec2<i32>(in.clip.xy - view.viewport.xy);
        let ssao = textureLoad(screen_space_ambient_occlusion_texture, ssao_at, 0i).r;
        input.diffuse_occlusion = min(vec3<f32>(1.0), ssao_multibounce(ssao, vec3<f32>(1.0)));
        let n_dot_v = max(dot(input.N, input.V), 0.0001);
        let roughness = perceptualRoughnessToRoughness(finish.x);
        input.specular_occlusion =
            saturate(pow(n_dot_v + ssao, exp2(-16.0 * roughness - 1.0)) - 1.0 + ssao);
    }
    let level = level_of(in.instance);
    let laid = painted(level, in.world_position.xyz, input.world_normal);
    let under = in.liquid - in.world_position.y;
    // Ground under the liquid's level is under liquid only out from the shoreline, and ground
    // lies wet only as far behind the shoreline as the liquid laps: a point of the ground knows
    // the liquid's level no farther from the liquid than that.
    var sunk = under;
    var lapped = 1.0 - smoothstep(0.0, LAPPED, -under);
    if lapped > 0.0 && under < BESIDE {
        let offshore = shore_at(level, in.world_position.xz);
        if offshore <= 0.0 {
            sunk = 0.0;
            lapped *= 1.0 - smoothstep(0.0, LAPPED_BACK, -offshore);
        }
    }
    let soaked = max(wetness(in.world_position.xyz), lapped) * laid.wet.z;
    let over = canopied(level, in.world_position.xyz, dot(input.world_normal, input.V));
    // The canopy is lit as its props are, its top following the ground it stands on as a wood's
    // crowns follow a hillside, so a hill under its trees keeps its lit and shaded sides: a
    // normal the ground's way, as short as their own faces turn from it, takes as much of the
    // sun's light as they do, and all of the sky's.
    input.N = mix(input.world_normal, input.world_normal * max(over.lit, LEAST_LIT), over.cover);
    let color = mix(laid.color, over.color, over.cover) * (1.0 + dancing(level, in.world_position.xyz, sunk, caster));
    let snowed = snowed(in.world_position.xyz, input.world_normal.y, under);
    input.material.base_color = vec4<f32>(mix(color * mix(1.0, laid.wet.x, soaked), snow_color, snowed), 1.0);
    // The liquid over sunk ground is what mirrors: the ground under it shows no gloss of its own.
    let glossy = soaked * (1.0 - smoothstep(0.0, GLOSS_DROWNS, sunk));
    input.material.perceptual_roughness = mix(mix(finish.x, laid.wet.y, glossy), SNOW_ROUGHNESS, snowed);
    return main_pass_post_lighting_processing(input, lighting(input));
}

// How much of the ground at `at`, facing `up` of the way to the sky, `under` metres below the
// liquid's level, lying snow hides: none under liquid, which snow melts into.
fn snowed(at: vec3<f32>, up: f32, under: f32) -> f32 {
    if under > 0.0 {
        return 0.0;
    }
    return snow_lying(at, up);
}

// How much brighter the light the liquid's surface gathers makes the bed at `at`, `under` metres
// of liquid, lit from the way `caster`: a net of bright lines drifting over the bed where the sun
// or the moon shines through the surface, brightest a little under it and gone where the liquid
// fades the light away or the sky is overcast.
fn dancing(level: u32, at: vec3<f32>, under: f32, caster: vec3<f32>) -> f32 {
    if under <= 0.0 {
        return 0.0;
    }
    let pixel = vec2<i32>(floor(sample_space(level, at.xz)));
    let liquid = min(i32(liquid_of(level, pixel)), i32(textureDimensions(liquids).x) - 1);
    let fading = textureLoad(liquids, vec2<i32>(liquid, 0), 0).rgb;
    let through = exp(-max(fading.r, max(fading.g, fading.b)) * under);
    let gathered = under / NET_GATHERS * exp(1.0 - under / NET_GATHERS);
    let shining = max(caster.y, 0.0) * (1.0 - weather.clouds);
    // Light slanting down through the liquid lands off to the side of where it went in.
    let landed = at.xz - caster.xz * under;
    let drift = weather.time * 0.35;
    let narrow = NET_SPAN * NET_NARROWS;
    let one = gust_field(landed / NET_SPAN + vec2<f32>(drift, drift * 0.6), NET_SPAN);
    let other = gust_field(landed / narrow - vec2<f32>(drift * 0.7, drift) + 11.0, narrow);
    let line = 1.0 - smoothstep(0.0, 0.12, abs(one - other));
    return NET_BRIGHTEST * line * line * gathered * through * shining;
}

// What the terrains lay at `at` on `level`, metres from the views' origin, where the ground faces
// `normal`: those of the four paint pixels of its level round it, each weighed by how near it
// lies, as the paint blends wherever the game reads it. A terrain painted at several of them is
// looked at once, its weights summed.
fn painted(level: u32, point: vec3<f32>, normal: vec3<f32>) -> Laid {
    let at = point.xz;
    let faces = faces_of(point, normal);
    let pixel = sample_space(level, at) - 0.5;
    let corner = floor(pixel);
    let t = pixel - corner;
    let terrains = vec4<i32>(
        terrain_of(level, corner, vec2<f32>(0.0, 0.0)),
        terrain_of(level, corner, vec2<f32>(1.0, 0.0)),
        terrain_of(level, corner, vec2<f32>(0.0, 1.0)),
        terrain_of(level, corner, vec2<f32>(1.0, 1.0)),
    );
    let weights = vec4<f32>((1.0 - t.x) * (1.0 - t.y), t.x * (1.0 - t.y), (1.0 - t.x) * t.y, t.x * t.y);
    var laid = Laid(vec3<f32>(0.0), vec3<f32>(0.0));
    for (var corner_at = 0; corner_at < 4; corner_at++) {
        let terrain = terrains[corner_at];
        var seen_before = false;
        for (var before = 0; before < corner_at; before++) {
            seen_before = seen_before || terrains[before] == terrain;
        }
        if seen_before {
            continue;
        }
        var weight = 0.0;
        for (var other = corner_at; other < 4; other++) {
            weight += select(0.0, weights[other], terrains[other] == terrain);
        }
        let looked = terrain_look(terrain, faces);
        laid.color += looked.color * weight;
        laid.wet += looked.wet * weight;
    }
    return laid;
}

// The terrain painted at the pixel `step` from `corner` of `level`.
fn terrain_of(level: u32, corner: vec2<f32>, step: vec2<f32>) -> i32 {
    let painted = paint_of(level, vec2<i32>(corner + step));
    return min(i32(painted), i32(textureDimensions(layers).x) - 1);
}

// How a picture is laid over the ground at a point: from above, and from the side the ground
// faces most, each its `share`; for each, where the point lies on it in metres (`at`, the side's
// first coordinate along the ground and its second down the height) and how that changes a pixel
// rightward (`across`) and a pixel downward (`down`). Laid from above alone, a picture stretches
// down a steep slope into streaks; laid from the side it keeps its shape on a cliff, and what
// runs level in it, as beds of rock do, runs level along the cliff's face.
struct Faces {
    top_share: f32,
    top_at: vec2<f32>,
    top_across: vec2<f32>,
    top_down: vec2<f32>,
    side_share: f32,
    side_at: vec2<f32>,
    side_across: vec2<f32>,
    side_down: vec2<f32>,
    // Whether the side's first coordinate runs along x, the ground facing more along z; else it
    // runs along z.
    side_along_x: bool,
}

// How a picture is laid at `point`, metres from the view's origin, where the ground faces
// `normal`. Derivatives are taken here, before anything branches.
fn faces_of(point: vec3<f32>, normal: vec3<f32>) -> Faces {
    let across = dpdx(point);
    let down = dpdy(point);
    let facing = abs(normal);
    let along_x = facing.z > facing.x;
    let top = pow(facing.y, FACES_SHARPNESS);
    var side = pow(max(facing.x, facing.z), FACES_SHARPNESS);
    side = side / (top + side);
    side = select(0.0, side, side > SIDE_LEAST);
    return Faces(
        1.0 - side,
        point.xz,
        across.xz,
        down.xz,
        side,
        vec2<f32>(select(point.z, point.x, along_x), -point.y),
        vec2<f32>(select(across.z, across.x, along_x), -across.y),
        vec2<f32>(select(down.z, down.x, along_x), -down.y),
        along_x,
    );
}

// What `terrain` lays where `faces` lay its picture: its colour under its picture, and how it
// looks soaked.
fn terrain_look(terrain: i32, faces: Faces) -> Laid {
    let look = textureLoad(layers, vec2<i32>(terrain, 0), 0);
    let placed = textureLoad(layers, vec2<i32>(terrain, 1), 0);
    let picture = i32(placed.r);
    let soaked = textureLoad(layers, vec2<i32>(terrain, 2), 0);
    let patterned = soaked.w > 0.0;
    let stretch = textureLoad(layers, vec2<i32>(terrain, 3), 0);
    let mottle = textureLoad(layers, vec2<i32>(terrain, 4), 0);
    let cell = stretch.z / STRETCH_CELLS;
    let top_tiles = faces.top_at / look.w + stretch.xy;
    var shown = vec3<f32>(0.0);
    if faces.top_share > 0.0 {
        shown += faces.top_share
            * pictured(picture, patterned, top_tiles, cell, faces.top_across / look.w, faces.top_down / look.w);
    }
    if faces.side_share > 0.0 {
        let side_tiles = faces.side_at / look.w + vec2<f32>(select(stretch.y, stretch.x, faces.side_along_x), 0.0);
        shown += faces.side_share
            * pictured(picture, patterned, side_tiles, cell, faces.side_across / look.w, faces.side_down / look.w);
    }
    var color = look.rgb * shown;
    if placed.w > 0.0 {
        let footprint = max(length(faces.top_across), length(faces.top_down)) / placed.z;
        let period = u32(mottle.z);
        color *= 1.0 + placed.w * mottled(faces.top_at / placed.z + mottle.xy, period, footprint);
    }
    return Laid(color, soaked.xyz);
}

// How a mottle strays at `at`, in its patches, between -1 and 1: octaves of smooth value noise
// over a lattice repeating every `period` patches, each in patches half as wide as the last and
// `MOTTLE_PERSISTENCE` as strong, so the ground strays from the width of a field down to a few
// strides; each octave fades out as a pixel spans `footprint` of its patches, before they shrink
// to a shimmer.
fn mottled(at: vec2<f32>, period: u32, footprint: f32) -> f32 {
    var total = 0.0;
    var weight = 1.0;
    var weights = 0.0;
    var scale = 1.0;
    var offset = vec2<f32>(0.0);
    for (var octave = 0u; octave < MOTTLE_OCTAVES; octave++) {
        let calm = 1.0 - smoothstep(MOTTLE_CALM_FROM, MOTTLE_CALM, footprint * scale);
        total += value_noise(at * scale + offset, period * u32(scale)) * weight * calm;
        weights += weight;
        weight *= MOTTLE_PERSISTENCE;
        scale *= 2.0;
        offset += MOTTLE_OCTAVE_OFFSET;
    }
    return total / weights;
}

// Smooth noise between -1 and 1 over a lattice of whole points `at` lies among, repeating every
// `period` of them, so the patches lie alike however the origin's place in the repeat is told.
fn value_noise(at: vec2<f32>, period: u32) -> f32 {
    let base = floor(at);
    let into = at - base;
    let eased = into * into * (3.0 - 2.0 * into);
    let wrap = i32(period);
    let corner = vec2<u32>(((vec2<i32>(base) % wrap) + wrap) % wrap);
    let next = (corner + vec2<u32>(1u)) % vec2<u32>(period);
    let top = mix(lattice_draw(corner.x, corner.y), lattice_draw(next.x, corner.y), eased.x);
    let bottom = mix(lattice_draw(corner.x, next.y), lattice_draw(next.x, next.y), eased.x);
    return mix(top, bottom, eased.y);
}

// A draw between -1 and 1 for the lattice point `(x, y)`.
fn lattice_draw(x: u32, y: u32) -> f32 {
    return f32(hash((x * 73856093u) ^ hash(y * 19349663u + 7u)) >> 8u) / 8388607.5 - 1.0;
}

// A picture laid over the ground at `tiles`, as `unrepeated` takes them: as it is where it is
// `patterned`, which a shift from place to place would break.
fn pictured(picture: i32, patterned: bool, tiles: vec2<f32>, cell: f32, across: vec2<f32>, down: vec2<f32>) -> vec3<f32> {
    if patterned {
        return textureSampleGrad(pictures, pictures_sampler, tiles, picture, across, down).rgb;
    }
    return unrepeated(picture, tiles, cell, across, down);
}

// A picture laid over the ground so its repeat shows nowhere, at `tiles`, in tiles of it, whose
// tiles change by `across` a pixel rightward and `down` a pixel downward: the ground is split
// into cells `cell` tiles wide on a lattice of near-regular hexagons, each showing the picture
// shifted by a share of a tile of its own, and a point blends the three cells round it, mostly
// the nearest, so where one shift gives over to another stays narrow. The shifts are only ever
// moves, never turns, so a picture with a grain (ripples, cracks running one way) keeps it.
fn unrepeated(picture: i32, tiles: vec2<f32>, cell: f32, across: vec2<f32>, down: vec2<f32>) -> vec3<f32> {
    let in_cells = tiles / cell;
    let skewed = vec2<f32>(in_cells.x - in_cells.y * LATTICE_LEAN / LATTICE_RISE, in_cells.y / LATTICE_RISE);
    let base = floor(skewed);
    let into = skewed - base;
    let rest = 1.0 - into.x - into.y;
    var weights: vec3<f32>;
    var first: vec2<f32>;
    var second: vec2<f32>;
    var third: vec2<f32>;
    if rest > 0.0 {
        weights = vec3<f32>(rest, into.y, into.x);
        first = base;
        second = base + vec2<f32>(0.0, 1.0);
        third = base + vec2<f32>(1.0, 0.0);
    } else {
        weights = vec3<f32>(-rest, 1.0 - into.y, 1.0 - into.x);
        first = base + vec2<f32>(1.0, 1.0);
        second = base + vec2<f32>(1.0, 0.0);
        third = base + vec2<f32>(0.0, 1.0);
    }
    weights = pow(weights, vec3<f32>(CELL_EDGE_SHARPNESS));
    weights /= weights.x + weights.y + weights.z;
    let at_first = textureSampleGrad(pictures, pictures_sampler, tiles + shift_of(first), picture, across, down).rgb;
    let at_second = textureSampleGrad(pictures, pictures_sampler, tiles + shift_of(second), picture, across, down).rgb;
    let at_third = textureSampleGrad(pictures, pictures_sampler, tiles + shift_of(third), picture, across, down).rgb;
    return at_first * weights.x + at_second * weights.y + at_third * weights.z;
}

// The shift of the cell at `corner` of the lattice, in tiles: alike for every cell the lattice's
// repeat brings it onto, so a stretch of the lattice is all there is to tell cells apart by.
fn shift_of(corner: vec2<f32>) -> vec2<f32> {
    let row = corner.y - STRETCH_ROWS * floor(corner.y / STRETCH_ROWS);
    let column = corner.x + (corner.y - row) / STRETCH_ROWS * STRETCH_ROWS_LEAN;
    let folded = vec2<u32>(u32(column - STRETCH_CELLS * floor(column / STRETCH_CELLS)), u32(row));
    let hashed = hash((folded.x * 73856093u) ^ hash(folded.y * 19349663u + 1u));
    return vec2<f32>(f32(hashed & 0xffffu), f32(hashed >> 16u)) / 65536.0;
}

fn hash(value: u32) -> u32 {
    var x = value;
    x ^= x >> 16u;
    x *= 0x7feb352du;
    x ^= x >> 15u;
    x *= 0x846ca68bu;
    x ^= x >> 16u;
    return x;
}

// The props standing over a point of the ground as the view shows them where it thins them
// away: their colour, how much of the ground they hide from the eye, and how much of a light from
// above they turn back beside flat ground of their colour.
struct Canopied {
    color: vec3<f32>,
    cover: f32,
    lit: f32,
}

// The props standing over `at` on `level`, metres from the views' origin, as far as the view
// thins them away: each band of them whole where its typical prop spans no more than the grain,
// from where it spans twice that; the share of a band that a node as wide as one stands that far
// off leaves out for holding more than its count; and every band whole past the view's horizon,
// from where the props thin toward it; by how much of the ground it hides from the eye, the
// ground `facing` it by that cosine. A band leaves showing what its props don't cover from
// above, less what they hide behind them at the eye's slant, as standing things strewn apart do;
// the bands hide one after the other, the widest first, which stand over the rest. Up close,
// where the props themselves stand, nothing shows of it.
fn canopied(level: u32, at: vec3<f32>, facing: f32) -> Canopied {
    let uv = (sample_space(level, at.xz) + vec2<f32>(levels[level].wrap)) / f32(ground.side);
    let away = max(distance(at, view.world_position), 1e-3);
    let pixels_per_metre = view.viewport.w * 0.5 * view.clip_from_view[1][1] / away;
    var past = 0.0;
    if ground.horizon > 0.0 {
        past = clamp((away - ground.horizon_start) / (ground.horizon - ground.horizon_start), 0.0, 1.0);
    }
    let steep = clamp(facing, STEEPEST_SLANT, 1.0);
    let slant = sqrt(1.0 - steep * steep) / steep;
    var color = vec3<f32>(0.0);
    var lit = 0.0;
    var shows = 1.0;
    for (var under = 0u; under < 4u; under++) {
        let layer = level * 4u + 3u - under;
        let look = textureSampleLevel(canopy, canopy_sampler, uv, layer, 0.0);
        let told = textureSampleLevel(canopy_props, canopy_sampler, uv, layer, 0.0);
        let props = told.rg * ground.canopy_extent_max;
        let side = told.b * ground.canopy_side_max;
        let across = props.x * pixels_per_metre;
        let grained = clamp((2.0 * ground.grain_pixels - across) / ground.grain_pixels, 0.0, 1.0);
        let strewn = away * ground.split_share / max(props.y, 1e-3);
        let counted = 1.0 - clamp(ground.node_props / max(strewn * strewn, 1.0), 0.0, 1.0);
        let thinned = max(max(grained, counted), past);
        let hidden = (1.0 - (1.0 - look.a) * exp(-side * slant)) * thinned * shows;
        color += look.rgb * hidden;
        lit += told.a * hidden;
        shows -= hidden;
    }
    let cover = 1.0 - shows;
    if cover <= 0.0 {
        return Canopied(vec3<f32>(0.0), 0.0, 0.0);
    }
    return Canopied(color / cover, cover, lit / cover);
}
