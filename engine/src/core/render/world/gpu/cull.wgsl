// Which of a scenery's prop instances a view draws, and as what, in three passes: one workgroup
// for each chunk the view may see, its threads striding through the chunk's instances. `count`
// counts each instance the view sees in the commands that draw it: its model's parts, each in
// the command of the level its size on screen asks for, while it spans more pixels than the
// impostor band; its impostor below that, down to the grain; both across the band between, each
// fading into the other; and a box of its bounds where what it wants is not on the GPU. `place`
// lays the commands' regions of the drawn instances out one after another, each as large as its
// count, and starts the counts over. `list` then lists each seen instance in its commands'
// regions, each with whether it clears where it hides the camera's subject. The view that lifts
// off the top of the building its subject stands in moves each instance of it a step toward gone
// while it lies over the subject's storey, and back toward whole once it doesn't, and draws it as
// far as it shows. An instance drawn coarser than its size asks, for want of its model or its
// impostor, is counted missing.

struct CullView {
    // The frustum's half-spaces, each facing in: left, right, bottom, top, near and far.
    planes: array<vec4<f32>, 6>,
    // Where sizes on screen are measured from, and how many pixels a metre spans a metre off it.
    eye: vec3<f32>,
    pixels_at_a_meter: f32,
    // Whether a metre spans as many pixels however far off the eye it lies.
    orthographic: u32,
    // Whether what lies behind the near half-space is left out: not for a light at the horizon,
    // whose casters there still cast into what it sees.
    test_near: u32,
    // For a light's view, the sine of how high its sun stands, and the lowest ground its shadows
    // fall on: a caster farther behind the near half-space than its top stands over that ground,
    // over the sine, throws its shadow short of what the view sees. A sine of 0 for any other view.
    casting_sine: f32,
    floor: f32,
    // For a light's view whose shadows are seen through one view alone: the half-spaces of what
    // that view sees of them, the way the shadows fall, whether there is such a view, and how far
    // past a shadow's edge the view still reads it, softened. What throws its shadow into none of
    // that casts nothing anyone sees.
    seen_through: array<vec4<f32>, 6>,
    falls: vec3<f32>,
    seen_through_any: u32,
    softened: f32,
    // How many pixels across a thing among many alike must span to be told apart and how few to
    // be drawn at all, how far a level may stray from the full mesh in pixels, and how near the
    // eye nothing is measured from.
    grain_pixels: f32,
    fewest_pixels: f32,
    stray_pixels: f32,
    near: f32,
    // How many pixels across an instance spans at the middle of the band where its model gives
    // way to its impostor, and how wide the band is.
    impostor_pixels: f32,
    band_pixels: f32,
    // How many pixels across the band's middle lies for an instance the player's prop detail
    // eases, and how far off the eye the view's focus lies, past which the ease comes in: 0 for a
    // view that eases every instance alike.
    eased_pixels: f32,
    focus: f32,
    // How far off the eye props still stand, and from where they thin out toward it: 0 and 0 for
    // as far as they go.
    horizon_start: f32,
    horizon: f32,
    // From where the props thin as their nodes' counts keep them, how many props of one source a
    // node holds at the most (0 for a view drawing whatever its nodes hold), the widest a node
    // stands as a share of how far off the eye it lies, and how a seed tells how crowded its
    // prop stands: in octaves of props a square metre from `crowd_least` up, `crowd_steps` to an
    // octave.
    crowded_from: vec3<f32>,
    crowd_most: f32,
    split_share: f32,
    crowd_least: f32,
    crowd_steps: f32,
    // Whom the view's camera follows, and how far a lift moves this frame: none for a view that
    // lifts nothing off.
    subject: vec3<f32>,
    lift_step: f32,
    // How far the subject reaches up and down from where it is followed, and whether everything
    // clears where it hides the subject, whether it fades or not, as for a subject framed whole.
    subject_span: vec3<f32>,
    clears_all: u32,
    // The part of a building the subject stands in, as an instance tells its own: what of that
    // building lies over the subject's storey is lifted off. None for a subject under the sky.
    lifted: u32,
    // How many of `chunks` the view sees this frame: the buffer keeps the larger size it was
    // written at for a frame that saw more, so its length doesn't tell.
    chunks_seen: u32,
    // Whether what fades clears where it hides the subject: none for a view that draws every
    // prop whole.
    clears: u32,
    // How far the subject reaches out from its middle line.
    subject_girth: f32,
    // How far the lamp whose shadows the view is of shines, in metres: 0 for every other view.
    range: f32,
    // From where what is strewn over the ground thins out, and where nothing of it is left, off
    // the eye the props are crowded from: 0 and 0 for as far as it stands.
    covered_start: f32,
    covered: f32,
}


