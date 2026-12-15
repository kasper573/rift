import bevy_pbr::render::mesh_view_bindings::view;

// Where the clearing starts to soften, as a share of its radius.
const RIM: f32 = 0.55;

// How far below the subject's feet a surface still counts as lying under them, for the precision
// a surface's height is drawn at.
const UNDERFOOT: f32 = 0.01;

// How far up a surface faces, at least, to lie level rather than stand upright: more than half
// way, past 45 degrees.
const LEVEL: f32 = 0.70710677;

// The camera's subject, from its `foot` to its `top`, how far round it things in its way clear,
// and how far it reaches out from its middle line: no clearing has a radius of 0.
struct Clearing {
    foot: vec3<f32>,
    radius: f32,
    top: vec3<f32>,
    girth: f32,
}

// Drops the pixel `pixel` of a surface at `world` where the clearing takes it, as much of it as
// `cleared_share` says, by a dither that shifts every frame where the picture settles, which the
// temporal anti-aliasing turns into a plain translucency: the surface keeps its depth and its
// lighting and never shows its inside. Every pass of the camera's picture drops the same pixels;
// a light's shadow map keeps every one.
fn clear_at(pixel: vec2<f32>, world: vec3<f32>, clearing: Clearing) {
    if !PICTURE || clearing.radius <= 0.0 {
        return;
    }
    let facing = normalize(cross(dpdxFine(world), dpdyFine(world)));
    let toward_eye = select(-facing, facing, dot(facing, view.world_position - world) >= 0.0);
    if dither(pixel) < cleared_share(pixel, world, toward_eye, clearing) {
        discard;
    }
}

// How much of the surface at `world`, showing at `pixel` and facing the eye along `facing`, the
// clearing takes: all of it within a circle on the picture round the subject's middle, as wide
// as the clearing's radius where the subject stands, softening out from `RIM` of the way to its
// edge; and none of it outside. Only what stands before the subject, between it and the eye,
// clears: a surface level with the body beside it on the picture, or behind it, keeps whole, and
// one coming before it clears in step, wholly once it stands as far before the body as the body
// is girth. Nor does what lies under the subject's feet, the floor they stand on, before them as
// much as under them: an eye over the feet sees nothing of the body past anything lower than
// them. Nor what lies level under the subject's top, as the steps of a flight they climb do,
// or a floor, a deck or a table they stand by: what is walked on stays whole round whoever walks
// on it, and only what lies over their head, or stands upright before them, clears.
fn cleared_share(
    pixel: vec2<f32>,
    world: vec3<f32>,
    facing: vec3<f32>,
    clearing: Clearing,
) -> f32 {
    let eye = view.world_position;
    if eye.y > clearing.foot.y && world.y <= clearing.foot.y + UNDERFOOT {
        return 0.0;
    }
    if facing.y >= LEVEL && world.y < clearing.top.y {
        return 0.0;
    }
    let middle = 0.5 * (clearing.foot + clearing.top);
    let center = pixel_of(middle);
    let right = view.world_from_view[0].xyz;
    let reach = distance(pixel_of(middle + right * clearing.radius), center);
    let spread = distance(pixel, center) / max(reach, 1e-6);
    if spread >= 1.0 {
        return 0.0;
    }
    let foot = pixel_of(clearing.foot);
    let up = pixel_of(clearing.top) - foot;
    let length_squared = dot(up, up);
    var along = 0.0;
    if length_squared > 1e-6 {
        along = clamp(dot(pixel - foot, up) / length_squared, 0.0, 1.0);
    }
    let beside = mix(clearing.foot, clearing.top, along);
    let before = depth_of(beside) - clearing.girth - depth_of(world);
    return (1.0 - smoothstep(RIM, 1.0, spread)) * before_the_body(before, clearing.girth);
}

// How much a surface `before` its body's front clears, for a body `girth` thick: none behind
// it, all of it once it lies a girth before, and a subject with no girth clears all before it.
fn before_the_body(before: f32, girth: f32) -> f32 {
    if girth <= 0.0 {
        return select(0.0, 1.0, before > 0.0);
    }
    return smoothstep(0.0, girth, before);
}

// Where `world` shows on the picture, in the pixels a fragment's position is told in.
fn pixel_of(world: vec3<f32>) -> vec2<f32> {
    let clip = view.clip_from_world * vec4<f32>(world, 1.0);
    let ndc = clip.xy / clip.w;
    return view.viewport.xy + (vec2<f32>(ndc.x, -ndc.y) * 0.5 + 0.5) * view.viewport.zw;
}

// How far `world` lies before the eye, along the way it looks.
fn depth_of(world: vec3<f32>) -> f32 {
    return dot(world - view.world_position, -view.world_from_view[2].xyz);
}

// Interleaved gradient noise, stepped on by the golden ratio each frame, which the picture's
// settling over the frames blends into a translucency. A light's shadow map keeps nothing from
// one frame to the next for a stepping dither to settle over: there it holds still, or what it
// drops would flicker the shadow frame by frame.
fn dither(pixel: vec2<f32>) -> f32 {
    var p = pixel;
    if PICTURE {
        p += 5.588238 * f32(view.frame_count % 64u);
    }
    return fract(52.9829189 * fract(0.06711056 * p.x + 0.00583715 * p.y));
}

// Whether the pass draws a camera's picture rather than a light's shadow map: every picture of
// the world writes its motion for its smoothing, and a shadow map writes none.
@if(PREPASS_PIPELINE && !MOTION_VECTOR_PREPASS)
const PICTURE: bool = false;
@else
const PICTURE: bool = true;
