//! The grounds of the land tests raise to judge how land looks, near and far: each a terrain
//! of its own under a picture that tiles, as a game's ground would be.

use std::f64::consts::TAU;

use noise::{Fbm, MultiFractal, NoiseFn, Perlin, Worley};
use strum::{IntoStaticStr, VariantArray};

/// The ground a sample of raised land lies under, each a terrain of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum Material {
    Grass,
    Dirt,
    Sand,
    Gravel,
    Rock,
    Snow,
    Ice,
}

/// A picture of `material`'s ground, `side` pixels square, tiling seamlessly, and how many metres
/// one tile of it spans.
pub fn ground_picture(material: Material, side: u32) -> (Vec<[u8; 4]>, f64) {
    let seed = material as u32 + 11;
    let fine = Fbm::<Perlin>::new(seed).set_octaves(5).set_frequency(4.0);
    let broad = Fbm::<Perlin>::new(seed + 1)
        .set_octaves(3)
        .set_frequency(1.5);
    let cells = Worley::new(seed + 2).set_frequency(6.0);
    let (base, spread, tile): ([f64; 3], f64, f64) = match material {
        Material::Grass => ([86.0, 124.0, 52.0], 0.22, 4.0),
        Material::Dirt => ([120.0, 94.0, 66.0], 0.18, 4.0),
        Material::Sand => ([204.0, 182.0, 134.0], 0.10, 6.0),
        Material::Gravel => ([128.0, 122.0, 112.0], 0.25, 3.0),
        Material::Rock => ([112.0, 106.0, 98.0], 0.28, 12.0),
        Material::Snow => ([236.0, 240.0, 247.0], 0.05, 8.0),
        Material::Ice => ([176.0, 208.0, 228.0], 0.12, 16.0),
    };
    let pixels = (0..side * side)
        .map(|at| {
            let (u, v) = (
                f64::from(at % side) / f64::from(side),
                f64::from(at / side) / f64::from(side),
            );
            let torus = |scale: f64| {
                [
                    (u * TAU).cos() * scale,
                    (u * TAU).sin() * scale,
                    (v * TAU).cos() * scale,
                    (v * TAU).sin() * scale,
                ]
            };
            let grain = fine.get(torus(1.0));
            let patch = broad.get(torus(1.0));
            let cell = cells.get(torus(1.0));
            let shade = match material {
                Material::Grass => 0.6 * grain + 0.4 * patch,
                Material::Dirt => 0.5 * grain + 0.5 * patch - 0.4 * (cell + 0.6).max(0.0),
                Material::Sand => 0.3 * grain + 0.7 * ((v * TAU * 7.0 + 2.0 * patch).sin()),
                Material::Gravel => 0.8 * cell + 0.4 * grain,
                Material::Rock => 0.5 * patch + 0.4 * grain - 1.2 * (cell + 0.8).max(0.0),
                Material::Snow => 0.6 * patch + 0.4 * grain,
                Material::Ice => 0.7 * patch + 0.2 * grain - 0.8 * (cell + 0.9).max(0.0),
            };
            let tint = match material {
                Material::Grass => [1.0 - 0.15 * patch, 1.0, 1.0 - 0.3 * patch],
                Material::Rock => [1.0 + 0.06 * grain, 1.0, 1.0 - 0.06 * grain],
                _ => [1.0, 1.0, 1.0],
            };
            let lit = 1.0 + spread * shade;
            let [r, g, b] = [0, 1, 2]
                .map(|channel| (base[channel] * lit * tint[channel]).clamp(0.0, 255.0) as u8);
            [r, g, b, 255]
        })
        .collect();
    (pixels, tile)
}
