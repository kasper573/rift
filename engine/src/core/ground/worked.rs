//! Tiles of a ground worked out over what its files say of them: what lies on the ground levels
//! it, cuts into it or lays liquid on it, and the ground as played is its files with that worked
//! in. A worked tile is worked out when it is first read, and kept in the derived store under what
//! it was worked out from, so nothing worked out is ever written to the files.

use std::any::Any;
use std::collections::HashMap;
use std::io;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use super::grid::{GroundGrid, SaidTiles};
use super::tile::{Tile, next_revision};
use super::values::Value;
use super::{TILE_PIXELS, TILE_SHIFT, TileKey};
use crate::core::content::{ContentProblem, FileVersion, StoredPart};
use crate::core::derived::{self, DerivedKey};
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::Meters;

/// What works out tiles of a ground over what its files say.
pub trait TileWorker<T: Value>: Any + Send + Sync {
    /// What the tile at `key` says, given what its file says of it: `said`, a value every
    /// spacing of the tile's level across and down, one more each way for a ground of samples,
    /// each the ground's unsaid value where the file leaves it to the level above. A value left
    /// unsaid is still made from the level above. Only the values in `window` are asked for:
    /// what it answers for any other may be anything.
    fn work_out(&self, key: TileKey, said: Vec<T>, window: &TileWindow) -> Vec<T>;

    /// Whether it says every value of a tile it works out, those the files leave unsaid too.
    fn says_all(&self) -> bool;

    /// The ground outside which it leaves every value as the files say it.
    fn reach(&self) -> Vec<Rect<Meters>>;

    /// The ground outside which it leaves the values of the tile at `key` as the files say them.
    fn reach_on(&self, _key: TileKey) -> Vec<Rect<Meters>> {
        self.reach()
    }

    /// The ground outside which it works out from the same files' values what `before` does:
    /// none where `before` is another kind of worker.
    fn apart(&self, before: &dyn Any) -> Option<Vec<Rect<Meters>>>;

    /// All it lays as it stands, laid over `files` instead: none where it can't tell what it lays
    /// apart from the files it found it by.
    fn over(&self, _files: &GroundGrid<T>) -> Option<Arc<dyn TileWorker<T>>> {
        None
    }
}

/// What tells what a tile is worked out from apart from anything else it could be worked out
/// from: the same only while the worker would work out the same values. What is told from edits
/// held in memory is told alike only while they are, so only what is told from files alone is
/// kept for another program to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkedFrom {
    hash: [u8; 32],
    kept: bool,
}

impl WorkedFrom {
    /// What `hasher` was told, of files alone while `kept`.
    pub(super) fn told(hasher: &blake3::Hasher, kept: bool) -> WorkedFrom {
        WorkedFrom {
            hash: *hasher.finalize().as_bytes(),
            kept,
        }
    }

    /// Tells `hasher` what this tells, and answers whether it is of files alone.
    pub(super) fn tell(&self, hasher: &mut blake3::Hasher) -> bool {
        hasher.update(&self.hash);
        self.kept
    }

    /// What tells it apart in every program: none while edits held in memory are among it.
    pub(super) fn kept(&self) -> Option<&[u8; 32]> {
        self.kept.then_some(&self.hash)
    }

    pub(super) fn hex(&self) -> String {
        blake3::Hash::from_bytes(self.hash).to_hex().to_string()
    }
}

/// What says a tile of a ground.
#[derive(Clone)]
pub(super) enum TileSource<T: Value> {
    /// A file of the ground's bundle.
    File(StoredPart),
    Worked(Arc<WorkedTile<T>>),
}

/// A tile worked out when it is read.
pub(super) struct WorkedTile<T: Value> {
    pub(super) ground: Arc<WorkedGround<T>>,
    pub(super) key: TileKey,
    /// What it is told apart by from the ground's files and from every tile worked out otherwise.
    pub(super) path: String,
    /// What it is worked out from, where that can be told: without, it is worked out each time it
    /// is read.
    pub(super) from: Option<WorkedFrom>,
    /// The tile as an earlier ground worked it out.
    pub(super) earlier: Mutex<Option<WorkedEarlier<T>>>,
}

