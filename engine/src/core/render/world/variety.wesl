// How an instance of a prop strays from its prop's colour, so no two of a kind stand alike.

// `color` strayed as `variety` says: its hue turned by `variety.y` radians round the grey axis,
// which keeps its brightness, then its brightness scaled by `variety.x` of itself.
fn varied(color: vec3<f32>, variety: vec2<f32>) -> vec3<f32> {
    let grey = vec3<f32>(0.57735027);
    let c = cos(variety.y);
    let s = sin(variety.y);
    let turned = color * c + cross(grey, color) * s + grey * dot(grey, color) * (1.0 - c);
    return max(turned, vec3<f32>(0.0)) * (1.0 + variety.x);
}

// Two draws between -1 and 1 of `seed`, far apart for neighbouring seeds.
fn draws(seed: u32) -> vec2<f32> {
    let mixed = vec2<u32>(mix_bits(seed), mix_bits(seed ^ 0x9e3779b9u));
    return vec2<f32>(mixed >> vec2<u32>(8u)) / 16777215.0 * 2.0 - 1.0;
}

// `value`'s bits mixed through.
fn mix_bits(value: u32) -> u32 {
    var x = value * 747796405u + 2891336453u;
    x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
    return (x >> 22u) ^ x;
}
