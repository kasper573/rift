/*{
  "stage": "sky",
  "params": {
    "stars": {
      "default": 160.0,
      "min": 0.0,
      "max": 400.0
    },
    "gloom": {
      "default": 0.25,
      "min": 0.0,
      "max": 1.0
    }
  }
}*/
// Clouds lit from the sun's side and grey where they hold water, the moon, and by night one star
// to each cell of a grid laid over the turning sky.

fn cloud(way: vec3<f32>) -> vec4<f32> {
    if way.y < 0.02 {
        return vec4<f32>(0.0);
    }
    let seen_from = eye();
    let point = seen_from + way * max(cloud_base() - seen_from.y, 1.0) / way.y;
    let thick = cloud_at(point).x * smoothstep(0.02, 0.15, way.y);
    let facing = 0.5 + 0.5 * dot(way, sun_way());
    let lit = sky_light(way) + sun_color() * mix(0.12, 0.3, facing * facing);
    return vec4<f32>(lit * mix(1.0, params.gloom, cloud_water_at(point)), thick);
}

fn moon(way: vec3<f32>) -> vec3<f32> {
    let off = acos(clamp(dot(way, moon_way()), -1.0, 1.0));
    let disc = 1.0 - smoothstep(moon_size() * 0.5 - pixel_angle(), moon_size() * 0.5, off);
    return through_air(way) * disc * 0.02;
}

fn star(way: vec3<f32>) -> vec3<f32> {
    if night() <= 0.0 || params.stars <= 0.0 {
        return vec3<f32>(0.0);
    }
    let turned = sky_turned(way);
    let side = abs(turned);
    var face = turned.xy / max(side.z, 0.001);
    if side.x >= side.y && side.x >= side.z {
        face = turned.yz / side.x + 11.0;
    } else if side.y >= side.z {
        face = turned.zx / side.y + 23.0;
    }
    let cells = params.stars * 0.25;
    let cell = floor(face * cells);
    let drawn = hash2(cell);
    let middle = vec2<f32>(hash2(cell + 0.31), hash2(cell + 0.73)) * 0.6 + 0.2;
    let off = length(fract(face * cells) - middle) / cells;
    let shines = step(0.8, drawn) * (1.0 - smoothstep(pixel_angle() * 0.5, pixel_angle() * 1.5, off));
    let twinkle = 1.0 - 0.3 * twinkles() * (0.5 + 0.5 * sin(weather.time * 3.0 + drawn * 400.0));
    return through_air(way) * night() * shines * twinkle * 0.004;
}

fn vfx(uv: vec2<f32>) -> vec4<f32> {
    let way = look();
    let over = cloud(way);
    let beyond = moon(way) + star(way);
    return vec4<f32>(mix(beyond, over.rgb, over.a), over.a);
}
