//! Paint laid on a ground beside what its files hold: what is laid on an area lays its own
//! terrain under itself, a floor inside its outline and a way along its path. The paint as
//! played is the files' with these worked in, a tile at a time, a later one over an earlier.

use std::any::Any;
use std::collections::BTreeSet;
use std::sync::Arc;

use bevy::math::DVec2;

use super::groundwork::{Line, TilePoints};
use super::pieces::{GroundPiece, GroundPieces, PieceApart, PieceOrder, tiles_under};
use super::worked::{TileWindow, TileWorker, WorkedFrom};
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
    let mut pieces = PaintPieces::default();
    for (at, laid) in laid.into_iter().enumerate() {
        pieces.lay(at, Arc::new(PaintPiece::of(laid)));
    }
    pieces.over(paint)
}

/// The paint laid on a ground, each piece at its place among them.
pub type PaintPieces<K> = GroundPieces<K, PaintPiece>;

impl<K: PieceOrder> PaintPieces<K> {
    /// These over `paint`, the files' own: the paint as played.
    pub fn over(&self, paint: &PaintMap) -> PaintMap {
        let tiles = self.tiles(paint.size()).into_iter();
        let tiles = tiles.map(|key| (key, self.told_on(key)));
        paint.worked(tiles, Arc::new(Painted { laid: self.clone() }))
    }

    /// As [`GroundPieces::over`], going on from `was` laid over the paint `files`, and what that made:
    /// it costs what changed since.
    pub fn over_after(
        &self,
        paint: &PaintMap,
        (was, files, painted): (&PaintPieces<K>, &PaintMap, &PaintMap),
    ) -> PaintMap {
        if self.is_empty() {
            return paint.clone();
        }
        let changed = self.apart(was).into_iter();
        let changed: BTreeSet<TileKey> = changed
            .flat_map(|piece| match piece {
                PieceApart::Otherwise(piece) => tiles_under(piece.reach(), paint.size()),
                PieceApart::Alike { .. } => Vec::new(),
            })
            .collect();
        let told = |key| self.told_on(key).map(Some);
        let worker = Arc::new(Painted { laid: self.clone() });
        (paint.worked_again((painted, files), changed, told, worker))
            .unwrap_or_else(|| self.over(paint))
    }

    /// What tells the paint that reaches the tile at `key` apart: none where none does.
    fn told_on(&self, key: TileKey) -> Option<WorkedFrom> {
        let mut told: Option<blake3::Hasher> = None;
        for (_, piece) in self.on_tile(key) {
            told.get_or_insert_default().update(piece);
        }
        told.map(|hasher| WorkedFrom::told(&hasher, true))
    }
}

/// A paint readied to be laid on tiles.
pub struct PaintPiece {
    laid: LaidPaint,
    /// The path of one laid along a path.
    line: Option<Line>,
}

impl PaintPiece {
    pub fn of(laid: LaidPaint) -> PaintPiece {
        let line = match &laid.over {
            PaintedOver::Along { path, .. } => {
                Some(Line::of(path.iter().map(|at| DVec2::new(at.x, at.y))))
            }
            PaintedOver::Outline(_) => None,
        };
        PaintPiece { laid, line }
    }
}

impl GroundPiece for PaintPiece {
    fn reach(&self) -> Rect<Meters> {
        self.laid.reach()
    }

    fn tell(&self, hasher: &mut blake3::Hasher) {
        self.laid.tell(hasher);
    }
}

impl LaidPaint {
    fn reach(&self) -> Rect<Meters> {
        match &self.over {
            PaintedOver::Outline(outline) => Rect::from_points(outline.iter().copied()),
            PaintedOver::Along { path, half } => {
                Rect::from_points(path.iter().copied()).inflate(half.0, half.0)
            }
        }
    }

    /// Tells `hasher` all it is painted from.
    fn tell(&self, hasher: &mut blake3::Hasher) {
        let (points, half) = match &self.over {
            PaintedOver::Outline(outline) => (outline, 0.0),
            PaintedOver::Along { path, half } => (path, half.0),
        };
        hasher.update(&[self.terrain, u8::from(half > 0.0)]);
        hasher.update(&half.to_le_bytes());
        for at in points {
            hasher.update(&at.x.to_le_bytes());
            hasher.update(&at.y.to_le_bytes());
        }
        hasher.update(&[0xff]);
    }
}

struct Painted<K: PieceOrder> {
    laid: PaintPieces<K>,
}

impl<K: PieceOrder> TileWorker<u8> for Painted<K> {
    fn work_out(&self, key: TileKey, mut said: Vec<u8>, window: &TileWindow) -> Vec<u8> {
        let pixels = TilePoints::pixels(key, window);
        for (PaintPiece { laid, line }, _) in self.laid.on_tile(key) {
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

    fn says_all(&self) -> bool {
        false
    }

    fn reach(&self) -> Vec<Rect<Meters>> {
        self.laid.every().map(GroundPiece::reach).collect()
    }

    fn apart(&self, before: &dyn Any) -> Option<Vec<Rect<Meters>>> {
        let before = before.downcast_ref::<Painted<K>>()?;
        let apart = self.laid.apart(&before.laid).into_iter();
        let apart = apart.filter_map(|piece| match piece {
            PieceApart::Otherwise(piece) => Some(piece.reach()),
            PieceApart::Alike { .. } => None,
        });
        Some(apart.collect())
    }

    fn over(&self, _files: &PaintMap) -> Option<Arc<dyn TileWorker<u8>>> {
        Some(Arc::new(Painted {
            laid: self.laid.clone(),
        }))
    }
}
