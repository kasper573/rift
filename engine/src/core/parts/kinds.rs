use std::any::{Any, TypeId};
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::asking::{Laying, Seen};
use super::index::Mark;
use super::set::{Changing, KindWork, LazyParts, PartSet, PartsOf};
use super::sums::PartSums;
use super::{LazyPart, PartScene, SceneField, ScenePart, SceneSetting};
use crate::core::content::ContentAsk;
use crate::core::work::OffFrame;

/// The kinds of a scene in the order they are made. A kind may ask only for those before it.
pub struct PartKinds<S: PartScene>(Vec<(TypeId, &'static str, Box<dyn Kind<S>>)>);

impl<S: PartScene> Default for PartKinds<S> {
    fn default() -> PartKinds<S> {
        PartKinds(Vec::new())
    }
}

impl<S: PartScene> PartKinds<S> {
    pub fn part<P: ScenePart<S>>(self) -> PartKinds<S> {
        self.with::<P>(OfParts::<P>(PhantomData))
    }

    pub fn field<F: SceneField<S>>(self) -> PartKinds<S> {
        self.with::<F>(OfField::<F>(PhantomData))
    }

    pub fn setting<T: SceneSetting<S>>(self) -> PartKinds<S> {
        self.with::<T>(OfSetting::<T>(PhantomData))
    }

    pub fn lazy<C: LazyPart<S>>(self) -> PartKinds<S> {
        self.with::<C>(OfLazy::<C>(PhantomData))
    }

    fn with<T: 'static>(mut self, kind: impl Kind<S> + 'static) -> PartKinds<S> {
        let name = std::any::type_name::<T>();
        assert!(
            self.turn_of(TypeId::of::<T>()).is_none(),
            "{name} is among the kinds twice"
        );
        self.0.push((TypeId::of::<T>(), name, Box::new(kind)));
        self
    }

    pub(super) fn turn_of(&self, kind: TypeId) -> Option<usize> {
        self.0.iter().position(|(of, ..)| *of == kind)
    }

    pub(super) fn each(&self) -> impl Iterator<Item = (&'static str, &dyn Kind<S>)> {
        self.0.iter().map(|(_, name, kind)| (*name, kind.as_ref()))
    }
}

/// What a kind has standing.
pub(super) type Stands = dyn Any + Send + Sync;

pub(super) trait Kind<S: PartScene>: Send + Sync {
    /// The kind after the change, which found it standing as `was`.
    fn after(
        &self,
        was: Option<&Stands>,
        changing: &Changing<S>,
        sums: &mut PartSums,
    ) -> KindAfter<S>;

    /// Whether the kind, which `stands`, came out otherwise among the parts of the same nodes all made
    /// `anew`.
    fn is_stale(&self, stands: &Stands, anew: &PartSet<S>, off: &OffFrame) -> bool;
}

fn standing<T: 'static>(stands: &Stands) -> &T {
    stands.downcast_ref().expect("a kind stands as itself")
}

pub(super) struct KindAfter<S: PartScene> {
    pub state: Arc<Stands>,
    pub mark: Mark<S::Key>,
    pub work: KindWork,
}

struct OfParts<P>(PhantomData<fn() -> P>);

impl<S: PartScene, P: ScenePart<S>> Kind<S> for OfParts<P> {
    fn after(
        &self,
        was: Option<&Stands>,
        changing: &Changing<S>,
        sums: &mut PartSums,
    ) -> KindAfter<S> {
        let was = was.and_then(|was| was.downcast_ref::<PartsOf<S, P>>());
        let (state, mark, work) = PartsOf::after(was, changing, sums);
        KindAfter {
            state: Arc::new(state),
            mark,
            work,
        }
    }

    fn is_stale(&self, stands: &Stands, anew: &PartSet<S>, _: &OffFrame) -> bool {
        !standing::<PartsOf<S, P>>(stands).stands_as(anew.parts::<P>())
    }
}

struct OfLazy<C>(PhantomData<fn() -> C>);

