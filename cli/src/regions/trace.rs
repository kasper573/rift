//! From cells to borders: the line round each label's cells, cut where three labels meet so each
//! stretch between two neighbours is simplified once and both borders follow it point for point,
//! and pictures of the regions drawn, to judge them by.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use engine::core::math::{Pos, Rect};
use engine::core::units::Meters;
use engine::systems::region::RegionDef;
use image::{Rgb, RgbImage};
use rayon::prelude::*;

use super::grow::{Grid, Land};

/// How far a simplified border strays from the edges of its cells at most, in cells.
const STRAYS: f64 = 0.75;
/// How many pixels across the longer side of a picture of the regions is.
const PICTURE: f64 = 1400.0;

/// Which cells of `grid` have their middle inside `ring`.
pub fn rasterized(ring: &[Pos<Meters>], grid: &Grid) -> Vec<bool> {
    let mut inside = vec![false; grid.len()];
    for row in 0..grid.rows {
        let y = grid.origin.y + (row as f64 + 0.5) * grid.cell;
        let mut crossings: Vec<f64> = Vec::new();
        for (index, a) in ring.iter().enumerate() {
            let b = ring[(index + 1) % ring.len()];
            if (a.y <= y) != (b.y <= y) {
                crossings.push(a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x));
            }
        }
        crossings.sort_by(f64::total_cmp);
        for [enters, leaves] in crossings.as_chunks::<2>().0 {
            let from = ((enters - grid.origin.x) / grid.cell - 0.5).ceil().max(0.0) as usize;
            let to = ((leaves - grid.origin.x) / grid.cell - 0.5).floor();
            if to < 0.0 {
                continue;
            }
            let to = (to as usize).min(grid.columns - 1);
            for column in from..=to {
                inside[row * grid.columns + column] = true;
            }
        }
    }
    inside
}

/// The border of each of `count` labels' cells, none for a label no cell holds; a label's cells
/// that fall apart keep the largest part.
pub fn rings(labels: &[i32], grid: &Grid, count: usize) -> Vec<Option<Vec<Pos<Meters>>>> {
    let columns = grid.columns;
    let stride = columns + 1;
    let label_at = |column: i64, row: i64| -> i32 {
        if column < 0 || row < 0 || column >= columns as i64 || row >= grid.rows as i64 {
            -1
        } else {
            labels[row as usize * columns + column as usize]
        }
    };
    let corner = |vertex: usize| -> [i32; 4] {
        let (x, y) = ((vertex % stride) as i64, (vertex / stride) as i64);
        [
            label_at(x - 1, y - 1),
            label_at(x, y - 1),
            label_at(x, y),
            label_at(x - 1, y),
        ]
    };
    let junction = |vertex: usize| -> bool {
        let around = corner(vertex);
        let mut seen: Vec<i32> = around.to_vec();
        seen.sort_unstable();
        seen.dedup();
        seen.len() >= 3 || (seen.len() == 2 && around[0] == around[2] && around[1] == around[3])
    };
    let world = |vertex: usize| -> Pos<Meters> {
        Pos::new(
            grid.origin.x + (vertex % stride) as f64 * grid.cell,
            grid.origin.y + (vertex / stride) as f64 * grid.cell,
        )
    };
    let mut edges: Vec<HashMap<usize, Vec<usize>>> = vec![HashMap::new(); count];
    for row in 0..grid.rows {
        for column in 0..columns {
            let label = labels[row * columns + column];
            if label < 0 {
                continue;
            }
            let at = |x: usize, y: usize| y * stride + x;
            let (c, r) = (column as i64, row as i64);
            let mut add = |from: usize, to: usize| {
                edges[label as usize].entry(from).or_default().push(to);
            };
            if label_at(c, r - 1) != label {
                add(at(column, row), at(column + 1, row));
            }
            if label_at(c + 1, r) != label {
                add(at(column + 1, row), at(column + 1, row + 1));
            }
            if label_at(c, r + 1) != label {
                add(at(column + 1, row + 1), at(column, row + 1));
            }
            if label_at(c - 1, r) != label {
                add(at(column, row + 1), at(column, row));
            }
        }
    }
    edges
        .into_par_iter()
        .map(|mut edges| {
            let mut best: Option<(f64, Vec<Pos<Meters>>)> = None;
            while let Some(&start) = edges.keys().next() {
                let walked = walk(&mut edges, start, stride);
                let simplified = simplify_loop(&walked, &junction, &world, STRAYS * grid.cell);
                let ring: Vec<Pos<Meters>> = simplified.iter().map(|&v| world(v)).collect();
                let area = shoelace(&ring).abs();
                if best.as_ref().is_none_or(|(most, _)| area > *most) {
                    best = Some((area, ring));
                }
            }
            best.map(|(_, ring)| ring)
        })
        .collect()
}