struct Instance {
    x: f32,
    y: f32,
    z: f32,
    yaw: f32,
    scale: f32,
    prop: u32,
    seed: u32,
    // Its chunk's anchor, by its place among `anchors`, which it stands east and south of.
    anchor: u32,
    // How far its up axis leans east and south once turned, as two signed normalized halves.
    lean: u32,
    // The part of a building it is or stands in: the building's place among its area's and one
    // in the upper bits, none for no building, and the storey in the lowest eight.
    housed: u32,
}

// A prop as the view draws it: the middle of its model's box and the radius round it holding the
// box, the box's widest span, its parts among `parts`, none when nothing of it is drawn, and the
// commands drawing its impostor and its box.
struct Prop {
    x: f32,
    y: f32,
    z: f32,
    radius: f32,
    extent: f32,
    first_part: u32,
    parts: u32,
    // Whether it clears away where it hides the camera's subject, tested by the box `half` each
    // way of the middle.
    fades: u32,
    half_x: f32,
    half_y: f32,
    half_z: f32,
    translucency: f32,
    // How far its instances vary in brightness, as a share of its own, and in hue, in radians.
    brightness: f32,
    hue: f32,
}

// A part's levels among `levels`, finest first.
struct Part {
    first_level: u32,
    levels: u32,
}

// How far a level strays from the full mesh, in the model's own units, and the command drawing it.
struct Level {
    strays: f32,
    command: u32,
}

struct Command {
    index_count: u32,
    instance_count: atomic<u32>,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
}

struct Commands {
    drawn: atomic<u32>,
    missing: atomic<u32>,
    commands: array<Command>,
}

@group(0) @binding(0) var<uniform> view: CullView;
@group(0) @binding(1) var<storage, read> instances: array<Instance>;
// The chunks the view may see: each one's first instance among `instances`, how many it has,
// whether they are strewn over the ground, and last how many instances the chunks before it hold, so every thread finds its instance.
@group(0) @binding(2) var<storage, read> chunks: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read> props: array<Prop>;
@group(0) @binding(4) var<storage, read> parts: array<Part>;
@group(0) @binding(5) var<storage, read> levels: array<Level>;
@group(0) @binding(6) var<storage, read_write> commands: Commands;
// Each drawn instance by its place among `instances`, the scale it is drawn at, whether it clears
// where it hides the camera's subject, and how far it fades in.
@group(0) @binding(7) var<storage, read_write> drawn: array<vec4<u32>>;
// How far each instance shows, by its place among `instances`: 1 whole, 0 lifted off.
@group(0) @binding(8) var<storage, read_write> shown: array<f32>;
// Each prop's layer of the impostor atlas and that of what glows of it, each one more than it is:
// 0 for none.
@group(0) @binding(9) var<storage, read> impostors: array<vec2<u32>>;
// Where each chunk's anchor lies east and south of the views' origin, by its place among the
// arena's anchors.
@group(0) @binding(10) var<storage, read> anchors: array<vec2<f32>>;

// What the lit passes keep of the listed instances: the view's own matrices, the pyramid of the
// depth the prepass drew (each texel of a level the farthest of the four under it, 0 where
// nothing was drawn), and the commands and listings kept for the instances that depth doesn't
// hide whole.
struct Occlusion {
    view_from_world: mat4x4<f32>,
    clip_from_view: mat4x4<f32>,
}
@group(1) @binding(0) var<uniform> occlusion: Occlusion;
@group(1) @binding(1) var pyramid: texture_2d<f32>;
@group(1) @binding(2) var<storage, read_write> kept_commands: Commands;
@group(1) @binding(3) var<storage, read_write> kept: array<vec4<u32>>;

const THREADS: u32 = 64u;
const PLACERS: u32 = 256u;
const GROUPS_A_ROW: u32 = 65535u;

