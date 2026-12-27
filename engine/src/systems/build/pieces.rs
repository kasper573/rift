//! The pieces the engine builds of an area's buildings and of what its scene lays, where each
//! stands.

use std::sync::Arc;

use super::stood::{BuiltPiece, BuiltShape};
use crate::core::math::Rect;
use crate::core::spatial::SpatialIndex;
use crate::core::units::Meters;
use crate::systems::area::scenery::expand::{ChunkSpan, SceneryChunk};

/// Every piece the buildings of an area build, each with the place among the area's prop sources
/// of its building and the chunk of the area's ground the building stands in.
#[derive(Debug)]
pub struct BuiltPieces {
    stood: Vec<(SceneryChunk, u32, BuiltPiece)>,
    filed: SpatialIndex,
}

/// The ground a filed piece's cells span each way.
const FILED_CELL: Meters = Meters(16.0);

impl BuiltPieces {
    /// The pieces of `stood` standing on `ground`, each with its building's place among the
    /// area's prop sources.
    pub fn of(ground: Rect<Meters>, stood: impl IntoIterator<Item = (u32, BuiltPiece)>) -> Self {
        let stood: Vec<_> = stood
            .into_iter()
            .filter_map(|(source, piece)| {
                Some((SceneryChunk::at(ground, piece.at)?, source, piece))
            })
            .collect();
        let mut filed = SpatialIndex::new(FILED_CELL);
        filed.refile(stood.iter().map(|(.., piece)| piece.ground()));
        BuiltPieces { stood, filed }
    }

    /// The pieces standing over some of `stretch`.
    pub fn over(&self, stretch: Rect<Meters>) -> impl Iterator<Item = &BuiltPiece> {
        self.filed.within(stretch).map(|index| &self.stood[index].2)
    }

    /// The ground under every piece that stands here and not in `before`, or there and not here.
    pub fn changes_from(&self, before: &BuiltPieces) -> Vec<Rect<Meters>> {
        let gone_from = |from: &BuiltPieces, to: &BuiltPieces| -> Vec<Rect<Meters>> {
            (from.stood.iter())
                .map(|(.., piece)| (piece, piece.ground()))
                .filter(|(piece, ground)| !to.over(*ground).any(|other| other.stands_as(piece)))
                .map(|(_, ground)| ground)
                .collect()
        };
        let mut changed = gone_from(self, before);
        changed.extend(gone_from(before, self));
        changed
    }

    /// The pieces of the buildings standing in the chunks of `span`, each with its building's
    /// place among the area's prop sources.
    pub fn within(&self, span: &ChunkSpan) -> impl Iterator<Item = (u32, &BuiltPiece)> {
        self.stood
            .iter()
            .filter(|(chunk, ..)| span.holds(*chunk))
            .map(|(_, source, piece)| (*source, piece))
    }

    /// Every piece where it stands, each with its building's place among the area's prop
    /// sources.
    pub fn stood(&self) -> impl Iterator<Item = (u32, &BuiltPiece)> {
        self.stood.iter().map(|(_, source, piece)| (*source, piece))
    }

    /// The shape of every piece, once for each piece built as it.
    pub fn shapes(&self) -> impl Iterator<Item = &Arc<BuiltShape>> {
        self.stood.iter().map(|(.., piece)| &piece.shape)
    }
}
