//! Contours of an area's terrain: a line wherever the ground crosses a whole step of height, and
//! under water one wherever the bed drops to one, two, four steps of depth and on, each found by
//! marching the squares between samples. They are traced a tile at a time, over the tiles the view
//! shows, each at the level whose samples lie a few pixels apart on the screen, and the step grows
//! with the level, so a view of a continent costs what a view of a field does.

use std::collections::HashMap;
use std::sync::Arc;

use engine::core::ground::{
    GroundSize, Heightfield, Level, TILE_PIXELS, TileKey, TileVersion, WaterSurface,
};
use engine::core::math::Pos;
use engine::core::units::{GROUND_ORIGIN, Meters};

use super::camera::AreaCanvas;

/// Metres of height between contour lines at the finest level, doubling each level up.
const INTERVAL: f64 = 1.0;
/// The shallowest depth a line is drawn at, as a share of the interval; each line after it runs
/// twice as deep.
const FIRST_DEPTH: f64 = 1.0;
/// How many pixels apart on the screen a tile's samples lie at least before its contours are
/// traced from it rather than from the four under it.
const SAMPLE_PIXELS: f32 = 4.0;
/// The most tiles traced in one frame, so turning the view never stalls a frame on them: the
/// rest come in the frames after.
const TRACED_PER_FRAME: usize = 4;
/// The most tiles whose contours one view shows at once.
const MOST_TILES: usize = 256;

/// A contour: the level it runs at, a height of the ground or a depth under water, and the line
/// segments that make it.
pub struct Contour {
    pub level: Meters,
    /// Whether it is one of the stronger lines, every fifth one.
    pub major: bool,
    pub segments: Vec<[Pos<Meters>; 2]>,
}

/// The contours over a stretch of ground: those of its heights, and those of the depths of its
/// water.
#[derive(Default)]
pub struct Contours {
    pub heights: Vec<Contour>,
    pub depths: Vec<Contour>,
}

/// The contours of each tile last traced, with the versions of the tiles they were traced from.
#[derive(Default)]
pub struct ContourCache {
    traced: HashMap<TileKey, Traced>,
}

struct Traced {
    from: (TileVersion, TileVersion),
    contours: Arc<Contours>,
}

impl ContourCache {
    /// The contours over the ground `canvas` shows: each tile's traced anew where its heights or
    /// water changed since, as many as a frame allows, and those it no longer shows let go.
    pub fn shown(&mut self, canvas: &AreaCanvas) -> Vec<Arc<Contours>> {
        let area = canvas.area();
        let (heights, water) = (&area.heights, &area.water);
        let shown = shown_tiles(canvas, heights.size());
        self.traced.retain(|key, _| shown.contains(key));
        let mut budget = TRACED_PER_FRAME;
        let mut contours = Vec::with_capacity(shown.len());
        for key in shown {
            let current = (heights.version_of(key), water.version_of(key));
            let kept = self
                .traced
                .get(&key)
                .filter(|traced| traced.from == current);
            if let Some(traced) = kept {
                contours.push(traced.contours.clone());
                continue;
            }
            if budget == 0 {
                if let Some(traced) = self.traced.get(&key) {
                    contours.push(traced.contours.clone());
                }
                continue;
            }
            budget -= 1;
            let traced = Arc::new(trace_tile(heights, water, key));
            let from = (heights.version_of(key), water.version_of(key));
            self.traced.insert(
                key,
                Traced {
                    from,
                    contours: traced.clone(),
                },
            );
            contours.push(traced);
        }
        contours
    }
}

/// The contours over the tile at `key` of `heights`, and of the depths of `water` over it.
pub fn trace_tile(heights: &Heightfield, water: &WaterSurface, key: TileKey) -> Contours {
    let side = TILE_PIXELS + 1;
    let (Ok(ground), Ok(surface)) = (heights.tile_values(key), water.tile_values(key)) else {
        return Contours::default();
    };
    let meters = |value: i32| f64::from(value) / 1000.0;
    let height = |x: u32, y: u32| meters(ground[(y * side + x) as usize].millimeters());
    let wet = |x: u32, y: u32| {
        let at = (y * side + x) as usize;
        surface[at]
            .height()
            .map(|level| level.0 - meters(ground[at].millimeters()))
    };
    let interval = INTERVAL * f64::from(1u32 << key.level);
    let place = placing(key);
    Contours {
        heights: trace(side, interval, &height, &place),
        depths: trace_depths(side, interval, &wet, &place),
    }
}

/// How the tiles `canvas` shows are traced: from the top level down, each the view sees split in
/// four until its samples lie [`SAMPLE_PIXELS`] apart on the screen.
fn shown_tiles(canvas: &AreaCanvas, size: GroundSize) -> Vec<TileKey> {
    let top = size.top();
    let (columns, rows) = size.tiles_at(top);
    let mut stack: Vec<TileKey> = (0..rows)
        .flat_map(|row| {
            (0..columns).map(move |column| TileKey {
                level: top,
                column,
                row,
            })
        })
        .collect();
    let mut shown = Vec::new();
    while let Some(key) = stack.pop() {
        if shown.len() >= MOST_TILES {
            break;
        }
        let rect = key.rect(size);
        if rect.is_empty() || !canvas.sees(rect) {
            continue;
        }
        let Some((_, across)) = canvas.glance(rect) else {
            continue;
        };
        if key.level == 0 || across / TILE_PIXELS as f32 >= SAMPLE_PIXELS {
            shown.push(key);
            continue;
        }
        let (columns, rows) = size.tiles_at(key.level - 1);
        stack.extend(
            key.children()
                .into_iter()
                .filter(|child| child.column < columns && child.row < rows),
        );
    }
    shown
}

