//! The pieces laid on a ground, each worked in over those before it, and found by the ground they
//! reach. One that is laid, moved or taken away costs only itself, and a copy shares all it holds
//! with what it was copied from.

use std::collections::BTreeSet;
use std::sync::Arc;

use imbl::OrdMap;
use imbl::ordmap::DiffItem;

use super::groundwork::tiles_in;
use super::{FINEST_STEP, GroundSize, TileKey};
use crate::core::math::Rect;
use crate::core::parts::Places;
use crate::core::units::Meters;

/// Something laid on a ground that shapes or paints some of it.
pub trait GroundPiece: Send + Sync + 'static {
    /// The stretch of ground it may change.
    fn reach(&self) -> Rect<Meters>;

    /// Tells `hasher` all it is worked out from, beside the ground's files.
    fn tell(&self, hasher: &mut blake3::Hasher);
}

/// Where a piece comes among those laid: over every one before it.
pub trait PieceOrder: Copy + Ord + Send + Sync + 'static {}

impl<K: Copy + Ord + Send + Sync + 'static> PieceOrder for K {}

pub struct GroundPieces<K, P> {
    laid: OrdMap<K, Laid<P>>,
    places: Places<K>,
}

struct Laid<P> {
    piece: Arc<P>,
    told: [u8; 32],
}

impl<P> Clone for Laid<P> {
    fn clone(&self) -> Laid<P> {
        Laid {
            piece: self.piece.clone(),
            told: self.told,
        }
    }
}

impl<P> PartialEq for Laid<P> {
    fn eq(&self, other: &Laid<P>) -> bool {
        Arc::ptr_eq(&self.piece, &other.piece)
    }
}

impl<K: PieceOrder, P> Clone for GroundPieces<K, P> {
    fn clone(&self) -> GroundPieces<K, P> {
        GroundPieces {
            laid: self.laid.clone(),
            places: self.places.clone(),
        }
    }
}

impl<K: PieceOrder, P> Default for GroundPieces<K, P> {
    fn default() -> GroundPieces<K, P> {
        GroundPieces {
            laid: OrdMap::new(),
            places: Places::default(),
        }
    }
}

/// The finest tiles of a ground of `size` with any of `reach` on them, their edges among them: every
/// tile a piece reaching there is found on.
pub(super) fn tiles_under(reach: Rect<Meters>, size: GroundSize) -> Vec<TileKey> {
    let around = reach.inflate(FINEST_STEP.0, FINEST_STEP.0);
    let mut tiles = tiles_in(around, size.tiles());
    tiles.retain(|key| meets(key.whole_rect(), reach));
    tiles
}

/// How the pieces laid at one place in the order stand to each other in two collections.
pub(super) enum PieceApart<'a, P> {
    /// Only one of the two lays it, or the two lay another.
    Otherwise(&'a P),
    /// Both lay the same, each readied over a ground of its own.
    Alike { now: &'a P, was: &'a P },
}

impl<K: PieceOrder, P: GroundPiece> GroundPieces<K, P> {
    pub fn is_empty(&self) -> bool {
        self.laid.is_empty()
    }

    pub fn lay(&mut self, at: K, piece: Arc<P>) {
        self.take_up(at);
        let mut hasher = blake3::Hasher::new();
        piece.tell(&mut hasher);
        self.places.put(at, piece.reach());
        let told = *hasher.finalize().as_bytes();
        self.laid.insert(at, Laid { piece, told });
    }

    pub fn take_up(&mut self, at: K) {
        if let Some(laid) = self.laid.remove(&at) {
            self.places.take(at, laid.piece.reach());
        }
    }

    pub(super) fn at(&self, at: K) -> Option<&P> {
        Some(&*self.laid.get(&at)?.piece)
    }

    /// Every piece, in the order they are laid.
    pub(super) fn every(&self) -> impl Iterator<Item = &P> {
        self.laid.values().map(|laid| &*laid.piece)
    }

    /// The pieces that reach into `within`, in the order they are laid, each with its place in it.
    pub(super) fn near(&self, within: Rect<Meters>) -> impl Iterator<Item = (K, &Arc<P>)> {
        let near = self.places.within(within).into_iter();
        let laid = near.filter_map(|at| Some((at, &self.laid.get(&at)?.piece)));
        laid.filter(move |(_, piece)| meets(piece.reach(), within))
    }

    /// The pieces that reach the finest tile at `key`, in the order they are laid, each with what
    /// tells it apart.
    pub(super) fn on_tile(&self, key: TileKey) -> impl Iterator<Item = (&P, &[u8; 32])> {
        let near = self.places.within(key.whole_rect()).into_iter();
        let laid = near.filter_map(|at| self.laid.get(&at));
        laid.map(|laid| (&*laid.piece, &laid.told))
            .filter(move |(piece, _)| meets(piece.reach(), key.whole_rect()))
    }

    /// The finest tiles of a ground of `size` that some piece reaches.
    pub(super) fn tiles(&self, size: GroundSize) -> BTreeSet<TileKey> {
        let reached = self.every().map(|piece| piece.reach());
        reached.flat_map(|reach| tiles_under(reach, size)).collect()
    }

    /// The pieces that aren't the very ones of `was`: it costs what the two lay otherwise.
    pub(super) fn apart<'a>(&'a self, was: &'a GroundPieces<K, P>) -> Vec<PieceApart<'a, P>> {
        let mut apart = Vec::new();
        for item in was.laid.diff(&self.laid) {
            match item {
                DiffItem::Add(_, laid) | DiffItem::Remove(_, laid) => {
                    apart.push(PieceApart::Otherwise(&*laid.piece));
                }
                DiffItem::Update {
                    old: (_, was),
                    new: (_, now),
                } if was.told == now.told => apart.push(PieceApart::Alike {
                    now: &now.piece,
                    was: &was.piece,
                }),
                DiffItem::Update {
                    old: (_, was),
                    new: (_, now),
                } => {
                    apart.push(PieceApart::Otherwise(&*was.piece));
                    apart.push(PieceApart::Otherwise(&*now.piece));
                }
            }
        }
        apart
    }
}

fn meets(a: Rect<Meters>, b: Rect<Meters>) -> bool {
    a.min_x() <= b.max_x()
        && b.min_x() <= a.max_x()
        && a.min_y() <= b.max_y()
        && b.min_y() <= a.max_y()
}
