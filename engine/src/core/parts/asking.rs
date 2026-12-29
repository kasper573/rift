use std::any::Any;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::change::{KeyedParts, PartsSince, differing_parts, parts_since, places_apart};
use super::index::{AskedThing, Asks, Mark};
use super::kinds::{Field, Setting, Stands};
use super::set::{Changing, LazyParts, PartsOf};
use super::sums::{PartSums, Summed, told};
use super::{
    KindOf, LazyPart, PartKey, PartName, PartScene, PlacesAsked, ReadByPlace, SceneField,
    SceneList, ScenePart, SceneSetting, meet,
};
use crate::core::content::{Content, ContentRecord};
use crate::core::math::{Rect, Size};
use crate::core::units::Meters;
use crate::core::work::OffFrame;

/// All a part may read as it is made. Every question is recorded with the part, so it is made again
/// once the answer is another: also where the answer was that there is nothing. `K` is the kind that
/// asks: only a kind listed before it can be asked for, or the ask doesn't compile.
pub struct Asking<'a, S: PartScene, K> {
    seen: Seen<'a, S>,
    node: Option<S::Key>,
    content: &'a Content,
    off: &'a OffFrame,
    asks: Mutex<Asks>,
    found: AtomicUsize,
    /// The fields asked for, by their turns, each held to where it was, in a build that checks itself.
    held: OnceLock<Box<[OnceLock<HeldField>]>>,
    asks_as: PhantomData<fn() -> K>,
}

struct HeldField {
    field: Box<dyn Any + Send + Sync>,
    asked: PlacesAsked,
}