/// Follows the edges from `start` until they come round to it, taking each as it goes; where
/// two ways lead on, the one turning right keeps to the cells beside it.
fn walk(edges: &mut HashMap<usize, Vec<usize>>, start: usize, stride: usize) -> Vec<usize> {
    let mut walked = vec![start];
    let mut at = start;
    let mut came: Option<(i64, i64)> = None;
    loop {
        let ways = edges
            .get_mut(&at)
            .expect("a way on from every corner reached");
        let pick = match came {
            Some(heading) if ways.len() > 1 => ways
                .iter()
                .position(|&to| step(at, to, stride) == (-heading.1, heading.0))
                .unwrap_or(0),
            _ => 0,
        };
        let to = ways.swap_remove(pick);
        if ways.is_empty() {
            edges.remove(&at);
        }
        came = Some(step(at, to, stride));
        if to == start {
            return walked;
        }
        walked.push(to);
        at = to;
    }
}

fn step(from: usize, to: usize, stride: usize) -> (i64, i64) {
    let (fx, fy) = ((from % stride) as i64, (from / stride) as i64);
    let (tx, ty) = ((to % stride) as i64, (to / stride) as i64);
    (tx - fx, ty - fy)
}

/// The corners of a closed loop kept once each stretch between junctions is simplified as both
/// labels beside it simplify it.
fn simplify_loop(
    walked: &[usize],
    junction: &impl Fn(usize) -> bool,
    world: &impl Fn(usize) -> Pos<Meters>,
    strays: f64,
) -> Vec<usize> {
    let mut cuts: Vec<usize> = (0..walked.len())
        .filter(|&index| junction(walked[index]))
        .collect();
    if cuts.is_empty() {
        let lowest = (0..walked.len())
            .min_by_key(|&index| walked[index])
            .expect("a loop of corners");
        let from = world(walked[lowest]);
        let farthest = (0..walked.len())
            .max_by(|&a, &b| {
                (world(walked[a]) - from)
                    .length()
                    .total_cmp(&(world(walked[b]) - from).length())
                    .then(walked[b].cmp(&walked[a]))
            })
            .expect("a loop of corners");
        cuts = vec![lowest.min(farthest), lowest.max(farthest)];
    }
    let mut kept = Vec::new();
    for (index, &from) in cuts.iter().enumerate() {
        let to = cuts[(index + 1) % cuts.len()];
        let mut stretch: Vec<usize> = Vec::new();
        let mut at = from;
        loop {
            stretch.push(walked[at]);
            if at == to && stretch.len() > 1 {
                break;
            }
            at = (at + 1) % walked.len();
            if at == to {
                stretch.push(walked[at]);
                break;
            }
        }
        let forward = stretch[0] < stretch[stretch.len() - 1]
            || (stretch[0] == stretch[stretch.len() - 1]
                && stretch[1] < stretch[stretch.len() - 2]);
        let mut canonical = stretch.clone();
        if !forward {
            canonical.reverse();
        }
        let mut simplified = douglas_peucker(&canonical, world, strays);
        if !forward {
            simplified.reverse();
        }
        simplified.pop();
        kept.extend(simplified);
    }
    kept
}

/// The corners of `stretch` kept so the line through them strays no more than `strays` from it,
/// its ends always kept.
fn douglas_peucker(
    stretch: &[usize],
    world: &impl Fn(usize) -> Pos<Meters>,
    strays: f64,
) -> Vec<usize> {
    if stretch.len() < 3 {
        return stretch.to_vec();
    }
    let (a, b) = (world(stretch[0]), world(stretch[stretch.len() - 1]));
    let line = b - a;
    let length = line.length();
    let off = |at: Pos<Meters>| -> f64 {
        if length == 0.0 {
            (at - a).length()
        } else {
            ((at - a).cross(line) / length).abs()
        }
    };
    let (far, distance) = (1..stretch.len() - 1)
        .map(|index| (index, off(world(stretch[index]))))
        .fold(
            (0, -1.0),
            |best, here| if here.1 > best.1 { here } else { best },
        );
    if distance <= strays {
        return vec![stretch[0], stretch[stretch.len() - 1]];
    }
    let mut left = douglas_peucker(&stretch[..=far], world, strays);
    let right = douglas_peucker(&stretch[far..], world, strays);
    left.pop();
    left.extend(right);
    left
}

fn shoelace(ring: &[Pos<Meters>]) -> f64 {
    (0..ring.len())
        .map(|index| {
            let (a, b) = (ring[index], ring[(index + 1) % ring.len()]);
            a.x * b.y - b.x * a.y
        })
        .sum::<f64>()
        / 2.0
}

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