// The workgroups a pass is spread over are laid out in rows of `GROUPS_A_ROW`, as many rows as
// they take: the thread `thread` of `group` is the nth of the pass.
fn nth_of(group: vec3<u32>, thread: u32) -> u32 {
    return (group.y * GROUPS_A_ROW + group.x) * THREADS + thread;
}

@compute @workgroup_size(64)
fn count(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) thread: u32) {
    let chunk = chunk_of(nth_of(group, thread));
    if chunk.y > 0u {
        count_instance(chunk.x, chunk.z != 0u);
    }
}

// The chunk holding the `nth` instance of all the chunks hold: the instance's place among
// `instances`, 1 while there is one, and whether it is strewn over the ground.
fn chunk_of(nth: u32) -> vec3<u32> {
    var low = 0u;
    var high = view.chunks_seen;
    while high - low > 1u {
        let middle = (low + high) / 2u;
        if chunks[middle].w <= nth {
            low = middle;
        } else {
            high = middle;
        }
    }
    let chunk = chunks[low];
    let at = nth - chunk.w;
    return vec3<u32>(chunk.x + at, u32(at < chunk.y), chunk.z);
}

var<workgroup> stripes: array<u32, 256>;

// Each thread sums a stripe of the commands' counts, the stripes are summed up in turn, and each
// thread then lays its stripe's regions out from where the stripes before it end.
@compute @workgroup_size(256)
fn place(@builtin(local_invocation_index) thread: u32) {
    let all = arrayLength(&commands.commands);
    let stripe = (all + PLACERS - 1u) / PLACERS;
    let low = min(thread * stripe, all);
    let high = min(low + stripe, all);
    var counted = 0u;
    for (var command = low; command < high; command++) {
        counted += atomicLoad(&commands.commands[command].instance_count);
    }
    stripes[thread] = counted;
    workgroupBarrier();
    if thread == 0u {
        var before = 0u;
        for (var at = 0u; at < PLACERS; at++) {
            let here = stripes[at];
            stripes[at] = before;
            before += here;
        }
    }
    workgroupBarrier();
    var first = stripes[thread];
    for (var command = low; command < high; command++) {
        commands.commands[command].first_instance = first;
        first += atomicExchange(&commands.commands[command].instance_count, 0u);
    }
}

@compute @workgroup_size(64)
fn list(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) thread: u32) {
    let chunk = chunk_of(nth_of(group, thread));
    if chunk.y > 0u {
        list_instance(chunk.x, chunk.z != 0u);
    }
}

// Starts the kept commands anew: each as listed, from where its listings begin, holding none yet.
@compute @workgroup_size(64)
fn reset_kept(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) thread: u32) {
    let command = nth_of(group, thread);
    if command >= arrayLength(&commands.commands) {
        return;
    }
    atomicStore(&kept_commands.commands[command].instance_count, 0u);
}

// Keeps the `nth` listing for the lit passes unless the depth the prepass drew hides its instance
// whole.
@compute @workgroup_size(64)
fn occlude(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) thread: u32) {
    let nth = nth_of(group, thread);
    let last = arrayLength(&commands.commands) - 1u;
    let listed = commands.commands[last].first_instance
        + atomicLoad(&commands.commands[last].instance_count);
    if nth >= listed {
        return;
    }
    let listing = drawn[nth];
    if hidden(listing) {
        return;
    }
    let command = command_of(nth);
    let slot = atomicAdd(&kept_commands.commands[command].instance_count, 1u);
    kept[kept_commands.commands[command].first_instance + slot] = listing;
}

// The command whose listings hold the `nth`: the last to begin at or before it.
fn command_of(nth: u32) -> u32 {
    var low = 0u;
    var high = arrayLength(&commands.commands);
    while high - low > 1u {
        let middle = (low + high) / 2u;
        if commands.commands[middle].first_instance <= nth {
            low = middle;
        } else {
            high = middle;
        }
    }
    return low;
}