impl<'a, S: PartScene, K: KindOf<S>> Asking<'a, S, K> {
    /// The content, which records what is asked of it: a row, or a whole table where it is asked for
    /// as one.
    pub fn content(&self) -> &'a Content {
        self.content
    }

    /// The node the parts are made of: none for a part of a place.
    pub fn node(&self) -> Option<S::Key> {
        self.node
    }

    /// What the same node brings of an earlier kind.
    pub fn own<P: ScenePart<S>>(&self) -> &'a [P] {
        let node = self
            .node
            .expect("only what is made of a node has more of its own");
        self.note(|asks| _ = asks.things.insert(AskedThing::Own(P::TURN)));
        self.before::<P>().parts::<P>().brought(node)
    }

    /// Every part of an earlier kind that covers any of `within`, in the scene's order.
    pub fn near<P: ScenePart<S>>(&self, within: Rect<Meters>) -> Vec<(PartKey<S::Key>, &'a P)> {
        self.note(|asks| asks.places.push((P::TURN, within)));
        let near = self.before::<P>().parts::<P>().near(within);
        self.found.fetch_add(near.len(), Ordering::Relaxed);
        near
    }

    /// Every part of an earlier kind that goes by `name`, in the scene's order.
    pub fn named<P: ScenePart<S>>(&self, name: PartName) -> Vec<(PartKey<S::Key>, &'a P)> {
        self.note(|asks| _ = asks.things.insert(AskedThing::Named(P::TURN, name)));
        let named = self.before::<P>().parts::<P>().named(name);
        self.found.fetch_add(named.len(), Ordering::Relaxed);
        named
    }

    /// A field laid before, to be read within what it was asked for alone.
    pub fn field<F: SceneField<S>>(&self, within: Rect<Meters>) -> &F {
        self.note(|asks| asks.places.push((F::TURN, within)));
        let field = self.before::<F>().field::<F>();
        if !cfg!(debug_assertions) {
            return field;
        }
        let of_each = || (0..K::TURN).map(|_| OnceLock::new()).collect();
        let held = self.held.get_or_init(of_each)[F::TURN].get_or_init(|| {
            let asked = PlacesAsked::of_a_part();
            HeldField {
                field: Box::new(field.held_to(&asked)),
                asked,
            }
        });
        held.asked.ask(within);
        held.field.downcast_ref().expect("a field held as itself")
    }

    pub fn setting<T: SceneSetting<S>>(&self) -> &'a T {
        self.note(|asks| _ = asks.things.insert(AskedThing::Setting(T::TURN)));
        self.before::<T>().setting()
    }

    /// What a setting lists at `nth`, whatever else it lists: nothing past its end.
    pub fn listed<T: SceneList<S>>(&self, nth: usize) -> Option<&'a T::Listed> {
        self.note(|asks| _ = asks.things.insert(AskedThing::Listed(T::TURN, nth)));
        self.before::<T>().setting::<T>().listed().get(nth)
    }

    /// A part of an earlier kind that is made when someone looks at its place.
    pub fn at<C: LazyPart<S>>(&self, at: C::At) -> Arc<C> {
        let lazy = self.before::<C>().lazy::<C>();
        let made = lazy.made_at(at, self.seen, (self.content, self.off));
        if self.node.is_some() {
            lazy.rest_on(at, &made.asks);
            let middle = Rect::new(C::middle(at), Size::zero());
            self.note(|asks| asks.places.push((C::TURN, middle)));
        } else {
            // Its pool may let go of either part at any time, so each answers for all it rests on.
            self.note(|asks| {
                asks.things.extend(made.asks.things.iter().cloned());
                asks.places.extend(&made.asks.places);
            });
        }
        made.part.clone()
    }

    /// Parts are made off the frame alone, so what one reads may be worked out as it is read.
    pub fn off(&self) -> &'a OffFrame {
        self.off
    }

    pub(super) fn of(
        seen: Seen<'a, S>,
        node: Option<S::Key>,
        content: &'a Content,
        off: &'a OffFrame,
    ) -> Asking<'a, S, K> {
        Asking {
            seen,
            node,
            content,
            off,
            asks: Mutex::default(),
            found: AtomicUsize::new(0),
            held: OnceLock::new(),
            asks_as: PhantomData,
        }
    }

    /// What was asked in all, and how many parts were found by it.
    pub(super) fn told(self, record: &ContentRecord) -> (Asks, usize) {
        let mut asks = self
            .asks
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        let of_content = record.take().into_iter().map(AskedThing::Content);
        asks.things.extend(of_content);
        asks.places
            .sort_unstable_by(|a, b| in_order(a).cmp(&in_order(b)));
        asks.places.dedup();
        (asks, self.found.into_inner())
    }

    /// The kinds made so far, to ask `P` of.
    fn before<P: KindOf<S>>(&self) -> Seen<'a, S> {
        self.seen.before::<P, K>()
    }

    fn note(&self, ask: impl FnOnce(&mut Asks)) {
        ask(&mut self.asks.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

fn in_order((kind, asked): &(usize, Rect<Meters>)) -> impl Ord {
    let (min, max) = (asked.min(), asked.max());
    (*kind, [min.x, min.y, max.x, max.y].map(f64::to_bits))
}

/// All a field or a setting may read as it is worked out: `K`, which reads only what is listed before it,
/// or it doesn't compile.
pub struct Laying<'a, S: PartScene, K> {
    seen: Seen<'a, S>,
    content: &'a Content,
    off: &'a OffFrame,
    marks: &'a [Mark<S::Key>],
    changed: OnceLock<Vec<Rect<Meters>>>,
    /// The kinds it read, by their turns, and how many of their parts it was handed.
    read: Mutex<Vec<usize>>,
    /// What the parts of each kind made so far tell of the whole scene.
    sums: &'a [PartSums],
    found: AtomicUsize,
    lays: PhantomData<fn() -> K>,
}

impl<'a, S: PartScene, K: KindOf<S>> Laying<'a, S, K> {
    pub fn content(&self) -> &'a Content {
        self.content
    }

    pub fn off(&self) -> &'a OffFrame {
        self.off
    }

    /// The ground every part and field before this one changed on. A field that read what lies nowhere, or
    /// of the content, is laid whole once that is otherwise, with nothing before it.
    pub fn changed(&self) -> &[Rect<Meters>] {
        self.changed.get_or_init(|| all_changed(self.marks))
    }

    /// The ground `P`, an earlier kind, changed on.
    pub fn changed_of<P: KindOf<S>>(&self) -> &'a [Rect<Meters>] {
        self.noted::<P>();
        self.marks[P::TURN].places.told()
    }

    pub fn near<P: ScenePart<S>>(&self, within: Rect<Meters>) -> Vec<(PartKey<S::Key>, &'a P)> {
        self.handed(self.noted::<P>().parts::<P>().near(within))
    }

    pub fn every<P: ScenePart<S>>(&self) -> Vec<(PartKey<S::Key>, &'a P)> {
        self.handed(self.noted::<P>().parts::<P>().every())
    }

    /// The parts of an earlier kind as they stand now, for a field that is worked out where it is
    /// read, after this.
    pub fn held<P: ScenePart<S>>(&self) -> HeldParts<S, P> {
        HeldParts::of(self.noted::<P>().parts::<P>().clone())
    }

    pub fn field<F: SceneField<S>>(&self) -> &'a F {
        self.noted::<F>().field::<F>()
    }

    pub fn setting<T: SceneSetting<S>>(&self) -> &'a T {
        self.noted::<T>().setting::<T>()
    }

    /// Each value the parts so far tell of the whole scene, once and in order.
    pub fn summed<T: Summed>(&self) -> impl Iterator<Item = &'a T> + use<'a, T, S, K> {
        told(self.sums).into_iter()
    }

    /// What the scene is given to stand on. Nobody can tell what of it an edit changed, so no part may
    /// ask for it: a field or a setting that holds some of it tells where that is otherwise.
    pub fn given(&self) -> &'a S::Given {
        self.seen.given
    }

    pub(super) fn of(changing: &'a Changing<'_, S>, content: &'a Content) -> Laying<'a, S, K> {
        Laying {
            seen: changing.seen(),
            content,
            off: changing.off,
            marks: &changing.marks,
            sums: &changing.sums,
            changed: OnceLock::new(),
            read: Mutex::default(),
            found: AtomicUsize::new(0),
            lays: PhantomData,
        }
    }

    /// The kinds that were read, by their turns, and how many of their parts were handed out.
    pub(super) fn told(self) -> (Vec<usize>, usize) {
        let read = self.read.into_inner();
        let read = read.unwrap_or_else(PoisonError::into_inner);
        (read, self.found.into_inner())
    }

    /// The kinds made so far, to read `P` of.
    fn noted<P: KindOf<S>>(&self) -> Seen<'a, S> {
        let mut kinds = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        kinds.push(P::TURN);
        self.seen.before::<P, K>()
    }

    fn handed<T>(&self, parts: Vec<T>) -> Vec<T> {
        self.found.fetch_add(parts.len(), Ordering::Relaxed);
        parts
    }
}

