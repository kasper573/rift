//! What is worked out of the nodes of a scene, and kept for as long as nothing it asked for changes.
//!
//! A kind of part says how it is made of one node and of what it asks through [`Asking`], and nothing
//! else: every question is recorded as it is put. After a change, exactly the parts whose record meets
//! it are made again, in the order of the kinds, each kind's own changes joining what the later ones
//! are held against. Opening a scene is the same call with nothing standing before it.

mod asking;
mod by_place;
mod change;
mod index;
mod kinds;
mod places;
mod places_asked;
mod set;
mod sums;

use std::fmt::Debug;
use std::hash::Hash;
use std::sync::Arc;

use crate::core::aged::{Ages, Kept};
use crate::core::budget::{Held, Pool};
use crate::core::math::{Pos, Rect};
use crate::core::units::Meters;

pub use asking::{Asking, HeldParts, Laying};
pub use by_place::{ByPlace, Lies, ReadByPlace, WorkedOut};
pub use change::{PartAt, PartsChange, PartsSince};
pub use kinds::{PartKinds, turn_among};
pub use places::Places;
pub use places_asked::PlacesAsked;
pub use set::{KindWork, NodeEdits, PartSet, PartsAtHand, SceneRank};
pub use sums::{PartTally, Summed};

/// The nodes a set of parts is made of.
pub trait PartScene: Sized + 'static {
    /// What a node goes by for as long as it stands.
    type Key: SceneKey;
    type Node: Send + Sync + 'static;
    /// What it stands on besides its nodes and the content.
    type Given: Send + Sync + 'static;
}

pub trait SceneKey: Copy + Ord + Hash + Debug + Send + Sync + 'static {}

impl<T: Copy + Ord + Hash + Debug + Send + Sync + 'static> SceneKey for T {}

/// One of what a node brings of a kind of part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PartKey<K> {
    pub node: K,
    pub nth: u32,
}

/// One of the kinds of a scene: a part, a field, a setting or a part of a place. Being listed among
/// them with [`part_kinds!`](crate::part_kinds) is what makes it one.
pub trait KindOf<S: PartScene>: Sized + 'static {
    /// Its turn among the kinds, which are made in that order.
    const TURN: usize;
}

/// What some parts of a kind have in common that others look for them by, such as whom each is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PartName(pub u64);

/// A kind of part. Whoever adds one writes how it is made of one node and what it asks for, says the
/// ground it lies on if others are to find it by place, or its name if by that, and lists it among the
/// scene's kinds. Nothing else is needed: it is then made off the frame, and again only where an
/// edit reaches it.
///
/// A part made again that equals the one standing leaves that one standing, and so what was made of
/// it. Its equality is derived, so it tells apart all the part holds, the ids in it too: an id may
/// stand for another thing in the next content, and a key made of names tells of the names alone.
pub trait ScenePart<S: PartScene>: KindOf<S> + PartialEq + Send + Sync {
    /// What `node` brings of the kind, in order: nothing where it brings none.
    fn of(node: &Arc<S::Node>, asking: &Asking<S, Self>) -> Vec<Self>;

    /// The ground the part is found by, and that changes for whoever asks there when it does.
    fn covers(&self) -> Option<Rect<Meters>> {
        None
    }

    /// What the part is found by wherever it lies, and that changes for whoever asks for the name when
    /// it does.
    fn goes_by(&self) -> Option<PartName> {
        None
    }

    /// Tells what the part, which goes by `key`, adds to what is told of the whole scene.
    fn tally(&self, _key: PartKey<S::Key>, _tally: &mut PartTally) {}
}

/// Something asked for by place that is worked out of parts as one, such as a ground they shape. Whoever
/// asked for some of it is made again where it tells that it reads otherwise.
pub trait SceneField<S: PartScene>: KindOf<S> + ReadByPlace + Send + Sync {
    /// The field now: `before`, laid again where [`Laying::changed`] says, or laid whole where
    /// nothing is before it.
    fn after(before: Option<&Self>, laying: &Laying<S, Self>) -> Self;
}

/// Something of the scene as a whole. Whoever asked for it is made again when it is another value,
/// and it is worked out after every change to tell, so it reads little.
pub trait SceneSetting<S: PartScene>: KindOf<S> + PartialEq + Send + Sync {
    fn of(laying: &Laying<S, Self>) -> Self;
}

/// A setting that lists things: whoever asked for some of them alone is made again when one of those
/// is another, whatever becomes of the rest.
pub trait SceneList<S: PartScene>: SceneSetting<S> {
    type Listed: PartialEq;

    fn listed(&self) -> &[Self::Listed];
}

/// A part of a place rather than of a node, made when someone first looks there.
///
/// There is no end to the places of an area, so what is kept of them is bounded by a pool: past it,
/// those nobody looked at lately go, to be made again when someone looks there, but for any someone
/// [holds](PartSet::hold).
pub trait LazyPart<S: PartScene>: KindOf<S> + Kept + PartialEq {
    type At: SceneKey;

    /// The pool it is kept under: one of its own for a kind that weighs much.
    const AGES: &'static Ages = &PART_AGES;

    /// A spot well within the place, which the parts that rest on it know it by: where two share one,
    /// what rests on either is made again with both.
    fn middle(at: Self::At) -> Pos<Meters>;

    fn of(at: Self::At, asking: &Asking<S, Self>) -> Self;
}

/// What is kept of the lazy parts of every scene of the process between them.
pub static PARTS: Pool = Pool::new("parts looked at", Held::Memory);

static PART_AGES: Ages = Ages::new(&PARTS);

/// Whether the two share any ground, be it a point or an edge.
fn meet(a: Rect<Meters>, b: Rect<Meters>) -> bool {
    let (a_min, a_max, b_min, b_max) = (a.min(), a.max(), b.min(), b.max());
    a_min.x <= b_max.x && b_min.x <= a_max.x && a_min.y <= b_max.y && b_min.y <= a_max.y
}