impl<S: PartScene, C: LazyPart<S>> Kind<S> for OfLazy<C> {
    fn after(
        &self,
        was: Option<&Stands>,
        changing: &Changing<S>,
        _: &mut PartSums,
    ) -> KindAfter<S> {
        let was = was.and_then(|was| was.downcast_ref::<LazyParts<S, C>>());
        KindAfter {
            state: Arc::new(LazyParts::<S, C>::after(was, changing)),
            mark: Mark::default(),
            work: KindWork::default(),
        }
    }

    fn is_stale(&self, stands: &Stands, anew: &PartSet<S>, off: &OffFrame) -> bool {
        let looked_at = standing::<LazyParts<S, C>>(stands).looked_at();
        let mut looked_at = looked_at.into_iter();
        looked_at.any(|(at, part)| *part != *anew.at::<C>(at, off))
    }
}

/// A field as it stands, with what it asked for that isn't told by place.
pub(super) struct Field<F> {
    pub field: F,
    content: Vec<ContentAsk>,
    settings: Vec<usize>,
}

struct OfField<F>(PhantomData<fn() -> F>);

impl<S: PartScene, F: SceneField<S>> Kind<S> for OfField<F> {
    fn after(
        &self,
        was: Option<&Stands>,
        changing: &Changing<S>,
        _: &mut PartSums,
    ) -> KindAfter<S> {
        let was = was.and_then(|was| was.downcast_ref::<Field<F>>());
        let alike = |was: &&Field<F>| {
            let mut settings = was.settings.iter();
            let settings_alike = settings.all(|&setting| !changing.marks[setting].setting);
            let mut content = was.content.iter();
            settings_alike && content.all(|ask| !changing.content_changed(ask))
        };
        let (content, record) = changing.content.recorded();
        let laying = Laying {
            seen: changing.seen(),
            content: &content,
            off: changing.off,
            marks: &changing.marks,
            changed: OnceLock::new(),
            settings: Mutex::default(),
        };
        let kept = was.filter(alike);
        let field = F::after(kept.map(|was| &was.field), &laying);
        let settings = laying.settings.into_inner();
        let (mut settings, mut content) = (
            settings.unwrap_or_else(PoisonError::into_inner),
            record.take(),
        );
        // What stands on from before was laid by what was asked then.
        if let Some(kept) = kept {
            settings.extend(&kept.settings);
            content.extend_from_slice(&kept.content);
        }
        settings.sort_unstable();
        settings.dedup();
        content.sort_unstable();
        content.dedup();
        let places = was.map_or_else(Vec::new, |was| field.apart(&was.field));
        let mark = Mark {
            places,
            ..Mark::default()
        };
        KindAfter {
            state: Arc::new(Field {
                field,
                content,
                settings,
            }),
            mark,
            work: KindWork::default(),
        }
    }

    fn is_stale(&self, stands: &Stands, anew: &PartSet<S>, _: &OffFrame) -> bool {
        let stands = &standing::<Field<F>>(stands).field;
        !stands.apart(anew.field::<F>()).is_empty()
    }
}

pub(super) struct Setting<T>(pub T);

struct OfSetting<T>(PhantomData<fn() -> T>);

impl<S: PartScene, T: SceneSetting<S>> Kind<S> for OfSetting<T> {
    fn after(
        &self,
        was: Option<&Stands>,
        changing: &Changing<S>,
        _: &mut PartSums,
    ) -> KindAfter<S> {
        let now = T::of(&Laying {
            seen: changing.seen(),
            content: changing.content,
            off: changing.off,
            marks: &changing.marks,
            changed: OnceLock::new(),
            settings: Mutex::default(),
        });
        let was = was.and_then(|was| was.downcast_ref::<Setting<T>>());
        let mark = Mark {
            setting: was.is_none_or(|was| was.0 != now),
            ..Mark::default()
        };
        KindAfter {
            state: Arc::new(Setting(now)),
            mark,
            work: KindWork::default(),
        }
    }

    fn is_stale(&self, stands: &Stands, anew: &PartSet<S>, _: &OffFrame) -> bool {
        standing::<Setting<T>>(stands).0 != *anew.setting::<T>()
    }
}

impl<S: PartScene> Changing<'_, S> {
    pub fn seen(&self) -> Seen<'_, S> {
        Seen {
            kinds: self.kinds,
            states: &self.states,
            given: self.given,
        }
    }
}
