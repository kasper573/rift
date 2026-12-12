//! Pictures of the regions drawn, to judge them by.

use std::fs;
use std::path::Path;

use engine::core::math::{Pos, Rect};
use engine::core::units::Meters;
use engine::systems::region::RegionDef;
use engine::systems::region::naming::Land;
use image::{Rgb, RgbImage};
use rayon::prelude::*;

/// How many pixels across the longer side of a picture of the regions is.
const PICTURE: f64 = 1400.0;

/// Pictures of the regions drawn into `folder`: the whole area with the borders down to each
/// depth, and each region that holds others with theirs.
pub fn stills(land: &Land, whole: Rect<Meters>, drawn: &[(usize, RegionDef)], folder: &Path) {
    fs::create_dir_all(folder).expect("a folder for the pictures");
    let deepest = drawn.iter().map(|(depth, _)| *depth).max().unwrap_or(0);
    for depth in 0..=deepest {
        let shown: Vec<&(usize, RegionDef)> = drawn.iter().filter(|(d, _)| *d <= depth).collect();
        picture(land, whole, &shown)
            .save(folder.join(format!("depth-{depth}.png")))
            .expect("a picture written");
    }
    for (_, region) in drawn {
        let inner: Vec<&(usize, RegionDef)> = drawn
            .iter()
            .filter(|(_, other)| other.key == region.key || other.within == region.key)
            .collect();
        if inner.len() < 2 {
            continue;
        }
        let bounds = Rect::from_points(region.border.iter().copied()).inflate(
            region_span(&region.border) * 0.05,
            region_span(&region.border) * 0.05,
        );
        let key = region.key.as_ref().map_or("", |key| key.0.as_str());
        picture(land, bounds, &inner)
            .save(folder.join(format!("{key}.png")))
            .expect("a picture written");
    }
}

fn region_span(border: &[Pos<Meters>]) -> f64 {
    let bounds = Rect::from_points(border.iter().copied());
    bounds.size.width.max(bounds.size.height)
}

fn picture(land: &Land, view: Rect<Meters>, shown: &[&(usize, RegionDef)]) -> RgbImage {
    let per_pixel = view.size.width.max(view.size.height) / PICTURE;
    let width = (view.size.width / per_pixel).ceil() as u32;
    let height = (view.size.height / per_pixel).ceil() as u32;
    let pixels: Vec<[u8; 3]> = (0..width * height)
        .into_par_iter()
        .map(|index| {
            let at = Pos::new(
                view.origin.x + (f64::from(index % width) + 0.5) * per_pixel,
                view.origin.y + (f64::from(index / width) + 0.5) * per_pixel,
            );
            let (ground, wet) = land.sample(at, Meters(per_pixel));
            shade(ground, wet)
        })
        .collect();
    let mut image = RgbImage::from_fn(width, height, |x, y| Rgb(pixels[(y * width + x) as usize]));
    let to_pixel = |at: Pos<Meters>| {
        (
            (at.x - view.origin.x) / per_pixel,
            (at.y - view.origin.y) / per_pixel,
        )
    };
    let lowest = shown.iter().map(|(depth, _)| *depth).min().unwrap_or(0);
    for (depth, region) in shown {
        let (color, thick) = match depth - lowest {
            0 => ([255, 255, 255], 3),
            1 => ([255, 220, 60], 2),
            _ => ([255, 70, 70], 1),
        };
        for (index, a) in region.border.iter().enumerate() {
            let b = region.border[(index + 1) % region.border.len()];
            line(&mut image, to_pixel(*a), to_pixel(b), color, thick);
        }
    }
    image
}

fn shade(ground: f64, wet: bool) -> [u8; 3] {
    if wet {
        return [70, 110, 170];
    }
    let high = (ground / 2500.0).clamp(0.0, 1.0);
    let low = [110.0, 150.0, 80.0];
    let up = [200.0, 190.0, 170.0];
    [0, 1, 2].map(|channel| (low[channel] + (up[channel] - low[channel]) * high) as u8)
}

fn line(image: &mut RgbImage, a: (f64, f64), b: (f64, f64), color: [u8; 3], thick: i64) {
    let steps = ((b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil() as usize).max(1);
    for step in 0..=steps {
        let t = step as f64 / steps as f64;
        let (x, y) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        for dx in -(thick / 2)..=(thick / 2) {
            for dy in -(thick / 2)..=(thick / 2) {
                let (px, py) = (x as i64 + dx, y as i64 + dy);
                if px >= 0 && py >= 0 && px < image.width() as i64 && py < image.height() as i64 {
                    image.put_pixel(px as u32, py as u32, Rgb(color));
                }
            }
        }
    }
}