/// The parts of a kind as they stood when they were taken, whatever became of them since. A copy
/// costs the same however many there are.
pub struct HeldParts<S: PartScene, P> {
    parts: PartsOf<S, P>,
    asked: PlacesAsked,
}

impl<S: PartScene, P> Clone for HeldParts<S, P> {
    fn clone(&self) -> HeldParts<S, P> {
        HeldParts {
            parts: self.parts.clone(),
            asked: self.asked.clone(),
        }
    }
}

impl<S: PartScene, P> Default for HeldParts<S, P> {
    fn default() -> HeldParts<S, P> {
        HeldParts::of(PartsOf::default())
    }
}

impl<S: PartScene, P: ScenePart<S>> ReadByPlace for HeldParts<S, P> {
    fn apart(&self, was: &HeldParts<S, P>) -> Vec<Rect<Meters>> {
        places_apart(&was.parts, &self.parts)
    }

    fn held_to(&self, asked: &PlacesAsked) -> HeldParts<S, P> {
        HeldParts {
            parts: self.parts.clone(),
            asked: asked.clone(),
        }
    }
}

impl<S: PartScene, P> HeldParts<S, P> {
    pub(super) fn of(parts: PartsOf<S, P>) -> HeldParts<S, P> {
        HeldParts {
            parts,
            asked: PlacesAsked::default(),
        }
    }
}

