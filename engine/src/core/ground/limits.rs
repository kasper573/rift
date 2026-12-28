use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use super::Relief;
use super::values::Value;
use super::worked::TileWindow;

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

    fn takes(&self, (lowest, highest): &(T, T)) -> bool {
        self.low.is_some_and(|low| *lowest <= low) || self.high.is_some_and(|high| *highest >= high)
    }
}

/// The side of the squares of a level's values that [`MadeHeights`] keeps the extremes of, and of
/// the cells of one it tells them apart by.
const PATCH: u32 = 128;
const CELL: u32 = 32;
const CELLS: usize = (PATCH / CELL) as usize;

/// A square of [`PATCH`] values each way of a level.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct LevelPatch {
    pub(super) level: u8,
    column: u32,
    row: u32,
}

impl LevelPatch {
    /// Its first value among its level's.
    pub(super) fn first(&self) -> (u32, u32) {
        (self.column * PATCH, self.row * PATCH)
    }
}

/// Where a patch holds what comes out otherwise by the limits.
#[derive(Clone)]
pub(super) struct Beyond {
    pub(super) patch: LevelPatch,
    /// The values of the patch it lies among.
    pub(super) window: TileWindow,
    /// Whether any of the patch was worked out rather than made of the level above, so that the
    /// levels over it may say it.
    pub(super) worked: bool,
}

/// How a patch's values came to be.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Came {
    Made,
    Worked,
}

/// The lowest and the highest of a patch's values, cell by cell: none of a cell nothing was
/// noted in.
#[derive(Clone)]
struct PatchHeights<T> {
    cells: [[Option<(T, T)>; CELLS]; CELLS],
    worked: bool,
}

impl<T: Value> PatchHeights<T> {
    fn unnoted(came: Came) -> PatchHeights<T> {
        PatchHeights {
            cells: [[None; CELLS]; CELLS],
            worked: came == Came::Worked,
        }
    }

    fn widen(&mut self, more: &PatchHeights<T>) {
        self.worked |= more.worked;
        for (cell, more) in (self.cells.iter_mut().flatten()).zip(more.cells.iter().flatten()) {
            *cell = match (*cell, *more) {
                (Some(known), Some(more)) => Some((known.0.min(more.0), known.1.max(more.1))),
                (known, more) => known.or(more),
            };
        }
    }

    fn beyond(&self, patch: LevelPatch, relieved: &Relieved<T>) -> Option<Beyond> {
        let within = |at: usize| at as u32 * CELL..(at as u32 + 1) * CELL;
        let window = (self.cells.iter().enumerate())
            .flat_map(|(row, cells)| {
                let beyond = move |(_, cell): &(usize, &Option<(T, T)>)| {
                    cell.as_ref().is_some_and(|heights| relieved.takes(heights))
                };
                (cells.iter().enumerate())
                    .filter(beyond)
                    .map(move |(column, _)| TileWindow {
                        columns: within(column),
                        rows: within(row),
                    })
            })
            .reduce(|all, cell| all.with(&cell))?;
        Some(Beyond {
            patch,
            window,
            worked: self.worked,
        })
    }
}

/// The lowest and the highest of what a ground has made or worked out, square by square: which of
/// it other limits would have come out otherwise, told without making any of it again. It outlasts
/// the values themselves, as what was made of them does. Grounds that go on from each other share
/// it, since they hold each other's values, so it may tell of heights that no longer stand.
pub(super) struct MadeHeights<T>(Arc<Shared<T>>);

struct Shared<T>(Mutex<Noted<T>>);

enum Noted<T> {
    Here(Heights<T>),
    /// All of it, with what is noted from now on, by every ground that shares it.
    With(Arc<Shared<T>>),
}

struct Heights<T> {
    patches: HashMap<LevelPatch, PatchHeights<T>>,
    watches: Vec<Weak<Watch<T>>>,
}

/// What was made of heights that come out otherwise within other limits, since it was asked for.
struct Watch<T> {
    relieved: Relieved<T>,
    /// How many times `found` came to tell more.
    grown: AtomicUsize,
    found: Mutex<HashMap<LevelPatch, Beyond>>,
}

impl<T: Value> Watch<T> {
    fn tell(&self, made: &HashMap<LevelPatch, PatchHeights<T>>) {
        let mut beyond = (made.iter())
            .filter_map(|(&patch, heights)| heights.beyond(patch, &self.relieved))
            .peekable();
        if beyond.peek().is_none() {
            return;
        }
        let mut found = lock(&self.found);
        let mut more = false;
        for beyond in beyond {
            let Some(known) = found.get_mut(&beyond.patch) else {
                found.insert(beyond.patch, beyond);
                more = true;
                continue;
            };
            let window = known.window.with(&beyond.window);
            let worked = known.worked || beyond.worked;
            more |= window != known.window || worked != known.worked;
            (known.window, known.worked) = (window, worked);
        }
        if more {
            self.grown.fetch_add(1, Ordering::Release);
        }
    }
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
        MadeHeights(Arc::new(Shared(Mutex::new(Noted::Here(Heights {
            patches: HashMap::new(),
            watches: Vec::new(),
        })))))
    }
}

/// Does `act` on the heights noted in `shared`, wherever they are by now.
fn on_noted<T, R>(shared: &Arc<Shared<T>>, act: impl FnOnce(&mut Heights<T>) -> R) -> R {
    let mut at = shared.clone();
    loop {
        let with = match &mut *lock(&at.0) {
            Noted::Here(heights) => return act(heights),
            Noted::With(with) => with.clone(),
        };
        at = with;
    }
}

