//! Paint laid on a ground beside what its files hold: what is laid on an area lays its own
//! terrain under itself, a floor inside its outline and a way along its path. The paint as
//! played is the files' with these worked in, a tile at a time, a later one over an earlier.

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::math::DVec2;

use super::groundwork::{Line, TilePoints, tiles_in};
use super::worked::{TileWorker, WorkedFrom};
use super::{PaintMap, TileKey};
use crate::core::math::{Pos, Rect};
use crate::core::units::Meters;

/// The terrain at index `terrain` of a ground's list, laid over a stretch of it.
#[derive(Clone, Debug, PartialEq)]
pub struct LaidPaint {
    pub terrain: u8,
    pub over: PaintedOver,
}

/// The stretch of ground a paint is laid over.
#[derive(Clone, Debug, PartialEq)]
pub enum PaintedOver {
    /// All inside the outline.
    Outline(Vec<Pos<Meters>>),
    /// As far as `half` either side of the path.
    Along {
        path: Vec<Pos<Meters>>,
        half: Meters,
    },
}

/// `laid` over `paint`, the files' own: the paint as played.
pub fn painted_over(paint: &PaintMap, laid: Vec<LaidPaint>) -> PaintMap {
    if laid.is_empty() {
        return paint.clone();
    }
    let worker = Arc::new(Painted {
        laid: laid
            .into_iter()
            .map(|laid| {
                let line = match &laid.over {
                    PaintedOver::Along { path, .. } => {
                        Some(Line::of(path.iter().map(|at| DVec2::new(at.x, at.y))))
                    }
                    PaintedOver::Outline(_) => None,
                };
                (laid, line)
            })
            .collect(),
    });
    let tiles = paint.size().tiles();
    let mut reached: BTreeMap<TileKey, blake3::Hasher> = BTreeMap::new();
    for (laid, _) in &worker.laid {
        let (reach, points, half): (Rect<Meters>, &[Pos<Meters>], f64) = match &laid.over {
            PaintedOver::Outline(outline) => {
                (Rect::from_points(outline.iter().copied()), outline, 0.0)
            }
            PaintedOver::Along { path, half } => (
                Rect::from_points(path.iter().copied()).inflate(half.0, half.0),
                path,
                half.0,
            ),
        };
        for key in tiles_in(reach, tiles) {
            let hasher = reached.entry(key).or_default();
            hasher.update(&[laid.terrain, u8::from(half > 0.0)]);
            hasher.update(&half.to_le_bytes());
            for at in points {
                hasher.update(&at.x.to_le_bytes());
                hasher.update(&at.y.to_le_bytes());
            }
            hasher.update(&[0xff]);
        }
    }
    let tiles: Vec<(TileKey, Option<WorkedFrom>)> = reached
        .into_iter()
        .map(|(key, hasher)| (key, Some(WorkedFrom::told(&hasher, true))))
        .collect();
    paint.worked(tiles, worker)
}

struct Painted {
    laid: Vec<(LaidPaint, Option<Line>)>,
}

impl TileWorker<u8> for Painted {
    fn work_out(&self, key: TileKey, mut said: Vec<u8>) -> Vec<u8> {
        let pixels = TilePoints::pixels(key);
        for (laid, line) in &self.laid {
            match (&laid.over, line) {
                (PaintedOver::Along { half, .. }, Some(line)) => {
                    line.near(&pixels, half.0, (line.length(), true), |index, _, _| {
                        said[index] = laid.terrain;
                    });
                }
                (PaintedOver::Outline(outline), _) => {
                    pixels.inside(outline, |index| said[index] = laid.terrain);
                }
                (PaintedOver::Along { .. }, None) => {}
            }
        }
        said
    }
}
