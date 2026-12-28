//! What is worked out of the nodes of a scene, and kept for as long as nothing it asked for changes.
//!
//! A kind of part says how it is made of one node and of what it asks through [`Asking`], and nothing
//! else: every question is recorded as it is put. After a change, exactly the parts whose record meets
//! it are made again, in the order of the kinds, each kind's own changes joining what the later ones
//! are held against. Opening a scene is the same call with nothing standing before it.

mod asking;
mod change;
mod index;
mod kinds;
mod places;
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
pub use change::PartsChange;
pub use kinds::PartKinds;
pub use places::Places;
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

/// A kind of part. Whoever adds one writes how it is made of one node and what it asks for, says the
/// ground it lies on if others are to find it by place, and lists it among the scene's [`PartKinds`].
/// Nothing else is needed: it is then made off the frame, and again only where an edit reaches it.
///
/// A part made again that equals the one standing leaves that one standing, and so what was made of
/// it. Its equality is derived, so it tells apart all the part holds, the ids in it too: an id may
/// stand for another thing in the next content, and a key made of names tells of the names alone.
pub trait ScenePart<S: PartScene>: PartialEq + Send + Sync + Sized + 'static {
    /// What `node` brings of the kind, in order: nothing where it brings none.
    fn of(node: &Arc<S::Node>, asking: &Asking<S>) -> Vec<Self>;

    /// The ground the part is found by, and that changes for whoever asks there when it does.
    fn covers(&self) -> Option<Rect<Meters>> {
        None
    }

    /// Tells what the part, which goes by `key`, adds to what is told of the whole scene.
    fn tally(&self, _key: PartKey<S::Key>, _tally: &mut PartTally) {}
}

/// Something asked for by place that is worked out of parts as one, such as a ground they shape.
///
/// Its equality is derived, as a part's is, so that [`SceneField::apart`] can be held against it: a field
/// that holds something else tells where. What it needs tell nobody it holds as [`Untold`].
pub trait SceneField<S: PartScene>: PartialEq + Send + Sync + Sized + 'static {
    /// The field now: `before`, laid again where [`Laying::changed`] says, or laid whole where
    /// nothing is before it.
    fn after(before: Option<&Self>, laying: &Laying<S>) -> Self;

    /// Where the field reads otherwise than `was`.
    fn apart(&self, was: &Self) -> Vec<Rect<Meters>>;
}

/// Something a field holds that tells nothing the rest of the field doesn't: worked out of the rest, or
/// what the rest was worked out of.
#[derive(Clone, Debug, Default)]
pub struct Untold<T>(pub T);

impl<T> PartialEq for Untold<T> {
    fn eq(&self, _: &Untold<T>) -> bool {
        true
    }
}

/// Something of the scene as a whole. Whoever asked for it is made again when it is another value,
/// and it is worked out after every change to tell, so it reads little.
pub trait SceneSetting<S: PartScene>: PartialEq + Send + Sync + Sized + 'static {
    fn of(laying: &Laying<S>) -> Self;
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
pub trait LazyPart<S: PartScene>: Kept + PartialEq + Sized {
    type At: SceneKey;

    /// The pool it is kept under: one of its own for a kind that weighs much.
    const AGES: &'static Ages = &PART_AGES;

    /// A spot well within the place, which the parts that rest on it know it by: where two share one,
    /// what rests on either is made again with both.
    fn middle(at: Self::At) -> Pos<Meters>;

    fn of(at: Self::At, asking: &Asking<S>) -> Self;
}

/// What is kept of the lazy parts of every scene of the process between them.
pub static PARTS: Pool = Pool::new("parts looked at", Held::Memory);

static PART_AGES: Ages = Ages::new(&PARTS);

/// Whether the two share any ground, be it a point or an edge.
fn meet(a: Rect<Meters>, b: Rect<Meters>) -> bool {
    let (a_min, a_max, b_min, b_max) = (a.min(), a.max(), b.min(), b.max());
    a_min.x <= b_max.x && b_min.x <= a_max.x && a_min.y <= b_max.y && b_min.y <= a_max.y
}
