//! What a module works out by itself and lays with it (a way's lamp posts, a wall's gates, a
//! floor's edge wall, a house's dressing), and the places it is told to leave one out.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::serial;
use crate::core::math::Pos;
use crate::core::units::Meters;
use crate::systems::area::prop::PropPlacement;

/// A piece a module works out that was deleted: the piece of that sort nearest where it stood.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeftOut {
    /// How far east the piece stood.
    pub x: Meters,
    /// How far south the piece stood.
    pub y: Meters,
    /// Which sort of piece it was.
    #[schemars(extend("default" = AutomaticPiece::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub piece: AutomaticPiece,
}

impl LeftOut {
    pub fn new(at: Pos<Meters>, piece: AutomaticPiece) -> LeftOut {
        LeftOut {
            x: Meters(at.x),
            y: Meters(at.y),
            piece,
        }
    }

    /// Where the piece stood.
    pub fn at(&self) -> Pos<Meters> {
        Pos::new(self.x.0, self.y.0)
    }
}

/// The sorts of piece a module works out by itself.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomaticPiece {
    /// A prop: a lamp post along a way, a wall's gate, what stands along a floor's edge, a
    /// house's dressing.
    #[default]
    Prop,
    /// A stretch of the wall a floor builds down its edge.
    Wall,
    /// A flight of steps a way builds where it climbs an edge.
    Steps,
}

/// The farthest from where a piece stood the piece left out may lie.
pub const SKIP_REACH: Meters = Meters(2.0);

/// `pieces` but those `gone` leaves out, each the piece of the sort `piece` nearest it, within
/// [`SKIP_REACH`], that lies `at` where `at` says.
pub fn left_out<T>(
    gone: &[LeftOut],
    piece: AutomaticPiece,
    pieces: Vec<T>,
    at: impl Fn(&T) -> Pos<Meters>,
) -> Vec<T> {
    let hidden = hidden(gone, piece, pieces.iter().map(&at));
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

/// Which of the pieces lying at `places` `gone` of the sort `piece` leaves out, by their place
/// among them.
pub fn hidden(
    gone: &[LeftOut],
    piece: AutomaticPiece,
    places: impl Iterator<Item = Pos<Meters>>,
) -> Vec<usize> {
    let stood: Vec<Pos<Meters>> = gone
        .iter()
        .filter(|gone| gone.piece == piece)
        .map(LeftOut::at)
        .collect();
    nearest_pieces(&stood, places)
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

    /// Where what leaves it out says it stood: halfway along its line.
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