/// A tile as an earlier ground worked it out, and the ground outside which it is worked out alike.
#[derive(Clone)]
pub(super) struct WorkedEarlier<T> {
    pub(super) tile: EarlierTile<T>,
    pub(super) apart: Vec<Rect<Meters>>,
}

/// Where a tile an earlier ground worked out is had from.
#[derive(Clone)]
pub(super) enum EarlierTile<T> {
    Held(Arc<Tile<T>>),
    /// The derived store, while it keeps it.
    Stored(DerivedKey),
}

/// How many stretches a tile handed on is kept apart by at the most: past it they are one, as a
/// tile nobody asks for goes on through every edit.
const MOST_APART: usize = 64;

impl<T: Value> WorkedEarlier<T> {
    /// It handed on once more, to a ground that is worked out otherwise within `more` besides.
    pub(super) fn handed_on(&self, more: impl IntoIterator<Item = Rect<Meters>>) -> Self {
        let mut apart = self.apart.clone();
        for more in more {
            join(&mut apart, more);
        }
        if apart.len() > MOST_APART {
            let one = apart.into_iter().reduce(|all, rect| all.union(&rect));
            apart = one.into_iter().collect();
        }
        WorkedEarlier {
            tile: self.tile.clone(),
            apart,
        }
    }

    /// The memory it keeps to itself.
    pub(super) fn bytes(&self) -> u64 {
        match &self.tile {
            EarlierTile::Held(tile) => tile.bytes(),
            EarlierTile::Stored(_) => 0,
        }
    }

    /// The tile as it was, to work out again what lies apart: none where nothing holds it now.
    pub(super) fn read(self) -> Option<(Tile<T>, Vec<Rect<Meters>>)> {
        let tile = match self.tile {
            EarlierTile::Held(tile) => Tile::clone(&tile),
            EarlierTile::Stored(key) => {
                let mut tile = Tile::decode(&derived::store()?.read(&key)?).ok()?;
                tile.encoded = None;
                tile
            }
        };
        Some((tile, self.apart))
    }
}

/// Adds `more` to the stretches of ground `apart`, as one with each it covers no more ground
/// beside than the two do by themselves: so stretches laid over each other are gone over once.
pub(super) fn join(apart: &mut Vec<Rect<Meters>>, mut more: Rect<Meters>) {
    let area = |rect: &Rect<Meters>| rect.size.width * rect.size.height;
    while let Some(at) =
        (apart.iter()).position(|known| area(&known.union(&more)) <= area(known) + area(&more))
    {
        more = apart.swap_remove(at).union(&more);
    }
    apart.push(more);
}

/// A ground as its files have it, and what works tiles out over what they say.
pub(super) struct WorkedGround<T: Value> {
    pub(super) files: GroundGrid<T>,
    pub(super) worker: Arc<dyn TileWorker<T>>,
    /// Where it was found to work out otherwise than others that still stand.
    apart: Mutex<Vec<FoundApart<T>>>,
}

/// Where a worked ground was found to work out otherwise than another.
struct FoundApart<T: Value> {
    than: Weak<WorkedGround<T>>,
    apart: Arc<[Rect<Meters>]>,
}

impl<T: Value> WorkedGround<T> {
    pub(super) fn new(files: GroundGrid<T>, worker: Arc<dyn TileWorker<T>>) -> WorkedGround<T> {
        WorkedGround {
            files,
            worker,
            apart: Mutex::default(),
        }
    }

    /// The tile at `key` as its worker works it out, told apart by what `said` tells the files say near
    /// it and by `from`, what the worker works it out from beside that.
    pub(super) fn tile(
        self: &Arc<Self>,
        key: TileKey,
        said: &SaidTiles,
        from: Option<WorkedFrom>,
    ) -> Arc<WorkedTile<T>> {
        let near = said.version_within(key.whole_rect());
        let from = near.zip(from).map(|(near, from)| {
            let mut hasher = blake3::Hasher::new();
            let kept = near.tell(&mut hasher);
            let kept = from.tell(&mut hasher) && kept;
            hasher.update(key.name().as_bytes());
            if T::limits(self.files.relief()).is_some() {
                self.files.relief().tell(&mut hasher);
            }
            WorkedFrom::told(&hasher, kept)
        });
        let told = match from {
            Some(from) => from.hex(),
            None => format!("unkept {}", next_revision()),
        };
        Arc::new(WorkedTile {
            ground: self.clone(),
            key,
            path: format!("worked/{}/{told}", key.name()),
            from,
            earlier: Mutex::default(),
        })
    }