// Whether the depth the prepass drew hides the instance `listing` draws whole: its sphere lies
// wholly farther than the farthest depth under its outline on screen. A sphere reaching the near
// plane is never hidden, nor is anything from a view with no perspective.
fn hidden(listing: vec4<u32>) -> bool {
    let instance = instance_at(listing.x);
    if view.orthographic != 0u || instance.prop >= arrayLength(&props) {
        return false;
    }
    let prop = props[instance.prop];
    let scale = bitcast<f32>(listing.y);
    let turn = turn_of(instance);
    let radius = prop.radius * scale;
    let seen = occlusion.view_from_world * vec4<f32>(center_of(instance, prop, turn, scale), 1.0);
    let nearest_z = seen.z + radius;
    if nearest_z >= -occlusion.clip_from_view[3][2] {
        return false;
    }
    var low = vec2<f32>(1.0);
    var high = vec2<f32>(0.0);
    for (var corner = 0u; corner < 8u; corner++) {
        let off = vec3<f32>(
            select(-radius, radius, (corner & 1u) != 0u),
            select(-radius, radius, (corner & 2u) != 0u),
            select(-radius, radius, (corner & 4u) != 0u),
        );
        let clip = occlusion.clip_from_view * vec4<f32>(seen.xyz + off, 1.0);
        let uv = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5;
        low = min(low, uv);
        high = max(high, uv);
    }
    low = clamp(low, vec2<f32>(0.0), vec2<f32>(1.0));
    high = clamp(high, vec2<f32>(0.0), vec2<f32>(1.0));
    let nearest = occlusion.clip_from_view * vec4<f32>(0.0, 0.0, nearest_z, 1.0);
    return nearest.z / nearest.w < farthest_under(low, high);
}

// The farthest depth the prepass drew under the outline from `low` to `high` over the screen,
// as the pyramid holds it: read from the level whose texels span the outline, the four from its
// top-left corner.
fn farthest_under(low: vec2<f32>, high: vec2<f32>) -> f32 {
    let span = (high - low) * vec2<f32>(textureDimensions(pyramid, 0));
    let level = clamp(
        i32(ceil(log2(max(max(span.x, span.y), 1.0)))),
        0,
        i32(textureNumLevels(pyramid)) - 1,
    );
    let size = textureDimensions(pyramid, level);
    let top_left = min(vec2<u32>(low * vec2<f32>(size)), size - 1u);
    let next = min(top_left + 1u, size - 1u);
    return min(
        min(
            textureLoad(pyramid, top_left, level).x,
            textureLoad(pyramid, vec2<u32>(next.x, top_left.y), level).x,
        ),
        min(
            textureLoad(pyramid, vec2<u32>(top_left.x, next.y), level).x,
            textureLoad(pyramid, next, level).x,
        ),
    );
}

// An instance as the view sees it: whether it does at all, how far it shows for being lifted
// off, the scale it is drawn at, how far a level may stray from the full mesh in the model's own
// units, and how far it fades into each of its representations: its model, its impostor and its
// box, 0 for one not drawn.
struct Sighted {
    seen: bool,
    shown: f32,
    scale: f32,
    allowed: f32,
    prop: Prop,
    turn: vec4<f32>,
    model: f32,
    impostor: f32,
    proxy: f32,
    missing: bool,
}

fn count_instance(index: u32, strewn: bool) {
    let instance = instance_at(index);
    let sighted = sight(index, instance, strewn);
    if !sighted.seen {
        return;
    }
    atomicAdd(&commands.drawn, 1u);
    if sighted.missing {
        atomicAdd(&commands.missing, 1u);
    }
    let prop = sighted.prop;
    if sighted.model > 0.0 {
        for (var part = prop.first_part; part < prop.first_part + prop.parts; part++) {
            let level = levels[coarsest_within(parts[part], sighted.allowed)];
            atomicAdd(&commands.commands[level.command].instance_count, 1u);
        }
    }
    if sighted.impostor > 0.0 {
        atomicAdd(&commands.commands[impostors_command()].instance_count, 1u);
    }
    if sighted.proxy > 0.0 {
        atomicAdd(&commands.commands[proxies_command()].instance_count, 1u);
    }
}

fn list_instance(index: u32, strewn: bool) {
    let instance = instance_at(index);
    let sighted = sight(index, instance, strewn);
    if view.lift_step > 0.0 && sighted.seen {
        shown[index] = sighted.shown;
    }
    if !sighted.seen {
        return;
    }
    let prop = sighted.prop;
    let clearing = clears(instance, prop, sighted.turn);
    let shown = sighted.shown;
    if sighted.model > 0.0 {
        let listed = listing(index, sighted.scale, clearing, sighted.model * shown);
        for (var part = prop.first_part; part < prop.first_part + prop.parts; part++) {
            let level = levels[coarsest_within(parts[part], sighted.allowed)];
            list_in(level.command, listed);
        }
    }
    if sighted.impostor > 0.0 {
        list_in(impostors_command(), listing(index, sighted.scale, clearing, sighted.impostor * shown));
    }
    if sighted.proxy > 0.0 {
        list_in(proxies_command(), listing(index, sighted.scale, clearing, sighted.proxy * shown));
    }
}

