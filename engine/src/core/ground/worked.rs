//! Tiles of a ground worked out over what its files say of them: what lies on the ground levels
//! it, cuts into it or lays liquid on it, and the ground as played is its files with that worked
//! in. A worked tile is worked out when it is first read, and kept in the derived store under what
//! it was worked out from, so nothing worked out is ever written to the files.

use std::any::Any;
use std::collections::HashMap;
use std::io;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use super::TileKey;
use super::grid::GroundGrid;
use super::tile::Tile;
use super::values::Value;
use crate::core::content::{ContentProblem, FileVersion, StoredPart};
use crate::core::derived::{self, DerivedKey};
use crate::core::math::Rect;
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

    /// The ground outside which it works out from the same files' values what `before` does:
    /// none where `before` is another kind of worker.
    fn apart(&self, before: &dyn Any) -> Option<Vec<Rect<Meters>>>;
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
    /// The tile as an earlier ground worked it out, until it is read.
    pub(super) earlier: Mutex<Option<WorkedEarlier<T>>>,
}

/// A tile as an earlier ground worked it out, and the ground outside which it is worked out alike.
pub(super) struct WorkedEarlier<T> {
    pub(super) tile: Arc<Tile<T>>,
    pub(super) apart: Vec<Rect<Meters>>,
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

/// The columns and rows of a tile's values that are asked for.
pub struct TileWindow {
    pub(super) columns: Range<u32>,
    pub(super) rows: Range<u32>,
}

impl TileWindow {
    fn whole<T: Value>() -> TileWindow {
        TileWindow {
            columns: 0..Tile::<T>::SIDE,
            rows: 0..Tile::<T>::SIDE,
        }
    }

    /// The values of the tile at `key` that lie on any of `rects`: none where none does.
    fn over<T: Value>(key: TileKey, rects: &[Rect<Meters>]) -> Option<TileWindow> {
        let spacing = TileKey::spacing(key.level).0;
        let tile = key.whole_rect();
        let span = |low: f64, high: f64, origin: f64| {
            let first = ((low - origin) / spacing).floor().max(0.0) as u32;
            let last = ((high - origin) / spacing).ceil().max(-1.0) + 1.0;
            first..(last as u32).min(Tile::<T>::SIDE)
        };
        (rects.iter())
            .map(|rect| TileWindow {
                columns: span(rect.min_x(), rect.max_x(), tile.min_x()),
                rows: span(rect.min_y(), rect.max_y(), tile.min_y()),
            })
            .filter(|window| !window.columns.is_empty() && !window.rows.is_empty())
            .reduce(|a, b| TileWindow {
                columns: a.columns.start.min(b.columns.start)..a.columns.end.max(b.columns.end),
                rows: a.rows.start.min(b.rows.start)..a.rows.end.max(b.rows.end),
            })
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
    fn read(&self) -> Result<Tile<T>, ContentProblem> {
        let earlier = (self.earlier.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(earlier) = earlier {
            return self.worked_again(earlier);
        }
        let kept = self.from.as_ref().and_then(WorkedFrom::kept).map(|from| {
            DerivedKey::of(
                "worked ground tile",
                [std::any::type_name::<T>().as_bytes(), from.as_slice()],
            )
        });
        let kept = derived::store().zip(kept);
        if let Some((store, key)) = &kept
            && let Some(bytes) = store.read(key)
            && let Ok(tile) = Tile::decode(&bytes)
        {
            return Ok(tile);
        }
        let WorkedGround { files, worker, .. } = &*self.ground;
        let said = files.said_of(self.key)?;
        let tile = Tile::of(worker.work_out(self.key, said, &TileWindow::whole::<T>()));
        if let Some((store, key)) = kept {
            let tile = tile.clone();
            store.write_behind(key, move || tile.kept_png());
        }
        Ok(tile)
    }

    fn worked_again(&self, earlier: WorkedEarlier<T>) -> Result<Tile<T>, ContentProblem> {
        let WorkedEarlier { tile, apart } = earlier;
        let Some(window) = TileWindow::over::<T>(self.key, &apart) else {
            return Ok(Tile::clone(&tile));
        };
        let WorkedGround { files, worker, .. } = &*self.ground;
        let now = worker.work_out(self.key, files.said_of(self.key)?, &window);
        let mut values = tile.values.to_vec();
        for at in window.places(Tile::<T>::SIDE) {
            values[at] = now[at];
        }
        Ok(Tile::of(values))
    }
}

fn unreadable(error: io::Error) -> ContentProblem {
    ContentProblem::new("unreadable file", error.to_string(), "a readable file")
}