    /// The ground outside which its worker makes of the same files' values what `before`'s does.
    pub(super) fn apart(&self, before: &Arc<WorkedGround<T>>) -> Arc<[Rect<Meters>]> {
        if let Some(known) = self.apart_known(before) {
            return known;
        }
        let apart = (self.worker.apart(&*before.worker as &dyn Any)).unwrap_or_else(|| {
            let mut both = self.worker.reach();
            both.extend(before.worker.reach());
            both
        });
        let apart: Arc<[Rect<Meters>]> = apart.into();
        let mut known = self.apart.lock().unwrap_or_else(PoisonError::into_inner);
        known.retain(|found| found.than.strong_count() > 0);
        known.push(FoundApart {
            than: Arc::downgrade(before),
            apart: apart.clone(),
        });
        apart
    }

    /// What [`WorkedGround::apart`] answers, where it was asked before.
    pub(super) fn apart_known(&self, before: &Arc<WorkedGround<T>>) -> Option<Arc<[Rect<Meters>]>> {
        let known = self.apart.lock().unwrap_or_else(PoisonError::into_inner);
        (known.iter())
            .find(|found| std::ptr::eq(found.than.as_ptr(), Arc::as_ptr(before)))
            .map(|found| found.apart.clone())
    }
}

/// How many times the places two windows take in the one round them may, to stand for both: each
/// window told of costs whoever goes over what stands there about as much as a wider one does.
const ROOM_TOLD: usize = 2;

/// The columns and rows of a tile's values that are asked for.
#[derive(Clone, PartialEq)]
pub struct TileWindow {
    pub(super) columns: Range<u32>,
    pub(super) rows: Range<u32>,
}

impl TileWindow {
    pub(super) fn whole<T: Value>() -> TileWindow {
        TileWindow {
            columns: 0..Tile::<T>::SIDE,
            rows: 0..Tile::<T>::SIDE,
        }
    }

    /// The values of the tile at `key` that lie on any of `rects`: none where none does.
    pub(super) fn over<T: Value>(key: TileKey, rects: &[Rect<Meters>]) -> Option<TileWindow> {
        TileWindow::under::<T>(key, rects).reduce(|a, b| a.with(&b))
    }

    pub(super) fn of_one((column, row): (u32, u32)) -> TileWindow {
        TileWindow {
            columns: column..column + 1,
            rows: row..row + 1,
        }
    }

    pub(super) fn count(&self) -> usize {
        self.columns.len() * self.rows.len()
    }

    /// Its places, row by row.
    pub(super) fn all(&self) -> impl Iterator<Item = (u32, u32)> + use<> {
        let columns = self.columns.clone();
        (self.rows.clone()).flat_map(move |row| columns.clone().map(move |column| (column, row)))
    }

    /// It in windows of `side` places each way at the most.
    pub(super) fn cells(&self, side: u32) -> impl Iterator<Item = TileWindow> + use<> {
        let along = move |within: Range<u32>| {
            let end = within.end;
            (within.step_by(side as usize)).map(move |first| first..(first + side).min(end))
        };
        let columns = self.columns.clone();
        along(self.rows.clone()).flat_map(move |rows| {
            along(columns.clone()).map(move |columns| TileWindow {
                columns,
                rows: rows.clone(),
            })
        })
    }

    /// The window round it and `other`.
    pub(super) fn with(&self, other: &TileWindow) -> TileWindow {
        let round = |a: &Range<u32>, b: &Range<u32>| a.start.min(b.start)..a.end.max(b.end);
        TileWindow {
            columns: round(&self.columns, &other.columns),
            rows: round(&self.rows, &other.rows),
        }
    }

