/*{
  "stage": "liquid",
  "params": {
    "waves": {
      "default": 0.05,
      "min": 0.0,
      "max": 0.5
    },
    "foam": {
      "default": 0.4,
      "min": 0.0,
      "max": 1.0
    }
  }
}*/
// A still sheet under small crossing waves the wind raises: the bed bent through it, the sky
// mirrored on it and a thin line of foam along its shore.

fn slope(at: vec2<f32>, way: vec2<f32>, long: f32, pace: f32) -> vec2<f32> {
    return way * cos(dot(at, way) * 6.2831855 / long + weather.time * pace);
}

fn vfx(uv: vec2<f32>) -> vec4<f32> {
    let at = position().xz;
    let blown = 0.3 + 0.7 * wind_gust(at) * length(weather.wind);
    let raised = slope(at, vec2<f32>(0.8, 0.6), 1.9, 1.7)
        + slope(at, vec2<f32>(-0.45, 0.89), 1.3, 2.1)
        + slope(at, vec2<f32>(0.96, -0.28), 0.7, 2.9) * 0.5;
    let tilt = raised * params.waves * blown;
    let normal = normalize(vec3<f32>(-tilt.x, 1.0, -tilt.y));
    let bend = tilt * bends();
    let under = seen_through(bed(bend), column(bend));
    let surface = mix(under, mirror(normal, 0.05), mirrors(normal));
    let laps = 0.12 + 0.06 * sin(weather.time * 1.1 + at.x * 1.7 + at.y * 1.3);
    let foam = params.foam * (1.0 - smoothstep(laps * 0.5, laps, shore()));
    let there = smoothstep(0.0, 0.02, depth());
    return vec4<f32>(mix(surface, light() * 0.8, foam), there);
}
