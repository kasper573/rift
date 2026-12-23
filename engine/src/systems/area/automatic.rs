//! What a module works out by itself and lays with it (a way's lamp posts, a wall's gates, a
//! floor's edge wall, a house's dressing, a strew's props), what the ground grows by its
//! terrains, and the places either is told to leave one out.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::serial;
use crate::core::math::Pos;
use crate::core::units::Meters;
use crate::systems::area::prop::PropPlacement;

/// A place a module leaves out a piece it works out: the piece of that sort nearest it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Skip {
    /// Where the piece that is left out would stand.
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub at: Pos<Meters>,
    pub piece: AutomaticPiece,
}

/// The sorts of piece a module works out by itself.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomaticPiece {
    /// A prop: a lamp post along a way, a wall's gate, what stands along a floor's edge, a
    /// house's dressing, a strew's.
    Prop,
    /// A stretch of the wall a floor builds down its edge.
    Wall,
    /// A flight of steps a way builds where it climbs an edge.
    Steps,
    /// A prop the ground grows by its terrain: a tree, a bush, a tuft.
    Stand,
}

/// The farthest from a skip the piece it leaves out may lie.
pub const SKIP_REACH: Meters = Meters(2.0);

/// `pieces` but those `skips` leave out, each the piece of the sort `piece` nearest it, within
/// [`SKIP_REACH`], that lies `at` where `at` says.
pub fn left_out<T>(
    skips: &[Skip],
    piece: AutomaticPiece,
    pieces: Vec<T>,
    at: impl Fn(&T) -> Pos<Meters>,
) -> Vec<T> {
    let hidden = hidden(skips, piece, pieces.iter().map(&at));
    if hidden.is_empty() {
        return pieces;
    }
    pieces
        .into_iter()
        .enumerate()
        .filter(|(index, _)| !hidden.contains(index))
        .map(|(_, kept)| kept)
        .collect()
}

/// Which of the pieces lying at `places` `skips` of the sort `piece` leave out, by their place
/// among them.
pub fn hidden(
    skips: &[Skip],
    piece: AutomaticPiece,
    places: impl Iterator<Item = Pos<Meters>>,
) -> Vec<usize> {
    let skips: Vec<Pos<Meters>> = skips
        .iter()
        .filter(|skip| skip.piece == piece)
        .map(|skip| skip.at)
        .collect();
    nearest_pieces(&skips, places)
}

/// Which of the pieces lying at `places` lie nearest each of `left_out`, within [`SKIP_REACH`],
/// by their place among them.
pub fn nearest_pieces(
    left_out: &[Pos<Meters>],
    places: impl Iterator<Item = Pos<Meters>>,
) -> Vec<usize> {
    if left_out.is_empty() {
        return Vec::new();
    }
    let mut nearest: Vec<Option<(usize, f64)>> = vec![None; left_out.len()];
    for (index, at) in places.enumerate() {
        for (skip, held) in left_out.iter().zip(&mut nearest) {
            let off = (at - *skip).length();
            if off <= SKIP_REACH.0 && held.is_none_or(|(_, nearer)| off < nearer) {
                *held = Some((index, off));
            }
        }
    }
    nearest
        .into_iter()
        .flatten()
        .map(|(index, _)| index)
        .collect()
}

/// A piece a module worked out and laid, as a tool shows it: its sort, the line it lies along
/// (a prop's spot alone), and the prop where it is one.
#[derive(Clone, Debug, PartialEq)]
pub struct LaidAutomatic {
    pub piece: AutomaticPiece,
    pub line: Vec<Pos<Meters>>,
    pub prop: Option<PropPlacement>,
}

impl LaidAutomatic {
    pub fn prop(placed: PropPlacement) -> LaidAutomatic {
        LaidAutomatic {
            piece: AutomaticPiece::Prop,
            line: vec![placed.at],
            prop: Some(placed),
        }
    }

    /// Where a skip that leaves it out stands: halfway along its line.
    pub fn middle(&self) -> Pos<Meters> {
        let length: f64 = self
            .line
            .windows(2)
            .map(|ends| ends[0].distance_to(ends[1]))
            .sum();
        let mut left = length / 2.0;
        for ends in self.line.windows(2) {
            let run = ends[0].distance_to(ends[1]);
            if run >= left && run > 0.0 {
                return ends[0].lerp(ends[1], left / run);
            }
            left -= run;
        }
        self.line.first().copied().unwrap_or_else(Pos::origin)
    }
}
