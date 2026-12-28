//! What a field is made of: things read by place, each of which tells by itself where it reads
//! otherwise than it did.

use std::sync::OnceLock;

use imbl::OrdMap;
use imbl::ordmap::DiffItem;

use super::PlacesAsked;
use crate::core::math::Rect;
use crate::core::units::Meters;

/// Something read by place. A field is declared with [`read_by_place!`](crate::read_by_place), which
/// makes it one by all that it holds: so whatever is added to a field is told of from the start, and
/// there is nowhere to leave it out.
pub trait ReadByPlace {
    /// Where it reads otherwise than `was`.
    fn apart(&self, was: &Self) -> Vec<Rect<Meters>>;

    /// The same with every read of it held to `asked`: what a part is handed where the build checks
    /// itself, so one that reads where it never asked fails in the first test that has it do so.
    fn held_to(&self, asked: &PlacesAsked) -> Self;
}

/// Declares something read by place by what it holds, all of which is.
#[macro_export]
macro_rules! read_by_place {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident {
            $($(#[$doc:meta])* $seen:vis $holds:ident: $what:ty),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        $vis struct $name {
            $($(#[$doc])* $seen $holds: $what),+
        }

        impl $crate::core::parts::ReadByPlace for $name {
            fn apart(
                &self,
                was: &$name,
            ) -> Vec<$crate::core::math::Rect<$crate::core::units::Meters>> {
                [$($crate::core::parts::ReadByPlace::apart(&self.$holds, &was.$holds)),+].concat()
            }

            fn held_to(&self, asked: &$crate::core::parts::PlacesAsked) -> $name {
                $name {
                    $($holds: $crate::core::parts::ReadByPlace::held_to(&self.$holds, asked)),+
                }
            }
        }
    };
}

/// What lies somewhere by itself, and so is found there.
pub trait Lies {
    fn lies(&self) -> Rect<Meters>;
}

/// A value for each of some things that lie somewhere, read where the thing does.
#[derive(Clone)]
pub struct ByPlace<K, V> {
    values: OrdMap<K, V>,
    asked: PlacesAsked,
}

impl<K: Ord + Clone, V: Clone> Default for ByPlace<K, V> {
    fn default() -> ByPlace<K, V> {
        ByPlace {
            values: OrdMap::new(),
            asked: PlacesAsked::default(),
        }
    }
}

impl<K: Ord + Clone + Lies, V: Clone> ByPlace<K, V> {
    pub fn get(&self, thing: &K) -> Option<&V> {
        let lies = thing.lies();
        debug_assert!(self.asked.meet(lies), "{lies:?} was never asked for");
        self.values.get(thing)
    }

    pub fn put(&mut self, thing: K, value: V) {
        self.values.insert(thing, value);
    }

    pub fn take(&mut self, thing: &K) {
        self.values.remove(thing);
    }

    pub fn every(&self) -> impl Iterator<Item = (&K, &V)> {
        debug_assert!(
            self.asked.are_nobodys(),
            "every one lies in no place asked for"
        );
        self.values.iter()
    }
}

impl<K: Ord + Clone + Lies, V: Clone> FromIterator<(K, V)> for ByPlace<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(values: I) -> ByPlace<K, V> {
        ByPlace {
            values: values.into_iter().collect(),
            asked: PlacesAsked::default(),
        }
    }
}

impl<K: Ord + Clone + Lies, V: Clone + PartialEq> ReadByPlace for ByPlace<K, V> {
    fn apart(&self, was: &ByPlace<K, V>) -> Vec<Rect<Meters>> {
        let apart = was.values.diff(&self.values).map(|item| match item {
            DiffItem::Add(thing, _) | DiffItem::Remove(thing, _) => thing.lies(),
            DiffItem::Update {
                new: (thing, _), ..
            } => thing.lies(),
        });
        apart.collect()
    }

    fn held_to(&self, asked: &PlacesAsked) -> ByPlace<K, V> {
        ByPlace {
            values: self.values.clone(),
            asked: asked.clone(),
        }
    }
}

/// Something worked out of the rest of what holds it, when it is first read. The rest tells where it
/// reads otherwise, and one that is held to some places works out its own.
pub struct WorkedOut<T>(OnceLock<T>);

impl<T> WorkedOut<T> {
    pub fn by(&self, of_the_rest: impl FnOnce() -> T) -> &T {
        self.0.get_or_init(of_the_rest)
    }
}

impl<T> From<T> for WorkedOut<T> {
    fn from(of_the_rest: T) -> WorkedOut<T> {
        WorkedOut(OnceLock::from(of_the_rest))
    }
}

impl<T> Default for WorkedOut<T> {
    fn default() -> WorkedOut<T> {
        WorkedOut(OnceLock::new())
    }
}

impl<T> ReadByPlace for WorkedOut<T> {
    fn apart(&self, _: &WorkedOut<T>) -> Vec<Rect<Meters>> {
        Vec::new()
    }

    fn held_to(&self, _: &PlacesAsked) -> WorkedOut<T> {
        WorkedOut::default()
    }
}
