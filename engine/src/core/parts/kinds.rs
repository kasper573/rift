use std::any::Any;
use std::collections::BTreeSet;
use std::marker::PhantomData;
use std::sync::Arc;

use super::asking::{Laying, Seen};
use super::index::{ChangedGround, Mark};
use super::set::{Changing, KindWork, LazyParts, PartSet, PartsOf};
use super::sums::PartSums;
use super::{LazyPart, PartScene, SceneField, SceneList, ScenePart, SceneSetting};
use crate::core::content::ContentAsk;
use crate::core::math::{Rect, Size};
use crate::core::work::OffFrame;

/// Lists the kinds of a scene in the order they are made, which gives each its turn: a kind may ask only
/// for those before it. The `judged` stand only in a set that is
/// [`PartSet::judged`](crate::core::parts::PartSet::judged), such as what breaks a rule: standing the scene
/// to be seen makes nothing of them.
#[macro_export]
macro_rules! part_kinds {
    (
        $(#[$doc:meta])*
        $vis:vis static $kinds:ident: $scene:ty {
            $($how:ident $kind:ty),+ $(,)?
        }
        $(judged {
            $($judged_how:ident $judged:ty),+ $(,)?
        })?
    ) => {
        $(#[$doc])*
        $vis static $kinds: ::std::sync::LazyLock<$crate::core::parts::PartKinds<$scene>> =
            ::std::sync::LazyLock::new(|| {
                $crate::core::parts::PartKinds::default()
                    $(.$how::<$kind>())+
                    $(.judged()$(.$judged_how::<$judged>())+)?
            });

        const _: () = {
            use $crate::core::parts::{KindOf, turn_among};

            const LISTED: &[&str] = &[$(stringify!($kind),)+ $($(stringify!($judged),)+)?];

            $(impl KindOf<$scene> for $kind {
                const TURN: usize = turn_among(LISTED, stringify!($kind));
            })+
            $($(impl KindOf<$scene> for $judged {
                const TURN: usize = turn_among(LISTED, stringify!($judged));
            })+)?
        };
    };
}

/// The place of `kind` among those `listed`.
pub const fn turn_among(listed: &[&str], kind: &str) -> usize {
    let mut turn = 0;
    while !is_same(listed[turn], kind) {
        turn += 1;
    }
    turn
}

const fn is_same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut nth = 0;
    while nth < a.len() && nth < b.len() && a[nth] == b[nth] {
        nth += 1;
    }
    nth == a.len() && nth == b.len()
}

/// The kinds of a scene in the order they are made, as [`part_kinds!`](crate::part_kinds) lists them.
pub struct PartKinds<S: PartScene> {
    kinds: Vec<(&'static str, Box<dyn Kind<S>>)>,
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

    /// Has the kinds listed after this stand only in a set that is [`PartSet::judged`].
    pub fn judged(self) -> PartKinds<S> {
        PartKinds {
            standing: Some(self.kinds.len()),
            ..self
        }
    }

    fn with<T: 'static>(mut self, kind: impl Kind<S> + 'static) -> PartKinds<S> {
        self.kinds
            .push((std::any::type_name::<T>(), Box::new(kind)));
        self
    }

    /// The kinds a scene stood `to` that has, in order.
    pub(super) fn each(&self, to: StoodTo) -> impl Iterator<Item = (&'static str, &dyn Kind<S>)> {
        let all = self.kinds.len();
        let many = match to {
            StoodTo::BeSeen => self.standing.unwrap_or(all),
            StoodTo::BeJudged => all,
        };
        let kinds = self.kinds[..many].iter();
        kinds.map(|(name, kind)| (*name, kind.as_ref()))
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
        was: Option<&Arc<Stands>>,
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
        was: Option<&Arc<Stands>>,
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
        was: Option<&Arc<Stands>>,
        changing: &Changing<S>,
        _: &mut PartSums,
    ) -> KindAfter<S> {
        let was = was.and_then(|was| was.downcast_ref::<LazyParts<S, C>>());
        let after = LazyParts::<S, C>::after(was, changing);
        let spot = |at| Rect::new(at, Size::zero());
        KindAfter {
            state: Arc::new(after.parts),
            mark: Mark {
                places: (after.otherwise.into_iter().map(spot))
                    .collect::<Vec<_>>()
                    .into(),
                ..Mark::default()
            },
            work: KindWork {
                made: after.made,
                compared: after.compared,
                changed: after.changed,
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

/// A field as it stands, with what of the content it asked for and which kinds it read.
pub(super) struct Field<F> {
    pub field: F,
    content: Vec<ContentAsk>,
    read: Vec<usize>,
}

struct OfField<F>(PhantomData<fn() -> F>);

impl<S: PartScene, F: SceneField<S>> Kind<S> for OfField<F> {
    fn after(
        &self,
        was: Option<&Arc<Stands>>,
        changing: &Changing<S>,
        _: &mut PartSums,
    ) -> KindAfter<S> {
        let stood = was;
        let was = was.and_then(|was| was.downcast_ref::<Field<F>>());
        // What changed on the ground the field itself looks at.
        let alike = |was: &&Field<F>| {
            let mut read = was.read.iter().map(|&kind| &changing.marks[kind]);
            let mut content = was.content.iter();
            read.all(|mark| !mark.setting && !mark.nowhere)
                && content.all(|ask| !changing.content_changed(ask))
        };
        let (content, record) = changing.content.recorded();
        let laying = Laying::of(changing, &content);
        let kept = was.filter(alike);
        let field = F::after(kept.map(|was| &was.field), &laying);
        let ((mut read, found), mut content) = (laying.told(), record.take());
        // What stands on from before was laid by what was asked then.
        if let Some(kept) = kept {
            read.extend(&kept.read);
            content.extend_from_slice(&kept.content);
        }
        read.sort_unstable();
        read.dedup();
        content.sort_unstable();
        content.dedup();
        let work = KindWork {
            found,
            compared: was.map_or(0, |was| was.content.len()),
            ..KindWork::default()
        };
        let state: Arc<Stands> = Arc::new(Field {
            field,
            content,
            read,
        });
        let places = match stood {
            Some(was) => {
                let (now, was) = (state.clone(), was.clone());
                ChangedGround::told_by(move || {
                    let [now, was] = [&now, &was].map(|stands| standing::<Field<F>>(&**stands));
                    now.field.apart(&was.field)
                })
            }
            None => Vec::new().into(),
        };
        KindAfter {
            state,
            mark: Mark {
                places,
                ..Mark::default()
            },
            work,
        }
    }

    fn is_stale(&self, stands: &Stands, anew: &PartSet<S>, _: &OffFrame) -> bool {
        let apart = standing::<Field<F>>(stands).field.apart(anew.field::<F>());
        !apart.is_empty()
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
        was: Option<&Arc<Stands>>,
        changing: &Changing<S>,
        _: &mut PartSums,
    ) -> KindAfter<S> {
        let laying = Laying::of(changing, changing.content);
        let now = T::of(&laying);
        let (_, found) = laying.told();
        let was = was.and_then(|was| was.downcast_ref::<Setting<T>>());
        let setting = was.is_none_or(|was| was.0 != now);
        let listed = was.map_or_else(BTreeSet::new, |was| (self.differing)(&was.0, &now));
        KindAfter {
            state: Arc::new(Setting(now)),
            mark: Mark {
                setting,
                listed,
                ..Mark::default()
            },
            work: KindWork {
                found,
                changed: usize::from(setting),
                ..KindWork::default()
            },
        }
    }

    fn is_stale(&self, stands: &Stands, anew: &PartSet<S>, _: &OffFrame) -> bool {
        standing::<Setting<T>>(stands).0 != *anew.setting::<T>()
    }
}

impl<S: PartScene> Changing<'_, S> {
    pub fn seen(&self) -> Seen<'_, S> {
        Seen {
            states: &self.states,
            given: self.given,
        }
    }
}
