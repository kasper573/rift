/*{
  "stage": "rain",
  "params": {
    "flakes": {
      "default": 60.0,
      "min": 10.0,
      "max": 200.0
    },
    "speed": {
      "default": 1.0,
      "min": 0.1,
      "max": 5.0
    }
  }
}*/
// Flakes sinking round the eye, one to a cell of the sky, each wandering a little aside.

fn vfx(uv: vec2<f32>) -> vec4<f32> {
    let hard = snowing(point());
    let column = floor(uv.x * params.flakes);
    let sinks = 0.7 + 0.6 * hash1(column);
    let down = uv.y * params.flakes * 0.5 - weather.time * params.speed * sinks / max(shell(), 0.5);
    let cell = vec2<f32>(column, floor(down));
    let drawn = hash2(cell);
    let wander = 0.2 * sin(weather.time * 1.3 + drawn * 40.0);
    let off = vec2<f32>(fract(uv.x * params.flakes) - 0.5 - wander, fract(down) - 0.5);
    let round = 1.0 - smoothstep(0.06, 0.16, length(off));
    let level = smoothstep(0.98, 0.7, abs(look().y));
    let shown = step(1.0 - hard * 0.9, hash1(drawn * 97.0)) * round * level;
    return vec4<f32>(sky_light(vec3<f32>(0.0, 1.0, 0.0)) * 2.2, shown * 0.8);
}
