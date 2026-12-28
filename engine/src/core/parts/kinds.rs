use std::any::{Any, TypeId};
use std::collections::BTreeSet;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::asking::{Laying, Seen};
use super::index::Mark;
use super::set::{Changing, KindWork, LazyParts, PartSet, PartsOf};
use super::sums::PartSums;
use super::{LazyPart, PartScene, SceneField, SceneList, ScenePart, SceneSetting};
use crate::core::content::ContentAsk;
use crate::core::math::{Rect, Size};
use crate::core::work::OffFrame;

/// The kinds of a scene in the order they are made. A kind may ask only for those before it.
pub struct PartKinds<S: PartScene> {
    kinds: Vec<(TypeId, &'static str, Box<dyn Kind<S>>)>,
    /// How many of them stand wherever the scene does.
    standing: Option<usize>,
}

impl<S: PartScene> Default for PartKinds<S> {
    fn default() -> PartKinds<S> {
        PartKinds {
            kinds: Vec::new(),
            standing: None,
        }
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
        self.with::<T>(OfSetting::<T> {
            differing: |_, _| BTreeSet::new(),
        })
    }

    pub fn list<T: SceneList<S>>(self) -> PartKinds<S> {
        self.with::<T>(OfSetting::<T> {
            differing: |was, now| {
                let (was, now) = (was.listed(), now.listed());
                let places = 0..was.len().max(now.len());
                places.filter(|&nth| was.get(nth) != now.get(nth)).collect()
            },
        })
    }

    pub fn lazy<C: LazyPart<S>>(self) -> PartKinds<S> {
        self.with::<C>(OfLazy::<C>(PhantomData))
    }

    /// Has the kinds listed after this stand only in a set that is [`PartSet::judged`], such as what
    /// breaks a rule: standing the scene to be seen makes nothing of them.
    pub fn judged(self) -> PartKinds<S> {
        PartKinds {
            standing: Some(self.kinds.len()),
            ..self
        }
    }

    fn with<T: 'static>(mut self, kind: impl Kind<S> + 'static) -> PartKinds<S> {
        let name = std::any::type_name::<T>();
        assert!(
            self.turn_of(TypeId::of::<T>()).is_none(),
            "{name} is among the kinds twice"
        );
        self.kinds.push((TypeId::of::<T>(), name, Box::new(kind)));
        self
    }

    pub(super) fn turn_of(&self, kind: TypeId) -> Option<usize> {
        self.kinds.iter().position(|(of, ..)| *of == kind)
    }

    /// The kinds a scene stood `to` that has, in order.
    pub(super) fn each(&self, to: StoodTo) -> impl Iterator<Item = (&'static str, &dyn Kind<S>)> {
        let all = self.kinds.len();
        let many = match to {
            StoodTo::BeSeen => self.standing.unwrap_or(all),
            StoodTo::BeJudged => all,
        };
        let kinds = self.kinds[..many].iter();
        kinds.map(|(_, name, kind)| (*name, kind.as_ref()))
    }
}

/// What a scene is stood for, and with that how many of its kinds stand.
#[derive(Clone, Copy)]
pub(super) enum StoodTo {
    BeSeen,
    BeJudged,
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
        let after = LazyParts::<S, C>::after(was, changing);
        let spot = |at| Rect::new(at, Size::zero());
        KindAfter {
            state: Arc::new(after.parts),
            mark: Mark {
                places: after.otherwise.into_iter().map(spot).collect(),
                ..Mark::default()
            },
            work: KindWork {
                changed: after.went,
                ..KindWork::default()
            },
        }
    }

    fn is_stale(&self, stands: &Stands, anew: &PartSet<S>, off: &OffFrame) -> bool {
        let at_hand = standing::<LazyParts<S, C>>(stands).at_hands();
        let mut at_hand = at_hand.into_iter();
        at_hand.any(|(at, part)| *part != *anew.at::<C>(at, off))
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

struct OfSetting<T> {
    /// The places the setting lists another thing at than it did, for one that lists any.
    differing: fn(&T, &T) -> BTreeSet<usize>,
}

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
            listed: was.map_or_else(BTreeSet::new, |was| (self.differing)(&was.0, &now)),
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