// The commands drawing every impostor and every box: the last two.
fn impostors_command() -> u32 {
    return arrayLength(&commands.commands) - 2u;
}

fn proxies_command() -> u32 {
    return arrayLength(&commands.commands) - 1u;
}

fn list_in(command: u32, listed: vec4<u32>) {
    let slot = atomicAdd(&commands.commands[command].instance_count, 1u);
    drawn[commands.commands[command].first_instance + slot] = listed;
}

// A drawn instance as the stages read it: its place, its scale, whether it clears, and how far it
// fades in, packed as `instance.wesl` unpacks them.
fn listing(index: u32, scale: f32, clearing: f32, faded_in: f32) -> vec4<u32> {
    let packed = u32(clamp(faded_in, 0.0, 1.0) * 65535.0);
    return vec4<u32>(index, bitcast<u32>(scale), bitcast<u32>(clearing), packed);
}

// The instance at `index` among `instances`, where it stands from the views' origin.
fn instance_at(index: u32) -> Instance {
    var instance = instances[index];
    let offset = anchors[instance.anchor];
    instance.x += offset.x;
    instance.z += offset.y;
    return instance;
}

fn sight(index: u32, instance: Instance, strewn: bool) -> Sighted {
    var sighted: Sighted;
    sighted.seen = false;
    if instance.prop >= arrayLength(&props) {
        return sighted;
    }
    let prop = props[instance.prop];
    if prop.radius <= 0.0 {
        return sighted;
    }
    sighted.shown = lifted_share(index, instance);
    if sighted.shown <= 0.0 {
        return sighted;
    }
    let turn = turn_of(instance);
    if holds_the_eye(instance, prop, turn) {
        return sighted;
    }
    let center = center_of(instance, prop, turn, instance.scale);
    if !in_frustum(center, prop.radius * instance.scale) {
        return sighted;
    }
    if view.horizon > 0.0
        && thinned_out(distance(center, view.eye), view.horizon_start, view.horizon, instance.seed) {
        return sighted;
    }
    if strewn && view.covered > 0.0
        && thinned_out(distance(center, view.crowded_from), view.covered_start, view.covered, instance.seed) {
        return sighted;
    }
    let off = distance(center, view.eye);
    let pixels_per_meter = pixels_per_meter_at(off);
    var scale = instance.scale;
    let across = prop.extent * scale * pixels_per_meter;
    if across < view.grain_pixels {
        let grains = across / view.grain_pixels;
        let spanned = grains * grains;
        let fewest = view.fewest_pixels / view.grain_pixels;
        if seed_share(instance.seed) >= min(spanned, 2.0 * (spanned - fewest * fewest)) {
            return sighted;
        }
        scale /= max(grains, 1e-6);
    }
    if counted_out(instance.seed, center) {
        return sighted;
    }
    sighted.seen = true;
    sighted.scale = scale;
    sighted.allowed = view.stray_pixels / (pixels_per_meter * scale);
    sighted.prop = prop;
    sighted.turn = turn;
    // How far across the band the instance lies: 1 all model, 0 all impostor.
    let share = clamp((across - handing_over_at(off)) / max(view.band_pixels, 1e-6) + 0.5, 0.0, 1.0);
    let has_model = prop.parts > 0u;
    let has_impostor = impostors[instance.prop].x != 0u;
    sighted.model = 0.0;
    sighted.impostor = 0.0;
    sighted.proxy = 0.0;
    sighted.missing = false;
    if share > 0.0 {
        if has_model {
            sighted.model = share;
        } else {
            sighted.missing = true;
            if has_impostor {
                sighted.impostor = 1.0;
            } else {
                sighted.proxy = 1.0;
            }
        }
    }
    if share < 1.0 {
        if has_impostor {
            sighted.impostor = max(sighted.impostor, 1.0 - share);
        } else if has_model {
            sighted.model = 1.0;
        } else {
            sighted.missing = true;
            sighted.proxy = 1.0;
        }
    }
    return sighted;
}

