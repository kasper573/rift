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

// How much of the pixel `pixel` of a surface at `world` the clearing keeps, of a thing standing as
// far `in_the_way` of the subject as `in_the_way` of `clearing.rs` judges: what `cleared_share`
// leaves of it, dropping it where the pass doesn't draw that much of it. A thing standing
// aside clears none of itself, however near the subject it shows on the picture, and so shows no
// cut where it hides nothing. The camera's picture draws its solid passes without any pixel the
// clearing takes any of, so the world behind shows there whole, and then, blended over it, its veil
// (`VEIL`): every pixel the clearing takes some but not all of, as translucent as the share it
// takes, and of the surfaces lying over one another there the nearest alone (`VEIL_NEAREST`). A
// tree is many leaves deep: blended one over another they would add up to a solid tree wherever
// the clearing keeps a little of each, and show its far side over its near one. A blend is what
// keeps the clearing's soft edge even while the camera moves: the picture's smoothing over the
// frames turns pixels dropped by a dither into a translucency only while it holds still, and
// leaves them as blotches while it moves. A light's shadow map keeps every pixel.
fn clear_at(pixel: vec2<f32>, world: vec3<f32>, clearing: Clearing, in_the_way: f32) -> f32 {
    var share = 0.0;
    if PICTURE {
        let facing = normalize(cross(dpdxFine(world), dpdyFine(world)));
        if clearing.radius > 0.0 && in_the_way > 0.0 {
            let toward_eye = select(-facing, facing, dot(facing, view.world_position - world) >= 0.0);
            share = cleared_share(pixel, world, toward_eye, clearing, in_the_way);
        }
    }
    if VEIL {
        if share <= 0.0 || share >= 1.0 {
            discard;
        }
    } else if share > 0.0 {
        discard;
    }
    return 1.0 - share;
}

// How much of the surface at `world`, showing at `pixel` and facing the eye along `facing`, the
// clearing takes of a thing standing `in_the_way` that far: all of it within a circle on the
// picture round the subject's middle, as wide as the clearing's radius where the subject stands,
// softening out from `RIM` of the way to its edge; and none of it outside. What clears only in part
// clears within a circle that much smaller, rather than thinning over the whole of it: past its own
// circle it stays solid, so it shows through the soft edge of whatever clears before it. Only what stands before the subject, between it and the eye,
// clears: a surface level with the body beside it on the picture, or behind it, keeps whole, and
// one coming before it clears in step, wholly once it stands as far before the body as the body
// is girth. Nor does a surface with the body on its eye's side, which can hide none of it however
// near the eye it stands: a wall of the room the subject stands in, or one it walks along, keeps
// whole round them, where cutting it would show the world behind it; one the subject stands
// behind clears in step as the subject's middle line passes behind it. Nor does what lies under
// the subject's feet, the floor they stand on, before them as much as under them: an eye over the
// feet sees nothing of the body past anything lower than them. Nor what lies level under the
// subject's top, as the steps of a flight they climb do, or a floor, a deck or a table they stand
// by: what is walked on stays whole round whoever walks on it, and only what lies over their
// head, or stands upright before them, clears.
fn cleared_share(
    pixel: vec2<f32>,
    world: vec3<f32>,
    facing: vec3<f32>,
    clearing: Clearing,
    in_the_way: f32,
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
    let off = distance(pixel, center);
    if off >= reach * in_the_way {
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
    let behind = -min(dot(facing, clearing.foot - world), dot(facing, clearing.top - world));
    let far = reach * in_the_way * in_step(before, clearing.girth) * in_step(behind, clearing.girth);
    if off >= far {
        return 0.0;
    }
    return 1.0 - smoothstep(RIM, 1.0, off / far);
}

// How much a surface `past` the body's side of it by that far clears, for a body `girth` thick:
// none short of it, all of it once a girth past, and for a subject with no girth all past it.
fn in_step(past: f32, girth: f32) -> f32 {
    if girth <= 0.0 {
        return select(0.0, 1.0, past > 0.0);
    }
    return smoothstep(0.0, girth, past);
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

// Whether the pass draws the clearing's veil over the camera's picture: only what clears, only
// where the clearing takes some but not all of it, blended as translucent as what it keeps.
@if(CLEARING_VEIL)
const VEIL: bool = true;
@else
const VEIL: bool = false;

// Whether the pass finds the nearest surface of the veil at each pixel, writing its depth alone,
// for the veil then to be lit there and nowhere behind it.
@if(CLEARING_VEIL_NEAREST)
const VEIL_NEAREST: bool = true;
@else
const VEIL_NEAREST: bool = false;

// Whether the pass draws a camera's picture rather than a light's shadow map: every picture of
// the world writes its motion for its smoothing, and a shadow map writes none.
@if(PREPASS_PIPELINE && !MOTION_VECTOR_PREPASS)
const PICTURE: bool = false;
@else
const PICTURE: bool = true;