    /// `windows` with those that lie together made one: they touch, and the one takes in at most
    /// [`ROOM_TOLD`] times the places they do.
    pub(super) fn joined(windows: impl IntoIterator<Item = TileWindow>) -> Vec<TileWindow> {
        TileWindow::joined_where(windows, |one, both| one <= ROOM_TOLD * both)
    }

    /// `windows` with those that touch made one where `stands` holds of how many places the one
    /// takes in and how many the two do.
    fn joined_where(
        windows: impl IntoIterator<Item = TileWindow>,
        stands: impl Fn(usize, usize) -> bool,
    ) -> Vec<TileWindow> {
        let mut joined: Vec<TileWindow> = Vec::new();
        for mut more in windows {
            while let Some(beside) =
                (joined.iter()).position(|known| known.lies_with(&more, &stands))
            {
                more = joined.swap_remove(beside).with(&more);
            }
            joined.push(more);
        }
        joined
    }

    fn lies_with(&self, other: &TileWindow, stands: impl Fn(usize, usize) -> bool) -> bool {
        let touch = |a: &Range<u32>, b: &Range<u32>| a.start <= b.end && b.start <= a.end;
        touch(&self.columns, &other.columns)
            && touch(&self.rows, &other.rows)
            && stands(self.with(other).count(), self.count() + other.count())
    }

    /// The ground under its values of the tile at `key`.
    pub(super) fn ground(&self, key: TileKey) -> Rect<Meters> {
        let spacing = TileKey::spacing(key.level).0;
        let tile = key.whole_rect();
        let along = |values: &Range<u32>| f64::from(values.len() as u32) * spacing;
        Rect::new(
            Pos::new(
                tile.min_x() + f64::from(self.columns.start) * spacing,
                tile.min_y() + f64::from(self.rows.start) * spacing,
            ),
            Size::new(along(&self.columns), along(&self.rows)),
        )
    }

    /// Windows round the values of the tile at `key` that lie on `rects`, those laid over each
    /// other made one: so to go over each window goes over few values twice.
    pub(super) fn each<T: Value>(key: TileKey, rects: &[Rect<Meters>]) -> Vec<TileWindow> {
        let windows = TileWindow::under::<T>(key, rects);
        TileWindow::joined_where(windows, |one, both| one <= both)
    }

    /// The values of the tile at `key` that lie on each of `rects` that any does.
    fn under<T: Value>(
        key: TileKey,
        rects: &[Rect<Meters>],
    ) -> impl Iterator<Item = TileWindow> + '_ {
        let spacing = TileKey::spacing(key.level).0;
        let tile = key.whole_rect();
        let span = move |low: f64, high: f64, origin: f64| {
            let first = ((low - origin) / spacing).floor().max(0.0) as u32;
            let last = ((high - origin) / spacing).ceil().max(-1.0) + 1.0;
            first..(last as u32).min(Tile::<T>::SIDE)
        };
        (rects.iter())
            .map(move |rect| TileWindow {
                columns: span(rect.min_x(), rect.max_x(), tile.min_x()),
                rows: span(rect.min_y(), rect.max_y(), tile.min_y()),
            })
            .filter(|window| !window.columns.is_empty() && !window.rows.is_empty())
    }

    /// Those of its samples of the tile at `over` that lie on the tile at `under`, a finer one:
    /// none where none does.
    pub(super) fn on_finer(&self, over: TileKey, under: TileKey) -> Option<TileWindow> {
        let up = over.level - under.level;
        let on = |asked: &Range<u32>, over: u32, under: u32| {
            let start = |tile: u32| u64::from(tile) << TILE_SHIFT;
            let (over, under) = (start(over), start(under));
            let first = under.div_ceil(1 << up).saturating_sub(over) as u32;
            let last = ((under + u64::from(TILE_PIXELS)) >> up).checked_sub(over);
            let end = last.map_or(0, |last| last as u32 + 1);
            asked.start.max(first)..asked.end.min(end)
        };
        let on = TileWindow {
            columns: on(&self.columns, over.column, under.column),
            rows: on(&self.rows, over.row, under.row),
        };
        (!on.columns.is_empty() && !on.rows.is_empty()).then_some(on)
    }

    /// Lays `said`, one for each place of `part` row by row, over `values`, one for each of its
    /// own, of which `part` is some: what `said` leaves unsaid stays as it is.
    pub(super) fn lay<T: Value>(&self, values: &mut [T], part: &TileWindow, said: Vec<T>) {
        for (column, row, said) in part.values(said) {
            if said != T::UNSAID {
                let (x, y) = (column - self.columns.start, row - self.rows.start);
                values[y as usize * self.columns.len() + x as usize] = said;
            }
        }
    }

    /// The part of it that holds every place `holds` answers for: none where it holds none.
    pub(super) fn around(&self, holds: impl Fn(u32, u32) -> bool) -> Option<TileWindow> {
        let mut around: Option<TileWindow> = None;
        for row in self.rows.clone() {
            let Some(first) = self.columns.clone().find(|&column| holds(column, row)) else {
                continue;
            };
            let last = (self.columns.clone().rev()).find(|&column| holds(column, row));
            let columns = first..last.unwrap_or(first) + 1;
            around = Some(match around {
                Some(around) => TileWindow {
                    columns: around.columns.start.min(columns.start)
                        ..around.columns.end.max(columns.end),
                    rows: around.rows.start..row + 1,
                },
                None => TileWindow {
                    columns,
                    rows: row..row + 1,
                },
            });
        }
        around
    }

    /// `values`, one for each of its places row by row, each at its column and row.
    pub(super) fn values<T>(&self, values: Vec<T>) -> impl Iterator<Item = (u32, u32, T)> + '_
    where
        T: 'static,
    {
        (self.rows.clone())
            .flat_map(move |row| self.columns.clone().map(move |column| (column, row)))
            .zip(values)
            .map(|((column, row), value)| (column, row, value))
    }

    /// The places of its values among all of a tile `side` each way.
    pub(super) fn places(&self, side: u32) -> impl Iterator<Item = usize> + '_ {
        (self.rows.clone())
            .flat_map(move |row| self.columns.clone().map(move |column| row * side + column))
            .map(|at| at as usize)
    }
}

