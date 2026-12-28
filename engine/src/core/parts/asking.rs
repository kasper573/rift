use std::any::TypeId;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::change::places_apart;
use super::index::{AskedThing, Asks, Mark};
use super::kinds::{Field, Setting, Stands};
use super::set::{Changing, LazyParts, PartsOf};
use super::{
    LazyPart, PartKey, PartKinds, PartScene, SceneField, SceneList, ScenePart, SceneSetting, meet,
};
use crate::core::content::{Content, ContentRecord};
use crate::core::math::{Rect, Size};
use crate::core::units::Meters;
use crate::core::work::OffFrame;

/// All a part may read as it is made. Every question is recorded with the part, so it is made again
/// once the answer is another: also where the answer was that there is nothing.
pub struct Asking<'a, S: PartScene> {
    seen: Seen<'a, S>,
    node: Option<S::Key>,
    content: &'a Content,
    off: &'a OffFrame,
    asks: Mutex<Asks>,
    found: AtomicUsize,
}

impl<'a, S: PartScene> Asking<'a, S> {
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
        let (kind, parts) = self.seen.parts::<P>();
        let node = self
            .node
            .expect("only what is made of a node has more of its own");
        self.note(|asks| _ = asks.things.insert(AskedThing::Own(kind)));
        parts.brought(node)
    }

    /// Every part of an earlier kind that covers any of `within`, in the scene's order.
    pub fn near<P: ScenePart<S>>(&self, within: Rect<Meters>) -> Vec<(PartKey<S::Key>, &'a P)> {
        let (kind, parts) = self.seen.parts::<P>();
        self.note(|asks| asks.places.push((kind, within)));
        let near = parts.near(within);
        self.found.fetch_add(near.len(), Ordering::Relaxed);
        near
    }

    /// A field laid before, to be read within `within` alone.
    pub fn field<F: SceneField<S>>(&self, within: Rect<Meters>) -> &'a F {
        let (kind, field) = self.seen.field::<F>();
        self.note(|asks| asks.places.push((kind, within)));
        field
    }

    pub fn setting<T: SceneSetting<S>>(&self) -> &'a T {
        let (kind, setting) = self.seen.setting::<T>();
        self.note(|asks| _ = asks.things.insert(AskedThing::Setting(kind)));
        setting
    }

    /// What a setting lists at `nth`, whatever else it lists: nothing past its end.
    pub fn listed<T: SceneList<S>>(&self, nth: usize) -> Option<&'a T::Listed> {
        let (kind, list) = self.seen.setting::<T>();
        self.note(|asks| _ = asks.things.insert(AskedThing::Listed(kind, nth)));
        list.listed().get(nth)
    }

    /// A part of an earlier kind that is made when someone looks at its place.
    pub fn at<C: LazyPart<S>>(&self, at: C::At) -> Arc<C> {
        let name = std::any::type_name::<C>();
        let (kind, lazy) = self.seen.state::<LazyParts<S, C>>(TypeId::of::<C>(), name);
        let made = lazy.made_at(at, self.seen, (self.content, self.off));
        if self.node.is_some() {
            lazy.rest_on(at, &made.asks);
            let middle = Rect::new(C::middle(at), Size::zero());
            self.note(|asks| asks.places.push((kind, middle)));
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
    ) -> Asking<'a, S> {
        Asking {
            seen,
            node,
            content,
            off,
            asks: Mutex::default(),
            found: AtomicUsize::new(0),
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

    fn note(&self, ask: impl FnOnce(&mut Asks)) {
        ask(&mut self.asks.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

fn in_order((kind, asked): &(usize, Rect<Meters>)) -> impl Ord {
    let (min, max) = (asked.min(), asked.max());
    (*kind, [min.x, min.y, max.x, max.y].map(f64::to_bits))
}

/// All a field or a setting may read as it is worked out.
pub struct Laying<'a, S: PartScene> {
    seen: Seen<'a, S>,
    content: &'a Content,
    off: &'a OffFrame,
    marks: &'a [Mark<S::Key>],
    changed: OnceLock<Vec<Rect<Meters>>>,
    /// The kinds it read, by their turns.
    read: Mutex<Vec<usize>>,
}

impl<'a, S: PartScene> Laying<'a, S> {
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

    pub fn near<P: ScenePart<S>>(&self, within: Rect<Meters>) -> Vec<(PartKey<S::Key>, &'a P)> {
        self.noted(self.seen.parts::<P>()).near(within)
    }

    pub fn every<P: ScenePart<S>>(&self) -> Vec<(PartKey<S::Key>, &'a P)> {
        self.noted(self.seen.parts::<P>()).every()
    }

    /// The parts of an earlier kind as they stand now, for a field that is worked out where it is
    /// read, after this.
    pub fn held<P: ScenePart<S>>(&self) -> HeldParts<S, P> {
        HeldParts(self.noted(self.seen.parts::<P>()).clone())
    }

    pub fn field<F: SceneField<S>>(&self) -> &'a F {
        self.noted(self.seen.field::<F>())
    }

    pub fn setting<T: SceneSetting<S>>(&self) -> &'a T {
        self.noted(self.seen.setting::<T>())
    }

    /// What the scene is given to stand on. Nobody can tell what of it an edit changed, so no part may
    /// ask for it: a field or a setting that holds some of it tells where that is otherwise.
    pub fn given(&self) -> &'a S::Given {
        self.seen.given
    }

    pub(super) fn of(changing: &'a Changing<'_, S>, content: &'a Content) -> Laying<'a, S> {
        Laying {
            seen: changing.seen(),
            content,
            off: changing.off,
            marks: &changing.marks,
            changed: OnceLock::new(),
            read: Mutex::default(),
        }
    }

    /// The kinds that were read, by their turns.
    pub(super) fn told(self) -> Vec<usize> {
        let read = self.read.into_inner();
        read.unwrap_or_else(PoisonError::into_inner)
    }

    fn noted<T>(&self, (kind, read): (usize, T)) -> T {
        let mut kinds = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        kinds.push(kind);
        read
    }
}

/// The parts of a kind as they stood when they were taken, whatever became of them since. A copy
/// costs the same however many there are.
pub struct HeldParts<S: PartScene, P>(PartsOf<S, P>);

impl<S: PartScene, P> Clone for HeldParts<S, P> {
    fn clone(&self) -> HeldParts<S, P> {
        HeldParts(self.0.clone())
    }
}

impl<S: PartScene, P: ScenePart<S>> PartialEq for HeldParts<S, P> {
    fn eq(&self, other: &HeldParts<S, P>) -> bool {
        self.0.stands_as(&other.0)
    }
}

impl<S: PartScene, P: ScenePart<S>> HeldParts<S, P> {
    /// Every part that covers any of `within`, in the scene's order.
    pub fn near(&self, within: Rect<Meters>) -> Vec<(PartKey<S::Key>, &P)> {
        self.0.near(within)
    }

    /// The ground each of the parts covers.
    pub fn places(&self) -> impl Iterator<Item = Rect<Meters>> {
        let parts = self
            .0
            .held
            .values()
            .flat_map(|brought| brought.parts.iter());
        parts.filter_map(ScenePart::covers)
    }

    /// The ground the parts that stand here and not in `was`, or there and not here, cover.
    pub fn apart_from(&self, was: &HeldParts<S, P>) -> Vec<Rect<Meters>> {
        places_apart(&was.0, &self.0)
    }
}

/// The kinds made so far.
pub(super) struct Seen<'a, S: PartScene> {
    pub kinds: &'a PartKinds<S>,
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
    pub fn parts<P: ScenePart<S>>(self) -> (usize, &'a PartsOf<S, P>) {
        self.state(TypeId::of::<P>(), std::any::type_name::<P>())
    }

    pub fn field<F: SceneField<S>>(self) -> (usize, &'a F) {
        let (kind, field) = self.state::<Field<F>>(TypeId::of::<F>(), std::any::type_name::<F>());
        (kind, &field.field)
    }

    pub fn setting<T: SceneSetting<S>>(self) -> (usize, &'a T) {
        let name = std::any::type_name::<T>();
        let (kind, setting) = self.state::<Setting<T>>(TypeId::of::<T>(), name);
        (kind, &setting.0)
    }

    pub fn state<T: 'static>(self, kind: TypeId, name: &str) -> (usize, &'a T) {
        let Some(turn) = self.kinds.turn_of(kind) else {
            panic!("{name} is not among the kinds of the scene");
        };
        let Some(state) = self.states.get(turn) else {
            panic!("{name} is made later than what asks for it");
        };
        let state = state.downcast_ref();
        (turn, state.expect("a kind stands as itself"))
    }
}

/// The ground of `marks` in one.
fn all_changed<K>(marks: &[Mark<K>]) -> Vec<Rect<Meters>> {
    let mut changed: Vec<Rect<Meters>> = Vec::new();
    for &place in marks.iter().flat_map(|mark| &mark.places) {
        if !changed
            .iter()
            .any(|known| meet(*known, place) && known.contains_rect(&place))
        {
            changed.push(place);
        }
    }
    changed
}
