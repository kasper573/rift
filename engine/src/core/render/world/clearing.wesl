import bevy_pbr::render::mesh_view_bindings::view;

// Where the clearing starts to soften, as a share of its radius.
const RIM: f32 = 0.55;

// The camera's subject, from its `foot` to its `top`, and how far round it a thing in its way
// clears: no clearing has a radius of 0.
struct Clearing {
    foot: vec3<f32>,
    radius: f32,
    top: vec3<f32>,
}

// Drops the pixel `pixel` of the surface at `world` when the clearing takes it: where the eye's
// sight goes on past the surface to within the clearing's radius of the subject, softening out to
// its rim, `shown` being how far that clearing has come (1 untouched, 0 all of it). A surface the
// subject stands in front of is never in its way, however near it shows on the picture, and nor
// is one the sight past which goes under the subject's feet, as the floor they stand on: an eye
// over them sees nothing of them past what lies below their feet. The
// cleared share of a pixel is dropped by a dither that shifts every frame where the picture
// settles, which the temporal anti-aliasing turns into a plain translucency, so the thing keeps
// its depth and its lighting and never shows its inside. Every pass of the frame drops the same
// pixels of the camera's picture; a light's shadow map keeps every one.
fn clear_at(pixel: vec2<f32>, world: vec3<f32>, shown: f32, clearing: Clearing) {
    if !PICTURE || shown >= 1.0 || clearing.radius <= 0.0 {
        return;
    }
    let way = sight_through(world);
    let span = clearing.top - clearing.foot;
    let off = world - clearing.foot;
    let along = dot(way, span);
    let askew = dot(span, span) - along * along;
    var share = 0.0;
    if askew > 1e-6 {
        share = clamp((dot(span, off) - along * dot(way, off)) / askew, 0.0, 1.0);
    }
    let nearest = clearing.foot + span * share;
    let past = dot(way, nearest - world);
    let passes = world + way * past;
    if past <= 0.0 || passes.y < clearing.foot.y {
        return;
    }
    let spread = distance(passes, nearest) / clearing.radius;
    let rim = smoothstep(RIM, 1.0, spread);
    let visibility = mix(rim, 1.0, shown);
    if dither(pixel) >= visibility {
        discard;
    }
}

// The way the eye looks through `world`: straight on through the view where it is orthographic.
fn sight_through(world: vec3<f32>) -> vec3<f32> {
    if view.clip_from_view[3][3] == 1.0 {
        return -normalize(view.world_from_view[2].xyz);
    }
    return normalize(world - view.world_position);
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