/// What tells one of the pieces a worker lays, in order, apart from any other.
pub(super) type PieceTold = [u8; 32];

/// How two lists of pieces, each laid over those before it, stand to each other.
pub(super) struct PiecesApart {
    /// The places in the first and in the second of the pieces that may lay otherwise.
    pub(super) apart: [Vec<usize>; 2],
    /// The places of each piece laid alike in both.
    pub(super) alike: Vec<[usize; 2]>,
}

impl PiecesApart {
    pub(super) fn between(now: &[PieceTold], was: &[PieceTold]) -> PiecesApart {
        let mut places: HashMap<&PieceTold, Vec<usize>> = HashMap::new();
        for (place, told) in was.iter().enumerate().rev() {
            places.entry(told).or_default().push(place);
        }
        let mut alike: Vec<[usize; 2]> = (now.iter().enumerate())
            .filter_map(|(place, told)| Some([place, places.get_mut(told)?.pop()?]))
            .collect();
        // Pieces that changed places may lie over each other the other way round.
        let mut ordered: Vec<usize> = alike.iter().map(|&[_, was]| was).collect();
        ordered.sort_unstable();
        let mut in_place = ordered.iter();
        alike.retain(|[_, was]| in_place.next() == Some(was));
        let left = |count: usize, side: usize| {
            let mut kept = vec![false; count];
            for places in &alike {
                kept[places[side]] = true;
            }
            (0..count).filter(|&place| !kept[place]).collect()
        };
        PiecesApart {
            apart: [left(now.len(), 0), left(was.len(), 1)],
            alike,
        }
    }
}

/// Alike only where the two are the very same source: whether two others hold the same is for their
/// versions to tell.
impl<T: Value> PartialEq for TileSource<T> {
    fn eq(&self, other: &TileSource<T>) -> bool {
        match (self, other) {
            (TileSource::File(mine), TileSource::File(theirs)) => mine.is(theirs),
            (TileSource::Worked(mine), TileSource::Worked(theirs)) => Arc::ptr_eq(mine, theirs),
            _ => false,
        }
    }
}

impl<T: Value> TileSource<T> {
    pub(super) fn path(&self) -> &str {
        match self {
            TileSource::File(part) => part.path(),
            TileSource::Worked(tile) => &tile.path,
        }
    }

