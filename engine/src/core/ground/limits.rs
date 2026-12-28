use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, Weak};

use super::Relief;
use super::values::Value;

/// Which heights come out otherwise in ground held within other limits: those as low as the
/// higher of the two lowest, and those as high as the lower of the two highest, none on a side
/// whose limit stays.
#[derive(Clone, Copy)]
pub(super) struct Relieved<T> {
    low: Option<T>,
    high: Option<T>,
}

impl<T: Value> Relieved<T> {
    /// Between ground held within `now` and within `was`: none where the two are made otherwise
    /// for more than their limits.
    pub(super) fn between(now: Relief, was: Relief) -> Option<Relieved<T>> {
        let (Some(limits), Some(before)) = (T::limits(now), T::limits(was)) else {
            return Some(Relieved {
                low: None,
                high: None,
            });
        };
        ((now.detail, now.roughness) == (was.detail, was.roughness)).then(|| Relieved {
            low: (limits[0] != before[0]).then(|| limits[0].max(before[0])),
            high: (limits[1] != before[1]).then(|| limits[1].min(before[1])),
        })
    }

    pub(super) fn any(&self) -> bool {
        self.low.is_some() || self.high.is_some()
    }

    pub(super) fn takes(&self, value: T) -> bool {
        self.takes_any((value, value))
    }

    fn takes_any(&self, (lowest, highest): (T, T)) -> bool {
        self.low.is_some_and(|low| lowest <= low) || self.high.is_some_and(|high| highest >= high)
    }
}

/// The side of the squares of a level's values that [`MadeHeights`] keeps the extremes of.
const PATCH: u32 = 128;

/// A square of [`PATCH`] values each way of a level.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct LevelPatch {
    pub(super) level: u8,
    column: u32,
    row: u32,
}

impl LevelPatch {
    pub(super) const SIDE: u32 = PATCH;

    /// Its first value among its level's.
    pub(super) fn first(&self) -> (u32, u32) {
        (self.column * PATCH, self.row * PATCH)
    }
}

/// The lowest and the highest of what a ground has made or worked out, square by square: which of
/// it other limits would have come out otherwise. It outlasts the values themselves, as what was
/// made of them does. Grounds that go on from each other share it, since they hold each other's
/// values, so it may tell of heights that no longer stand.
pub(super) struct MadeHeights<T>(RwLock<Arc<Shared<T>>>);

struct Shared<T> {
    patches: Mutex<HashMap<LevelPatch, (T, T)>>,
    watches: Mutex<Vec<Weak<Watch<T>>>>,
}

/// What was made of heights that come out otherwise within other limits, since it was asked for.
struct Watch<T> {
    relieved: Relieved<T>,
    any: AtomicBool,
    found: Mutex<Vec<LevelPatch>>,
}

/// What [`MadeHeights::watched`] keeps watch by.
pub(super) struct Watching<T>(Option<Arc<Watch<T>>>);

impl<T> Clone for Watching<T> {
    fn clone(&self) -> Watching<T> {
        Watching(self.0.clone())
    }
}

impl<T> Default for Watching<T> {
    fn default() -> Watching<T> {
        Watching(None)
    }
}

impl<T> Default for MadeHeights<T> {
    fn default() -> MadeHeights<T> {
        MadeHeights(RwLock::new(Arc::new(Shared {
            patches: Mutex::default(),
            watches: Mutex::default(),
        })))
    }
}

impl<T: Value> MadeHeights<T> {
    /// Notes `values` of `level`, row by row from `first`, `columns` a row, before anybody is
    /// handed them.
    pub(super) fn note(&self, level: u8, first: (u32, u32), columns: u32, values: &[T]) {
        let mut made: HashMap<LevelPatch, (T, T)> = HashMap::new();
        for (row, values) in (first.1..).zip(values.chunks_exact(columns as usize)) {
            let mut column = first.0;
            let mut values = values;
            while !values.is_empty() {
                let count = ((PATCH - column % PATCH) as usize).min(values.len());
                let (here, rest) = values.split_at(count);
                let extremes = (here.iter().filter(|value| **value != T::UNSAID)).fold(
                    None,
                    |known: Option<(T, T)>, &value| {
                        let (low, high) = known.unwrap_or((value, value));
                        Some((low.min(value), high.max(value)))
                    },
                );
                let patch = LevelPatch {
                    level,
                    column: column / PATCH,
                    row: row / PATCH,
                };
                if let Some(extremes) = extremes {
                    widen(&mut made, patch, extremes);
                }
                column += count as u32;
                values = rest;
            }
        }
        // Held while it is noted, so it is noted in what other grounds go on from.
        let shared = self.0.read().unwrap_or_else(PoisonError::into_inner);
        let mut patches = lock(&shared.patches);
        for (&patch, &extremes) in &made {
            widen(&mut patches, patch, extremes);
        }
        // Under the same lock as those who begin to watch, who miss nothing between.
        for watch in lock(&shared.watches).iter().filter_map(Weak::upgrade) {
            let found = made
                .iter()
                .filter(|(_, made)| watch.relieved.takes_any(**made));
            let found: Vec<LevelPatch> = found.map(|(&patch, _)| patch).collect();
            if !found.is_empty() {
                lock(&watch.found).extend(found);
                watch.any.store(true, Ordering::Release);
            }
        }
    }

    /// The squares holding what comes out otherwise by `relieved`, and what tells of those noted
    /// from now on.
    pub(super) fn watched(&self, relieved: &Relieved<T>) -> (Vec<LevelPatch>, Watching<T>) {
        if !relieved.any() {
            return (Vec::new(), Watching::default());
        }
        let shared = self.0.read().unwrap_or_else(PoisonError::into_inner);
        let patches = lock(&shared.patches);
        let found = (patches.iter())
            .filter(|(_, extremes)| relieved.takes_any(**extremes))
            .map(|(&patch, _)| patch)
            .collect();
        let watch = Arc::new(Watch {
            relieved: *relieved,
            any: AtomicBool::new(false),
            found: Mutex::default(),
        });
        let mut watches = lock(&shared.watches);
        watches.retain(|watch| watch.strong_count() > 0);
        watches.push(Arc::downgrade(&watch));
        drop(patches);
        (found, Watching(Some(watch)))
    }

    /// Goes on from `was`, whose values its ground takes over.
    pub(super) fn go_on_from(&self, was: &MadeHeights<T>) {
        let was = (was.0.read().unwrap_or_else(PoisonError::into_inner)).clone();
        let mut now = self.0.write().unwrap_or_else(PoisonError::into_inner);
        if Arc::ptr_eq(&now, &was) {
            return;
        }
        let own = std::mem::take(&mut *lock(&now.patches));
        let mut patches = lock(&was.patches);
        for (patch, extremes) in own {
            widen(&mut patches, patch, extremes);
        }
        drop(patches);
        *now = was;
    }
}

impl<T> Watching<T> {
    pub(super) fn found(&self) -> Vec<LevelPatch> {
        match &self.0 {
            Some(watch) if watch.any.load(Ordering::Acquire) => lock(&watch.found).clone(),
            _ => Vec::new(),
        }
    }
}

fn widen<T: Value>(
    patches: &mut HashMap<LevelPatch, (T, T)>,
    patch: LevelPatch,
    (low, high): (T, T),
) {
    (patches.entry(patch))
        .and_modify(|known| *known = (known.0.min(low), known.1.max(high)))
        .or_insert((low, high));
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