impl<S: PartScene, P: ScenePart<S>> HeldParts<S, P> {
    /// The parts of `was` that don't stand alike here, and those here that don't there: all of them where
    /// nothing was before.
    pub fn otherwise_than<'a>(
        &'a self,
        was: Option<&'a HeldParts<S, P>>,
    ) -> (KeyedParts<'a, S, P>, KeyedParts<'a, S, P>) {
        match was {
            Some(was) => differing_parts(&was.parts, &self.parts),
            None => (Vec::new(), self.parts.every()),
        }
    }

    /// Every part that covers any of `within`, in the scene's order.
    pub fn near(&self, within: Rect<Meters>) -> Vec<(PartKey<S::Key>, &P)> {
        debug_assert!(self.asked.hold(within), "{within:?} was never asked for");
        self.parts.near(within)
    }

    /// What leads from the parts of `was` to these: from none where there is none.
    pub fn since<'p>(&'p self, was: Option<&'p HeldParts<S, P>>) -> PartsSince<'p, S, P> {
        parts_since(was.map(|was| &was.parts), &self.parts)
    }

    /// What one node brings of the kind.
    pub fn brought(&self, node: S::Key) -> &[P] {
        let brought = self.parts.brought(node);
        debug_assert!(
            (brought.iter().filter_map(P::covers)).all(|lies| self.asked.meet(lies)),
            "what {node:?} brings lies where nobody asked"
        );
        brought
    }

    /// How many nodes bring any of the kind.
    pub fn many(&self) -> usize {
        debug_assert!(
            self.asked.are_nobodys(),
            "no place tells how many there are"
        );
        self.parts.held.len()
    }

    /// Every part, in the scene's order.
    pub fn every(&self) -> Vec<(PartKey<S::Key>, &P)> {
        debug_assert!(self.asked.are_nobodys(), "no place tells of all of them");
        self.parts.every()
    }
}

/// The kinds made so far.
pub(super) struct Seen<'a, S: PartScene> {
    pub states: &'a [Arc<Stands>],
    pub given: &'a S::Given,
}

impl<S: PartScene> Clone for Seen<'_, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: PartScene> Copy for Seen<'_, S> {}

impl<'a, S: PartScene> Seen<'a, S> {
    /// The same, for `K` to ask `P` of.
    fn before<P: KindOf<S>, K: KindOf<S>>(self) -> Seen<'a, S> {
        const {
            assert!(
                P::TURN < K::TURN,
                "a kind asks only for those listed before it"
            )
        };
        self
    }

    pub fn parts<P: ScenePart<S>>(self) -> &'a PartsOf<S, P> {
        self.standing::<P, _>()
    }

    pub fn field<F: SceneField<S>>(self) -> &'a F {
        &self.standing::<F, Field<F>>().field
    }

    pub fn setting<T: SceneSetting<S>>(self) -> &'a T {
        &self.standing::<T, Setting<T>>().0
    }

    pub fn lazy<C: LazyPart<S>>(self) -> &'a LazyParts<S, C> {
        self.standing::<C, _>()
    }

    fn standing<K: KindOf<S>, T: 'static>(self) -> &'a T {
        let Some(state) = self.states.get(K::TURN) else {
            let name = std::any::type_name::<K>();
            panic!("{name} stands only where the scene is judged");
        };
        state.downcast_ref().expect("a kind stands as itself")
    }
}

/// The ground of `marks` in one.
fn all_changed<K>(marks: &[Mark<K>]) -> Vec<Rect<Meters>> {
    let mut changed: Vec<Rect<Meters>> = Vec::new();
    for &place in marks.iter().flat_map(|mark| mark.places.told()) {
        if !changed
            .iter()
            .any(|known| meet(*known, place) && known.contains_rect(&place))
        {
            changed.push(place);
        }
    }
    changed
}