// The middle of the band where an instance `off` metres from the eye gives its model over to its
// impostor: where its picture stands sharp as far off as the view's focus, the player's prop
// detail easing it in from there to fully at `EASED_PAST` times as far.
fn handing_over_at(off: f32) -> f32 {
    if view.focus <= 0.0 {
        return view.eased_pixels;
    }
    let past = smoothstep(view.focus, view.focus * EASED_PAST, off);
    return mix(view.impostor_pixels, view.eased_pixels, past);
}

const EASED_PAST: f32 = 2.0;

// How far the instance stands in the way of the view's subject, the share of it that clears
// where it hides them: one whose prop fades, in a view that clears; and in a view that clears
// everything, any but one whose box holds the eye or the subject, as a room's or the floor's
// does. How far is `in_the_way`'s rule, of `clearing.rs`.
fn clears(instance: Instance, prop: Prop, turn: vec4<f32>) -> f32 {
    if view.clears == 0u || (prop.fades == 0u && view.clears_all == 0u) {
        return 0.0;
    }
    let low = vec3<f32>(prop.x - prop.half_x, prop.y - prop.half_y, prop.z - prop.half_z);
    let high = vec3<f32>(prop.x + prop.half_x, prop.y + prop.half_y, prop.z + prop.half_z);
    let at = vec3<f32>(instance.x, instance.y, instance.z);
    let eye = local_of(view.eye, at, turn, instance.scale);
    let foot = local_of(view.subject - view.subject_span, at, turn, instance.scale);
    let middle = local_of(view.subject, at, turn, instance.scale);
    let top = local_of(view.subject + view.subject_span, at, turn, instance.scale);
    if prop.fades == 0u && (within(eye, low, high) || within(foot, low, high)
        || within(middle, low, high) || within(top, low, high)) {
        return 0.0;
    }
    return in_the_way(low, high, eye, foot, top, view.subject_girth / instance.scale);
}

// How far the box from `low` to `high` stands in the way of the sight from `eye` of a body from
// `foot` to `top`, `girth` thick, as `in_the_way` of `clearing.rs` judges it.
fn in_the_way(low: vec3<f32>, high: vec3<f32>, eye: vec3<f32>, foot: vec3<f32>, top: vec3<f32>, girth: f32) -> f32 {
    let missed = missed_by(low, high, eye, foot, top, girth);
    if girth <= 0.0 {
        return select(0.0, 1.0, missed <= 0.0);
    }
    return 1.0 - smoothstep(0.0, 1.0, (missed - girth) / girth);
}

// How far a sight line from `eye` to the middle line from `foot` to `top` passes outside the box
// from `low` to `high` at the nearest, as `missed_by` of `clearing.rs` finds it.
fn missed_by(low: vec3<f32>, high: vec3<f32>, eye: vec3<f32>, foot: vec3<f32>, top: vec3<f32>, girth: f32) -> f32 {
    let reach = vec3<f32>(2.0 * max(girth, 0.0));
    let lowest = min(eye, min(foot, top));
    let highest = max(eye, max(foot, top));
    if any(lowest - reach > high) || any(highest + reach < low) {
        return FAR;
    }
    let golden = (sqrt(5.0) - 1.0) / 2.0;
    var least = 0.0;
    var most = 1.0;
    var left = most - golden * (most - least);
    var right = least + golden * (most - least);
    var at_left = nearest_across(left, low, high, eye, foot, top);
    var at_right = nearest_across(right, low, high, eye, foot, top);
    for (var narrowed = 0u; narrowed < NARROWINGS; narrowed++) {
        if at_left <= at_right {
            most = right;
            right = left;
            at_right = at_left;
            left = most - golden * (most - least);
            at_left = nearest_across(left, low, high, eye, foot, top);
        } else {
            least = left;
            left = right;
            at_left = at_right;
            right = least + golden * (most - least);
            at_right = nearest_across(right, low, high, eye, foot, top);
        }
    }
    return min(min(at_left, at_right), min(nearest_across(0.0, low, high, eye, foot, top),
        nearest_across(1.0, low, high, eye, foot, top)));
}