    pub(super) fn version(&self) -> Option<FileVersion> {
        match self {
            TileSource::File(part) => part.version(),
            TileSource::Worked(tile) => tile.from.map(|from| FileVersion(from.hex())),
        }
    }

    /// Whether its version tells it apart only while what the program holds in memory stays as
    /// it is.
    pub(super) fn held_in_memory(&self) -> bool {
        match self {
            TileSource::File(part) => part.held_in_memory(),
            TileSource::Worked(tile) => tile.from.is_some_and(|from| from.kept().is_none()),
        }
    }

    pub(super) fn tile(&self) -> Result<Tile<T>, ContentProblem> {
        match self {
            TileSource::File(part) => Tile::decode(&part.read().map_err(unreadable)?),
            TileSource::Worked(tile) => tile.read(),
        }
    }

    /// The tile as a PNG, as its file holds it where it has one.
    pub(super) fn png(&self) -> Result<Vec<u8>, ContentProblem> {
        match self {
            TileSource::File(part) => part.read().map_err(unreadable),
            TileSource::Worked(tile) => Ok(tile.read()?.kept_png()),
        }
    }
}

impl<T: Value> WorkedTile<T> {
    /// The tile, kept for as long as this is where no store may keep it.
    fn read(&self) -> Result<Tile<T>, ContentProblem> {
        let tile = self.work_out()?;
        if self.from.is_some_and(|from| from.kept().is_none()) {
            *(self.earlier.lock()).unwrap_or_else(PoisonError::into_inner) = Some(WorkedEarlier {
                tile: EarlierTile::Held(Arc::new(tile.clone())),
                apart: Vec::new(),
            });
        }
        Ok(tile)
    }

    fn work_out(&self) -> Result<Tile<T>, ContentProblem> {
        let earlier = (self.earlier.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some((tile, apart)) = earlier.and_then(WorkedEarlier::read) {
            return self.worked_again(tile, &apart);
        }
        let kept = derived::store().zip(self.kept_as());
        if let Some((store, key)) = &kept
            && let Some(bytes) = store.read(key)
            && let Ok(tile) = Tile::decode(&bytes)
        {
            let whole = TileWindow::whole::<T>();
            (self.ground.files).note_worked(self.key, &whole, |x, y| tile.at(x, y));
            return Ok(tile);
        }
        let WorkedGround { files, worker, .. } = &*self.ground;
        let said = files.said_of(self.key)?;
        let tile = Tile::of(worker.work_out(self.key, said, &TileWindow::whole::<T>()));
        files.note_worked(self.key, &TileWindow::whole::<T>(), |x, y| tile.at(x, y));
        if let Some((store, key)) = kept {
            let tile = tile.clone();
            store.write_behind(key, move || tile.kept_png());
        }
        Ok(tile)
    }

    /// What the derived store keeps it as, while it is worked out from files alone.
    pub(super) fn kept_as(&self) -> Option<DerivedKey> {
        let from = self.from.as_ref()?.kept()?;
        Some(DerivedKey::of(
            "worked ground tile",
            [std::any::type_name::<T>().as_bytes(), from.as_slice()],
        ))
    }

    fn worked_again(
        &self,
        mut tile: Tile<T>,
        apart: &[Rect<Meters>],
    ) -> Result<Tile<T>, ContentProblem> {
        let WorkedGround { files, worker, .. } = &*self.ground;
        for window in TileWindow::joined(TileWindow::each::<T>(self.key, apart)) {
            let now = worker.work_out(self.key, files.said_of(self.key)?, &window);
            files.note_worked(self.key, &window, |column, row| {
                now[(row * Tile::<T>::SIDE + column) as usize]
            });
            tile.set_many((window.rows.clone()).flat_map(|row| {
                let now = &now;
                (window.columns.clone()).map(move |column| {
                    (column, row, now[(row * Tile::<T>::SIDE + column) as usize])
                })
            }));
        }
        Ok(tile)
    }
}

fn unreadable(error: io::Error) -> ContentProblem {
    ContentProblem::new("unreadable file", error.to_string(), "a readable file")
}
