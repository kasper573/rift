use std::any::{Any, TypeId};
use std::collections::{BTreeSet, HashMap};
use std::ops::RangeBounds;
use std::sync::Arc;

use imbl::OrdMap;
use imbl::ordmap::DiffItem;

/// How many parts of a kind bring each value of a type, for what is told of a scene as a whole: counted
/// up as a part comes and down as it goes, so a value nothing brings any more is gone.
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
        let counts = self.sums.counts_mut::<T>();
        let count = counts.get(&value).copied().unwrap_or(0);
        let count = if self.comes { count + 1 } else { count - 1 };
        if count == 0 {
            counts.remove(&value);
        } else {
            counts.insert(value, count);
        }
    }
}

/// Each value that something of any kind brings, once and in order, by what `each` kind tells.
pub(super) fn told<T: Summed>(each: &[PartSums]) -> BTreeSet<&T> {
    each.iter()
        .flat_map(|sums| sums.counts::<T>().into_iter().flat_map(OrdMap::keys))
        .collect()
}

/// Those of [`told`] that lie in `range`, none of the others gone over.
pub(super) fn told_in<T: Summed>(
    each: &[PartSums],
    range: impl RangeBounds<T> + Clone,
) -> BTreeSet<&T> {
    let counts = each.iter().filter_map(PartSums::counts::<T>);
    counts
        .flat_map(|counts| counts.range(range.clone()).map(|(value, _)| value))
        .collect()
}

/// The values that something of any kind brought where each told `was` and nothing does `now`, and those
/// that something does now and nothing did.
pub(super) fn told_since<'a, T: Summed>(
    was: &'a [PartSums],
    now: &'a [PartSums],
) -> (Vec<&'a T>, Vec<&'a T>) {
    let (mut gone, mut new) = (BTreeSet::new(), BTreeSet::new());
    for kind in 0..was.len().max(now.len()) {
        let [was, now] = [was, now].map(|each| each.get(kind)?.counts::<T>());
        let (Some(was), Some(now)) = (was, now) else {
            gone.extend(was.into_iter().flat_map(OrdMap::keys));
            new.extend(now.into_iter().flat_map(OrdMap::keys));
            continue;
        };
        for item in was.diff(now) {
            match item {
                DiffItem::Add(value, _) => _ = new.insert(value),
                DiffItem::Remove(value, _) => _ = gone.insert(value),
                DiffItem::Update { .. } => {}
            }
        }
    }
    let by_none = |each: &[PartSums], value: &T| {
        let mut counts = each.iter().filter_map(PartSums::counts::<T>);
        !counts.any(|counts| counts.contains_key(value))
    };
    gone.retain(|value| by_none(now, value));
    new.retain(|value| by_none(was, value));
    (gone.into_iter().collect(), new.into_iter().collect())
}

impl PartSums {
    fn counts<T: Summed>(&self) -> Option<&OrdMap<T, u32>> {
        self.0.get(&TypeId::of::<T>())?.downcast_ref()
    }

    /// The counts to count on in: copied only while another scene shares them.
    fn counts_mut<T: Summed>(&mut self) -> &mut OrdMap<T, u32> {
        let counts = self.0.entry(TypeId::of::<T>());
        let counts = counts.or_insert_with(|| Arc::new(OrdMap::<T, u32>::new()));
        if Arc::get_mut(counts).is_none() {
            let shared = counts.downcast_ref::<OrdMap<T, u32>>().cloned();
            *counts = Arc::new(shared.unwrap_or_default());
        }
        let counts = Arc::get_mut(counts).and_then(|counts| counts.downcast_mut());
        counts.expect("the counts of a type are kept under it, shared with none")
    }
}
