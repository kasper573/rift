// The field of cloud drifting over the ground, as every shader that reads it is composed with it:
// `FIELD` is where the shader holds how the field is told, by the names it is read by here, and
// `cloud_picture` and `cloud_sampler` the field's noises.

// How far along the ground the field is carried after whoever looks at it, so a sky can show it
// farther off than it lies: things that far move the less as the eye does. Its cover stays, as
// that is told of the ground under it.
var<private> cloud_follows: vec2<f32> = vec2<f32>(0.0);

// The field of cloud at a point of the world: how cloudy the sky is there, 0 clear to 1 thick, in
// x, and how far inside the cloud's edge the point lies in y, in the noise's own measure that
// the field is drawn from, negative outside it. The field lies at the clouds' height
// (`cloud_base`), drifting on the wind, and the sun casts its shadows where its rays carry them.
fn cloud_at(point: vec3<f32>) -> vec2<f32> {
    let edge = mix(FIELD.cloud_edges.x, FIELD.cloud_edges.y, saturate(cover_at(point.xz).x));
    let inside = cloud_read(point, 0) - edge;
    return vec2<f32>(smoothstep(0.0, FIELD.cloud_softness, inside), inside);
}

// How much water the cloud at a point of the world holds, 0 none to 1 as much as a storm cloud's:
// none where there is no cloud.
fn cloud_water_at(point: vec3<f32>) -> f32 {
    return cloud_and_water_at(point).y;
}

// How cloudy the sky is at a point of the world in x, as `cloud_at` tells it, and how much water the
// cloud there holds in y, as `cloud_water_at` does.
fn cloud_and_water_at(point: vec3<f32>) -> vec2<f32> {
    let cover = saturate(cover_at(point.xz));
    let edge = mix(FIELD.cloud_edges.x, FIELD.cloud_edges.y, cover.x);
    let cloudy = smoothstep(0.0, FIELD.cloud_softness, cloud_read(point, 0) - edge);
    if cloudy <= 0.0 {
        return vec2<f32>(0.0);
    }
    let water_edge = mix(FIELD.cloud_edges.z, FIELD.cloud_edges.w, cover.y);
    let held = smoothstep(water_edge, water_edge + FIELD.cloud_softness, cloud_read(point, 1));
    return vec2<f32>(cloudy, cloudy * held);
}

// How cloud covers the sky over the ground at `at`, from the render origin, in x, and how much of
// it holds water in y: blended between the four points of the cover's grid round it, and past
// the grid as at its nearest edge.
fn cover_at(at: vec2<f32>) -> vec2<f32> {
    let columns = u32(FIELD.cover_grid.w);
    let rows = arrayLength(&FIELD.cover) / columns;
    let last = vec2<f32>(f32(columns - 1u), f32(rows - 1u));
    let place = clamp((at - FIELD.cover_grid.xy) / FIELD.cover_grid.z, vec2<f32>(0.0), last);
    let low = min(vec2<u32>(floor(place)), vec2<u32>(max(columns, 2u) - 2u, max(rows, 2u) - 2u));
    let high = min(low + 1u, vec2<u32>(columns - 1u, rows - 1u));
    let share = place - vec2<f32>(low);
    let north = mix(FIELD.cover[low.y * columns + low.x].xy, FIELD.cover[low.y * columns + high.x].xy, share.x);
    let south = mix(FIELD.cover[high.y * columns + low.x].xy, FIELD.cover[high.y * columns + high.x].xy, share.x);
    return mix(north, south, share.y);
}

// The noise the field is drawn from in `channel`, its cloud in 0 and its water in 1, where the
// point lies under it: read more than once and blended, so the clouds never show where the noise
// repeats. The cloud is read three times, finely twice and once coarser, so clouds of every size
// lie among each other, and moved by the broad noise's swell, so they gather in banks with clear
// sky between; the water is read twice.
fn cloud_read(point: vec3<f32>, channel: i32) -> f32 {
    let at = (point.xz - cloud_follows) / FIELD.cloud_tile;
    let first = field_read(at, 0, channel);
    let second = field_read(at, 1, channel);
    if channel != 0 {
        return 0.5 + (first + second - 1.0) * 0.70710678;
    }
    let coarser = field_read(at, 2, 0);
    let blended = 0.5 + (first + second + coarser - 1.5) * 0.57735027;
    let swell = field_read(at, 3, 2) + field_read(at, 4, 2);
    return blended + (swell - 1.0) * 0.70710678 * FIELD.cloud_swing;
}

// The field's `channel` at `at`, in tiles from the render origin, by its read `read`.
fn field_read(at: vec2<f32>, read: i32, channel: i32) -> f32 {
    let turn = FIELD.cloud_reads[2 * read];
    let shift = FIELD.cloud_reads[2 * read + 1];
    return textureSampleLevel(cloud_picture, cloud_sampler, mat2x2<f32>(turn.xy, turn.zw) * at + shift.xy, 0.0)[channel];
}