/// Where sample `(x, y)` of the tile at `key` lies on the ground.
fn placing(key: TileKey) -> impl Fn(f64, f64) -> Pos<Meters> {
    let spacing = TileKey::spacing(key.level).0;
    let first = (
        f64::from(key.column * TILE_PIXELS),
        f64::from(key.row * TILE_PIXELS),
    );
    move |x, y| {
        Pos::new(
            GROUND_ORIGIN.x + (first.0 + x) * spacing,
            GROUND_ORIGIN.y + (first.1 + y) * spacing,
        )
    }
}

/// Every contour a whole `interval` of `value` crosses over the `side` × `side` samples.
fn trace(
    side: u32,
    interval: f64,
    value: &impl Fn(u32, u32) -> f64,
    place: &impl Fn(f64, f64) -> Pos<Meters>,
) -> Vec<Contour> {
    let mut by_step: HashMap<i64, Vec<[Pos<Meters>; 2]>> = HashMap::new();
    march(
        side,
        |x, y, corners| {
            let lowest = corners.iter().copied().fold(f64::INFINITY, f64::min);
            let highest = corners.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let first = (lowest / interval).ceil() as i64;
            let last = (highest / interval).floor() as i64;
            for step in first..=last {
                let level = step as f64 * interval;
                cross(
                    x,
                    y,
                    corners,
                    level,
                    place,
                    by_step.entry(step).or_default(),
                );
            }
        },
        value,
    );
    let mut contours: Vec<Contour> = by_step
        .into_iter()
        .filter(|(_, segments)| !segments.is_empty())
        .map(|(step, segments)| Contour {
            level: Meters(step as f64 * interval),
            major: step % 5 == 0,
            segments,
        })
        .collect();
    contours.sort_by(|a, b| a.level.0.total_cmp(&b.level.0));
    contours
}

/// A contour wherever the water `depth` gives stands a step deep, and at every doubling of that.
fn trace_depths(
    side: u32,
    interval: f64,
    depth: &impl Fn(u32, u32) -> Option<f64>,
    place: &impl Fn(f64, f64) -> Pos<Meters>,
) -> Vec<Contour> {
    let dry = -interval;
    let value = |x: u32, y: u32| depth(x, y).unwrap_or(dry);
    let first = FIRST_DEPTH * interval;
    let mut by_depth: Vec<(f64, Vec<[Pos<Meters>; 2]>)> = Vec::new();
    march(
        side,
        |x, y, corners| {
            let deepest = corners.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let shallowest = corners.iter().copied().fold(f64::INFINITY, f64::min);
            let mut level = first;
            let mut index = 0;
            while level <= deepest {
                if level >= shallowest {
                    if by_depth.len() <= index {
                        by_depth.resize_with(index + 1, || (0.0, Vec::new()));
                    }
                    by_depth[index].0 = level;
                    cross(x, y, corners, level, place, &mut by_depth[index].1);
                }
                level *= 2.0;
                index += 1;
            }
        },
        &value,
    );
    by_depth
        .into_iter()
        .filter(|(_, segments)| !segments.is_empty())
        .map(|(level, segments)| Contour {
            level: Meters(level),
            major: false,
            segments,
        })
        .collect()
}

/// Calls `cell` with each square between four samples, by its first sample, with the values at
/// its corners going round.
fn march(side: u32, mut cell: impl FnMut(u32, u32, [f64; 4]), value: &impl Fn(u32, u32) -> f64) {
    for y in 0..side - 1 {
        for x in 0..side - 1 {
            cell(
                x,
                y,
                [
                    value(x, y),
                    value(x + 1, y),
                    value(x + 1, y + 1),
                    value(x, y + 1),
                ],
            );
        }
    }
}

/// The segments along which the square at `(x, y)`, its corners' values `corners`, crosses
/// `level`, added to `segments`.
fn cross(
    x: u32,
    y: u32,
    corners: [f64; 4],
    level: f64,
    place: &impl Fn(f64, f64) -> Pos<Meters>,
    segments: &mut Vec<[Pos<Meters>; 2]>,
) {
    let (x, y) = (f64::from(x), f64::from(y));
    let points = [(x, y), (x + 1.0, y), (x + 1.0, y + 1.0), (x, y + 1.0)];
    let values = corners.map(|value| value - level);
    let mut crossings: Vec<Pos<Meters>> = Vec::with_capacity(4);
    for edge in 0..4 {
        let (a, b) = (edge, (edge + 1) % 4);
        if (values[a] >= 0.0) != (values[b] >= 0.0) {
            let t = values[a] / (values[a] - values[b]);
            let (from, to) = (points[a], points[b]);
            crossings.push(place(
                from.0 + (to.0 - from.0) * t,
                from.1 + (to.1 - from.1) * t,
            ));
        }
    }
    match crossings.len() {
        2 => segments.push([crossings[0], crossings[1]]),
        4 => {
            segments.push([crossings[0], crossings[1]]);
            segments.push([crossings[2], crossings[3]]);
        }
        _ => {}
    }
}
