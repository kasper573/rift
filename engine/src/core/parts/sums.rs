use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::Arc;

use imbl::OrdMap;
use imbl::ordmap::DiffItem;

/// How many parts bring each value of a type, for what is told of a scene as a whole: counted up as
/// a part comes and down as it goes, so a value nothing brings any more is gone.
#[derive(Clone, Default)]
pub struct PartSums(HashMap<TypeId, Arc<dyn Any + Send + Sync>>);

/// Where a part tells what it brings to the [`PartSums`].
pub struct PartTally<'a> {
    pub(super) sums: &'a mut PartSums,
    pub(super) comes: bool,
}

pub trait Summed: Ord + Clone + Send + Sync + 'static {}

impl<T: Ord + Clone + Send + Sync + 'static> Summed for T {}

impl PartTally<'_> {
    pub fn add<T: Summed>(&mut self, value: T) {
        let mut counts = self.sums.counts::<T>().cloned().unwrap_or_default();
        let count = counts.get(&value).copied().unwrap_or(0);
        let count = if self.comes { count + 1 } else { count - 1 };
        if count == 0 {
            counts.remove(&value);
        } else {
            counts.insert(value, count);
        }
        self.sums.0.insert(TypeId::of::<T>(), Arc::new(counts));
    }
}

impl PartSums {
    pub(super) fn each<T: Summed>(&self) -> impl Iterator<Item = &T> {
        self.counts::<T>().into_iter().flat_map(OrdMap::keys)
    }

    /// The values that were brought by something among `was` and are by nothing now, and those that
    /// are now and weren't.
    pub(super) fn since<'a, T: Summed>(
        &'a self,
        was: Option<&'a PartSums>,
    ) -> (Vec<&'a T>, Vec<&'a T>) {
        let was = was.and_then(PartSums::counts::<T>);
        let (Some(was), Some(now)) = (was, self.counts::<T>()) else {
            let gone = was.into_iter().flat_map(OrdMap::keys).collect();
            return (gone, self.each().collect());
        };
        let (mut gone, mut new) = (Vec::new(), Vec::new());
        for item in was.diff(now) {
            match item {
                DiffItem::Add(value, _) => new.push(value),
                DiffItem::Remove(value, _) => gone.push(value),
                DiffItem::Update { .. } => {}
            }
        }
        (gone, new)
    }

    fn counts<T: Summed>(&self) -> Option<&OrdMap<T, u32>> {
        self.0.get(&TypeId::of::<T>())?.downcast_ref()
    }
}
