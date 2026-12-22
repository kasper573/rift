//! The pieces the engine builds of an area's buildings and of what its scene lays, where each
//! stands.

use std::sync::Arc;

use super::building::{BuiltPiece, BuiltShape};
use crate::core::math::Rect;
use crate::core::units::Meters;
use crate::systems::area::scenery::expand::{ChunkSpan, SceneryChunk};

/// Every piece the buildings of an area build, each with the place among the area's prop sources
/// of its building and the chunk of the area's ground the building stands in.
#[derive(Debug, Default)]
pub struct BuiltPieces {
    stood: Vec<(SceneryChunk, u32, BuiltPiece)>,
}

impl BuiltPieces {
    /// The pieces of `stood` standing on `ground`, each with its building's place among the
    /// area's prop sources.
    pub fn of(ground: Rect<Meters>, stood: impl IntoIterator<Item = (u32, BuiltPiece)>) -> Self {
        BuiltPieces {
            stood: stood
                .into_iter()
                .filter_map(|(source, piece)| {
                    Some((SceneryChunk::at(ground, piece.at)?, source, piece))
                })
                .collect(),
        }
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