// How near the slice of the sight lines `share` of the way from the eye to the body passes the
// box, at its nearest point.
fn nearest_across(share: f32, low: vec3<f32>, high: vec3<f32>, eye: vec3<f32>, foot: vec3<f32>, top: vec3<f32>) -> f32 {
    let golden = (sqrt(5.0) - 1.0) / 2.0;
    var least = 0.0;
    var most = 1.0;
    var left = most - golden * (most - least);
    var right = least + golden * (most - least);
    var at_left = outside_at(share, left, low, high, eye, foot, top);
    var at_right = outside_at(share, right, low, high, eye, foot, top);
    for (var narrowed = 0u; narrowed < NARROWINGS; narrowed++) {
        if at_left <= at_right {
            most = right;
            right = left;
            at_right = at_left;
            left = most - golden * (most - least);
            at_left = outside_at(share, left, low, high, eye, foot, top);
        } else {
            least = left;
            left = right;
            at_left = at_right;
            right = least + golden * (most - least);
            at_right = outside_at(share, right, low, high, eye, foot, top);
        }
    }
    return min(min(at_left, at_right), min(outside_at(share, 0.0, low, high, eye, foot, top),
        outside_at(share, 1.0, low, high, eye, foot, top)));
}

// How far the point `share` of the way from the eye toward the body's middle line, `toward` of
// the way up it, lies outside the box, the farthest each way along its axes.
fn outside_at(share: f32, toward: f32, low: vec3<f32>, high: vec3<f32>, eye: vec3<f32>, foot: vec3<f32>, top: vec3<f32>) -> f32 {
    let to = foot + (top - foot) * toward;
    let point = eye + (to - eye) * share;
    let off = abs(point - 0.5 * (low + high)) - 0.5 * (high - low);
    return max(off.x, max(off.y, off.z));
}

// How many times the search for the sight line nearest a box narrows its span, each time to the
// golden ratio's share of it, as `clearing.rs` does.
const NARROWINGS: u32 = 24u;

// How far a box lies off sight lines that pass nowhere near it.
const FAR: f32 = 3.0e38;

// How far the instance at `index` shows this frame for being lifted off: a step toward gone
// from how far it showed while it lies over the storey of the building the subject stands in,
// and toward whole once it doesn't; for a view that moves no lift, gone or whole at once.
fn lifted_share(index: u32, instance: Instance) -> f32 {
    let wanted = select(1.0, 0.0, lifted_off(instance));
    if view.lift_step <= 0.0 {
        return wanted;
    }
    let was = shown[index];
    return was + clamp(wanted - was, -view.lift_step, view.lift_step);
}

// Whether `point` lies in the box from `low` to `high`.
fn within(point: vec3<f32>, low: vec3<f32>, high: vec3<f32>) -> bool {
    return all(point >= low) && all(point <= high);
}

// Whether the instance is of the building the view's subject stands in, over the storey the
// subject is on: its roof, a storey above or what stands on one, which the view leaves out.
fn lifted_off(instance: Instance) -> bool {
    return view.lifted != 0u && instance.housed >> 8u == view.lifted >> 8u
        && (instance.housed & 0xffu) > (view.lifted & 0xffu);
}

// Whether the instance is one that clears in a view that clears, and the eye stands inside its
// box: then it hides the whole picture, not only the subject, and the view leaves it out. Not a
// part of a building, which an eye inside it is in a room of: its walls still stand round it.
fn holds_the_eye(instance: Instance, prop: Prop, turn: vec4<f32>) -> bool {
    if view.clears == 0u || prop.fades == 0u || instance.housed != 0u {
        return false;
    }
    let low = vec3<f32>(prop.x - prop.half_x, prop.y - prop.half_y, prop.z - prop.half_z);
    let high = vec3<f32>(prop.x + prop.half_x, prop.y + prop.half_y, prop.z + prop.half_z);
    let at = vec3<f32>(instance.x, instance.y, instance.z);
    let eye = local_of(view.eye, at, turn, instance.scale);
    return within(eye, low, high);
}

// Where `world` lies in the model's own metres, for an instance standing at `at`, turned by
// `turn` and grown `scale` times.
fn local_of(world: vec3<f32>, at: vec3<f32>, turn: vec4<f32>, scale: f32) -> vec3<f32> {
    return turned(vec4<f32>(-turn.xyz, turn.w), world - at) / scale;
}

// The middle of `prop`'s sphere for `instance`, turned by `turn` and drawn `scale` times its
// size.
fn center_of(instance: Instance, prop: Prop, turn: vec4<f32>, scale: f32) -> vec3<f32> {
    let middle = vec3<f32>(prop.x, prop.y, prop.z) * scale;
    return vec3<f32>(instance.x, instance.y, instance.z) + turned(turn, middle);
}

