/*{
  "stage": "cover",
  "params": {
    "shade": {
      "default": 0.7,
      "min": 0.0,
      "max": 1.0
    },
    "brush": {
      "default": 0.05,
      "min": 0.0,
      "max": 0.5
    }
  }
}*/
// Blades in the ground's own colour, darker toward their roots, that lean with the wind and part
// round whoever walks through them.

fn sway(world: vec3<f32>, tip: f32) -> vec3<f32> {
    let foot = root().xz;
    return lean(world, tip, wind_lean(foot) + tread_push(world, tip, params.brush));
}

fn vfx(uv: vec2<f32>) -> vec4<f32> {
    let lit = sample(uv);
    let own = 0.92 + 0.16 * seed();
    return vec4<f32>(lit.rgb * own * mix(params.shade, 1.0, tip()), lit.a);
}