/// Where the heights noted in `shared` are by now.
fn noted_at<T>(shared: &Arc<Shared<T>>) -> Arc<Shared<T>> {
    let mut at = shared.clone();
    loop {
        let with = match &*lock(&at.0) {
            Noted::Here(_) => None,
            Noted::With(with) => Some(with.clone()),
        };
        match with {
            Some(with) => at = with,
            None => return at,
        }
    }
}

impl<T: Value> MadeHeights<T> {
    /// Notes `values` of `level`, row by row from `first`, `columns` a row, as they `came` to be,
    /// before anybody is handed them.
    pub(super) fn note(
        &self,
        level: u8,
        first: (u32, u32),
        columns: u32,
        values: &[T],
        came: Came,
    ) {
        let mut made: HashMap<LevelPatch, PatchHeights<T>> = HashMap::new();
        for (row, values) in (first.1..).zip(values.chunks_exact(columns as usize)) {
            let mut column = first.0;
            let mut values = values;
            while !values.is_empty() {
                let count = ((CELL - column % CELL) as usize).min(values.len());
                let (here, rest) = values.split_at(count);
                let extremes = (here.iter().filter(|value| **value != T::UNSAID)).fold(
                    None,
                    |known: Option<(T, T)>, &value| {
                        let (low, high) = known.unwrap_or((value, value));
                        Some((low.min(value), high.max(value)))
                    },
                );
                if let Some((low, high)) = extremes {
                    let patch = LevelPatch {
                        level,
                        column: column / PATCH,
                        row: row / PATCH,
                    };
                    let heights =
                        (made.entry(patch)).or_insert_with(|| PatchHeights::unnoted(came));
                    let along = |at: u32| (at % PATCH / CELL) as usize;
                    let cell = &mut heights.cells[along(row)][along(column)];
                    let known = cell.unwrap_or((low, high));
                    *cell = Some((known.0.min(low), known.1.max(high)));
                }
                column += count as u32;
                values = rest;
            }
        }
        // At once with telling it, so those who begin to watch miss nothing between.
        on_noted(&self.0, |noted| {
            for (&patch, heights) in &made {
                widen(&mut noted.patches, patch, heights);
            }
            for watch in noted.watches.iter().filter_map(Weak::upgrade) {
                watch.tell(&made);
            }
        });
    }

    /// What comes out otherwise by `relieved`, and what tells of that noted from now on.
    pub(super) fn watched(&self, relieved: &Relieved<T>) -> (Vec<Beyond>, Watching<T>) {
        if !relieved.any() {
            return (Vec::new(), Watching::default());
        }
        let watch = Arc::new(Watch {
            relieved: *relieved,
            grown: AtomicUsize::new(0),
            found: Mutex::default(),
        });
        let beyond = on_noted(&self.0, |noted| {
            noted.watches.retain(|watch| watch.strong_count() > 0);
            noted.watches.push(Arc::downgrade(&watch));
            (noted.patches.iter())
                .filter_map(|(&patch, heights)| heights.beyond(patch, relieved))
                .collect()
        });
        (beyond, Watching(Some(watch)))
    }

    /// Goes on from `was`, whose values its ground takes over: what either noted, and notes from
    /// now on, is told to those who watch the other too.
    pub(super) fn go_on_from(&self, was: &MadeHeights<T>) {
        loop {
            let (from, into) = (noted_at(&self.0), noted_at(&was.0));
            if Arc::ptr_eq(&from, &into) {
                return;
            }
            // In one order whichever goes on from the other, so two that do at once never wait on
            // each other.
            let (mut own, mut others);
            if Arc::as_ptr(&from) < Arc::as_ptr(&into) {
                own = lock(&from.0);
                others = lock(&into.0);
            } else {
                others = lock(&into.0);
                own = lock(&from.0);
            }
            // Either may have gone on from another since it was looked for.
            let (Noted::Here(mine), Noted::Here(theirs)) = (&mut *own, &mut *others) else {
                continue;
            };
            for watch in mine.watches.iter().filter_map(Weak::upgrade) {
                watch.tell(&theirs.patches);
            }
            for watch in theirs.watches.iter().filter_map(Weak::upgrade) {
                watch.tell(&mine.patches);
            }
            for (&patch, heights) in &mine.patches {
                widen(&mut theirs.patches, patch, heights);
            }
            theirs.watches.append(&mut mine.watches);
            drop(others);
            *own = Noted::With(into);
            return;
        }
    }
}

impl<T> Watching<T> {
    /// How many times it came to tell more: what it tells is the same while this is.
    pub(super) fn grown(&self) -> usize {
        (self.0.as_ref()).map_or(0, |watch| watch.grown.load(Ordering::Acquire))
    }

    pub(super) fn found(&self) -> Vec<Beyond> {
        (self.0.as_ref()).map_or_else(Vec::new, |watch| {
            lock(&watch.found).values().cloned().collect()
        })
    }
}

fn widen<T: Value>(
    patches: &mut HashMap<LevelPatch, PatchHeights<T>>,
    patch: LevelPatch,
    more: &PatchHeights<T>,
) {
    (patches.entry(patch))
        .and_modify(|known| known.widen(more))
        .or_insert_with(|| more.clone());
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
