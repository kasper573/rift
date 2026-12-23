/*{
  "stage": "rain",
  "params": {
    "streaks": {
      "default": 220.0,
      "min": 20.0,
      "max": 600.0
    },
    "speed": {
      "default": 9.0,
      "min": 0.5,
      "max": 20.0
    }
  }
}*/
// Streaks falling round the eye, one to a column of the sky, more of them the harder it rains.

fn vfx(uv: vec2<f32>) -> vec4<f32> {
    let hard = raining(point());
    let column = floor(uv.x * params.streaks);
    let across = abs(fract(uv.x * params.streaks) - 0.5) * 2.0;
    let down = uv.y * 6.0 - weather.time * params.speed / max(shell(), 0.5) * 0.5 + hash1(column) * 7.0;
    let drop = hash2(vec2<f32>(column, floor(down)));
    let along = fract(down);
    let streak = smoothstep(0.55, 0.95, along) * (1.0 - smoothstep(0.95, 1.0, along));
    let thin = 1.0 - smoothstep(0.1, 0.35, across);
    let level = smoothstep(0.98, 0.7, abs(look().y));
    let shown = step(1.0 - hard * 0.8, drop) * streak * thin * level;
    return vec4<f32>(sky_light(vec3<f32>(0.0, 1.0, 0.0)) * 1.4, shown * 0.35);
}
