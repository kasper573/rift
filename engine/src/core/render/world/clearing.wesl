import bevy_pbr::render::mesh_view_bindings::view;

// Where the clearing starts to soften, as a share of its radius.
const RIM: f32 = 0.55;

// Drops the pixel when the clearing takes it: a thing standing in front of the camera's subject
// is cleared in a circle of `focus_radius` around `focus`, where the subject shows, softening out
// to its rim, `shown` being how far that clearing has come (1 untouched, 0 the whole circle). The
// cleared share of a pixel is dropped by a dither that shifts every frame where the picture
// settles, which the temporal anti-aliasing turns into a plain translucency, so the thing keeps
// its depth and its lighting and never shows its inside. Every pass of the frame drops the same
// pixels of the camera's picture; a light's shadow map keeps every one.
fn clear_at(pixel: vec2<f32>, shown: f32, focus: vec2<f32>, focus_radius: f32) {
    if !PICTURE {
        return;
    }
    let spread = distance(pixel, focus) / max(focus_radius, 1.0);
    let rim = smoothstep(RIM, 1.0, spread);
    let visibility = mix(rim, 1.0, shown);
    if dither(pixel) >= visibility {
        discard;
    }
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