// The quaternion an instance is turned by: about the up axis by its yaw, then along the shortest
// arc that leans its up axis as its record says.
fn turn_of(instance: Instance) -> vec4<f32> {
    let half = 0.5 * instance.yaw;
    let lean = unpack2x16snorm(instance.lean);
    let up = vec3<f32>(lean.x, sqrt(max(1.0 - dot(lean, lean), 0.0)), lean.y);
    let tilt = normalize(vec4<f32>(up.z, 0.0, -up.x, 1.0 + up.y));
    let yaw = vec4<f32>(0.0, sin(half), 0.0, cos(half));
    return vec4<f32>(tilt.w * yaw.xyz + yaw.w * tilt.xyz + cross(tilt.xyz, yaw.xyz), tilt.w * yaw.w - dot(tilt.xyz, yaw.xyz));
}

// `way` turned by the quaternion `turn`.
fn turned(turn: vec4<f32>, way: vec3<f32>) -> vec3<f32> {
    return way + 2.0 * cross(turn.xyz, cross(turn.xyz, way) + turn.w * way);
}

// Whether a sphere about `center`, `radius` across, reaches into the view's frustum, and for a
// lamp's view into the lamp's range.
fn in_frustum(center: vec3<f32>, radius: f32) -> bool {
    if view.range > 0.0 && distance(center, view.eye) >= view.range + radius {
        return false;
    }
    for (var plane = 0u; plane < 6u; plane++) {
        var beyond = radius;
        if plane == 4u {
            if view.test_near == 0u {
                continue;
            }
            if view.casting_sine > 0.0 {
                beyond += max(center.y + radius - view.floor, 0.0) / view.casting_sine;
            }
        }
        if dot(view.planes[plane], vec4<f32>(center, 1.0)) + beyond <= 0.0 {
            return false;
        }
    }
    if view.seen_through_any != 0u && view.casting_sine > 0.0 {
        let fallen = view.falls * (max(center.y + radius - view.floor, 0.0) / view.casting_sine);
        for (var plane = 0u; plane < 6u; plane++) {
            let stands = dot(view.seen_through[plane], vec4<f32>(center, 1.0));
            let falls = stands + dot(view.seen_through[plane].xyz, fallen);
            if max(stands, falls) + radius + view.softened <= 0.0 {
                return false;
            }
        }
    }
    return true;
}

fn pixels_per_meter_at(distance: f32) -> f32 {
    if view.orthographic != 0u {
        return view.pixels_at_a_meter;
    }
    return view.pixels_at_a_meter / max(distance, view.near);
}

// The coarsest of `part`'s levels straying by no more than `allowed`, else its finest.
fn coarsest_within(part: Part, allowed: f32) -> u32 {
    var chosen = part.first_level;
    for (var level = part.first_level + 1u; level < part.first_level + part.levels; level++) {
        if levels[level].strays <= allowed {
            chosen = level;
        }
    }
    return chosen;
}

// Whether an instance `off` metres from the eye is left out for lying toward where its kind ends:
// all of them past `end`, and a share of them growing from none to all from `start` to it, by
// their seeds, so they thin out instead of ending on a line. Those drawing the highest
// shares go first: the ones a view thins away soonest for their size too, which of a stand are
// its smallest.
fn thinned_out(off: f32, start: f32, end: f32, seed: u32) -> bool {
    let thinned = clamp((off - start) / (end - start), 0.0, 1.0);
    return seed_share(seed) >= 1.0 - thinned;
}

// Whether a node as wide as the widest that may stand where an instance seeded `seed` stands, its
// middle at `center`, leaves it out for its count: so the props drawn there follow how far off
// they lie alone, whichever node stands.
fn counted_out(seed: u32, center: vec3<f32>) -> bool {
    let code = (seed >> 8u) & 0xffu;
    if view.crowd_most <= 0.0 || code == 0u {
        return false;
    }
    let crowd = exp2(f32(code) / view.crowd_steps + view.crowd_least);
    let side = view.split_share * distance(center, view.crowded_from);
    return crowd * side * side > view.crowd_most;
}

// An instance's seed as a share between 0 and 1.
fn seed_share(seed: u32) -> f32 {
    return f32(seed >> 16u) / 65536.0;
}
