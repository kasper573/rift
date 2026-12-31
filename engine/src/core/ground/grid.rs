//! A grid of values over the ground: a pyramid of levels whose tiles its files hold where a
//! designer said something, at whatever level they said it. A tile reads what it says itself and,
//! finer winning, what the tiles said under it say there, worked out from them and kept apart from
//! the game as derived data; what neither says is made from the level above. Whoever reads it
//! reads a window of a level's values, the same whatever the process holds in memory: what the
//! files and edits say is kept while read, and what is made is made as it is read.

use std::any::{Any, TypeId};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::Hash;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};

use arc_swap::ArcSwapOption;
use bevy::log::warn;
use imbl::OrdMap;
use imbl::ordmap::DiffItem;
use rayon::prelude::*;

use super::blocks::{BLOCK_AGES, BLOCK_MARGIN, BLOCK_PIXELS, BLOCK_SHIFT, Block, BlockKey, Blocks};
use super::cache::{Cache, DRAWN, SAID};
use super::limits::{Beyond, Came, MadeHeights, Relieved, Watching};
use super::reads::{GroundReads, wider};
use super::tile::{Tile, next_revision};
use super::values::{Level, MadePoint, Value};
use super::worked::{
    EarlierTile, TileSource, TileWindow, TileWorker, WorkedEarlier, WorkedFrom, WorkedGround,
    WorkedTile, join,
};
use super::{
    GroundSize, PaintNames, Relief, SAMPLES_PER_METER, TILE_PIXELS, TILE_SHIFT, TileAt, TileKey,
    TilesChecked,
};
use crate::core::aged::AgedHold;
use crate::core::content::{ContentProblem, FileVersion, StoredPart};
use crate::core::derived::{self, DerivedKey};
use crate::core::math::{Pos, Rect, Size};
use crate::core::par;
use crate::core::parts::PlacesAsked;
use crate::core::units::{Bytes, Celsius, GROUND_ORIGIN, Meters};
use crate::core::work::OffFrame;

/// A grid of values over the ground. Copies share what they read, and what they keep in memory,
/// until one of them changes a value: it then keeps what it reads apart from the rest.
pub struct GroundGrid<T: Value> {
    size: GroundSize,
    relief: Relief,
    stored: Arc<Stored<T>>,
    edits: Arc<Edits<T>>,
    /// Why the file under an edit didn't read as the edit began, so that what else it holds is not
    /// known: the edit is never written over it.
    unread: Arc<BTreeMap<TileKey, ContentProblem>>,
    /// Every tile a finer tile of a file or an edit lies under.
    over_said: Arc<HashSet<TileKey>>,
    /// Whole tiles as they finally read, for those who draw the ground a tile at a time.
    cache: Arc<Cache<T>>,
    /// What each tile says, with what the tiles said under it say there, apart from what is made
    /// of the rest.
    said: Arc<Cache<T>>,
    /// The values of each level as they finally read, a block at a time, for those who read the
    /// ground a point at a time.
    blocks: Arc<Blocks<T>>,
    /// The hash of the versions of the files and the values of the edits under each tile over
    /// said tiles.
    versions: Arc<Mutex<HashMap<TileKey, Option<WorkedFrom>>>>,
    /// The tiles over said tiles being worked out.
    working: Arc<Turns<TileKey>>,
    /// The tiles being read from their files or made from the level above.
    reading: Arc<Turns<TileKey>>,
    /// The blocks that reads at hand of it and of the copies sharing its blocks found missing.
    missed: Arc<Mutex<HashSet<BlockKey>>>,
    /// The coarsest level's blocks as they were last in memory: what a read at hand makes do
    /// with where an edit has let one go since, until it is worked out again beside the read.
    /// Working one out on the spot reads every level under it that an edit says anything of.
    last_top: Arc<Mutex<HashMap<BlockKey, Arc<Block<T>>>>>,
    /// What it goes on from of the earlier load it took in from. Let go once a value changes.
    earlier: Arc<Earlier<T>>,
    /// Where it was found to say and to read otherwise than others.
    found_apart: Arc<Mutex<Vec<FoundApart<T>>>>,
    asked: PlacesAsked,
    made_heights: Arc<MadeHeights<T>>,
}

/// The tiles files say, and those edits do. Copies share what they say alike, so two are told apart
/// by what either was given since, however many tiles they say.
type Stored<T> = OrdMap<TileKey, TileSource<T>>;
type Edits<T> = OrdMap<TileKey, Arc<Tile<T>>>;

/// What a ground goes on from of the earlier load of it that it took in from.
struct Earlier<T: Value> {
    /// What the earlier load holds in memory that reads the same here, taken in as it is first
    /// read: a load takes in what the earlier holds when it begins, and what nobody reads ages
    /// away under the pool while it loads, where the earlier, read on until this one is shown,
    /// holds what its readers need by then.
    kept: ArcSwapOption<KeptGround<T>>,
    /// The tiles of the earlier load that say or read otherwise here, kept for as long as the
    /// ground is, since what lies over an edit is in no store to read again once the pool let go of it:
    /// only what differs in one is then worked out again.
    said: Lent<T>,
    drawn: Lent<T>,
}

type Lent<T> = Mutex<HashMap<TileKey, WorkedEarlier<T>>>;

impl<T: Value> Default for Earlier<T> {
    fn default() -> Earlier<T> {
        Earlier {
            kept: ArcSwapOption::default(),
            said: Mutex::default(),
            drawn: Mutex::default(),
        }
    }
}

/// What two grounds were found to say and to read otherwise.
struct FoundApart<T: Value> {
    between: [SaysAs<T>; 2],
    /// What the files and edits say, tile by tile.
    under: HashMap<TileKey, Vec<Rect<Meters>>>,
    /// The ground outside which the two read the same, as far as ground may be made of what differs.
    differing: Option<Vec<Rect<Meters>>>,
    /// The same, told by reading both there.
    read: Option<Vec<Rect<Meters>>>,
    /// The ground painted by any of the numbers last asked of in both.
    painted: Option<(PaintNames, Vec<Rect<Meters>>)>,
}

impl<T: Value> FoundApart<T> {
    fn painted_by(&self, numbers: PaintNames) -> Option<&Vec<Rect<Meters>>> {
        let (of, painted) = self.painted.as_ref()?;
        (*of == numbers).then_some(painted)
    }
}

/// The files and edits of a ground, told apart from any others while they stand.
struct SaysAs<T: Value> {
    stored: Weak<Stored<T>>,
    edits: Weak<Edits<T>>,
    size: GroundSize,
    relief: Relief,
}

impl<T: Value> SaysAs<T> {
    fn of(ground: &GroundGrid<T>) -> SaysAs<T> {
        SaysAs {
            stored: Arc::downgrade(&ground.stored),
            edits: Arc::downgrade(&ground.edits),
            size: ground.size,
            relief: ground.relief,
        }
    }

    fn stands(&self) -> bool {
        self.stored.strong_count() > 0 && self.edits.strong_count() > 0
    }
}

impl<T: Value> PartialEq for SaysAs<T> {
    fn eq(&self, other: &SaysAs<T>) -> bool {
        self.stored.ptr_eq(&other.stored)
            && self.edits.ptr_eq(&other.edits)
            && self.size == other.size
            && self.relief == other.relief
    }
}

/// What works a tile out over the files in one of two grounds, or in both.
enum LayerApart<'a, T: Value> {
    One(&'a Arc<WorkedGround<T>>),
    Both(&'a Arc<WorkedGround<T>>, &'a Arc<WorkedGround<T>>),
}

impl<T: Value> LayerApart<'_, T> {
    /// The ground outside which the two make the same of the same files' values on the tile at
    /// `key`.
    fn apart(&self, key: TileKey) -> Arc<[Rect<Meters>]> {
        match self {
            LayerApart::One(worked) => worked.worker.reach_on(key).into(),
            LayerApart::Both(now, was) if Arc::ptr_eq(now, was) => Arc::default(),
            LayerApart::Both(now, was) => now.apart(was),
        }
    }

    /// The files of the two where they work a tile out from all that its files read, those told
    /// apart from any others: none where they leave to the level above what the files do, or where
    /// the two are one.
    #[allow(clippy::type_complexity)]
    fn read_whole(&self) -> Option<([usize; 2], &GroundGrid<T>, &GroundGrid<T>)> {
        match self {
            LayerApart::Both(now, was) if !Arc::ptr_eq(now, was) && now.worker.says_all() => {
                let between = [now, was].map(|worked| Arc::as_ptr(worked).addr());
                Some((between, &now.files, &was.files))
            }
            _ => None,
        }
    }

    fn at_hand(&self) -> bool {
        match self {
            LayerApart::One(_) => true,
            LayerApart::Both(now, was) => Arc::ptr_eq(now, was) || now.apart_known(was).is_some(),
        }
    }
}

impl<T: Value> Clone for GroundGrid<T> {
    fn clone(&self) -> GroundGrid<T> {
        GroundGrid {
            size: self.size,
            relief: self.relief,
            stored: self.stored.clone(),
            edits: self.edits.clone(),
            unread: self.unread.clone(),
            over_said: self.over_said.clone(),
            cache: self.cache.clone(),
            said: self.said.clone(),
            blocks: self.blocks.clone(),
            versions: self.versions.clone(),
            working: self.working.clone(),
            reading: self.reading.clone(),
            missed: self.missed.clone(),
            last_top: self.last_top.clone(),
            earlier: self.earlier.clone(),
            found_apart: self.found_apart.clone(),
            asked: self.asked.clone(),
            made_heights: self.made_heights.clone(),
        }
    }
}

impl<T: Value> std::fmt::Debug for GroundGrid<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("GroundGrid")
            .field("size", &self.size)
            .field("stored", &self.stored.len())
            .field("edits", &self.edits.len())
            .finish()
    }
}

impl<T: Value> Default for GroundGrid<T> {
    fn default() -> GroundGrid<T> {
        GroundGrid::new(GroundSize::default(), Relief::default())
    }
}

/// What makes the file of a tile of a ground.
pub type TileEncode = Box<dyn Fn() -> Arc<[u8]> + Send + Sync>;

/// Which values a tile of the ground holds, as [`GroundGrid::version`] tells it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TileVersion(u64);

/// What the files and edits of a ground say, tile by tile: by level, what tells what each tile
/// they say anything of says apart from anything else it could, and whether that holds in every
/// program; none for a file whose version can't be told.
pub struct SaidTiles {
    size: GroundSize,
    levels: Vec<BTreeMap<(u32, u32), Option<TileTold>>>,
}

/// What a tile's file or edit says, told apart from anything else it could.
#[derive(Clone, Copy)]
struct TileTold {
    told: [u8; 32],
    /// Whether what it says is told alike in every program, not only in the one that holds it.
    everywhere: bool,
}

impl SaidTiles {
    /// What they say near `rect`: what tells apart every tile of any level whose values reach
    /// into `rect`, with what is made from them at the levels below; the same however anything
    /// said farther off changes, and where the ground ends near it. None where a file's version
    /// can't be told.
    pub fn version_within(&self, rect: Rect<Meters>) -> Option<WorkedFrom> {
        let mut hasher = blake3::Hasher::new();
        let mut kept = true;
        hasher.update(&[self.size.top()]);
        for (level, said) in self.levels.iter().enumerate() {
            let level = level as u8;
            let reach = MADE_REACH * TileKey::spacing(level).0;
            let side = TileKey::side(level).0;
            let (across, down) = self.size.tiles_at(level);
            // Past a level's last tile its last values go on, and ground is made of those too.
            let ends = [
                (rect.max_x() + reach - GROUND_ORIGIN.x, across),
                (rect.max_y() + reach - GROUND_ORIGIN.y, down),
            ];
            for (axis, (reaches, count)) in (0u8..).zip(ends) {
                if reaches >= f64::from(count) * side {
                    hasher.update(&[level, axis]);
                    hasher.update(&count.to_le_bytes());
                }
            }
            if said.is_empty() {
                continue;
            }
            let span = |low: f64, high: f64, origin: f64, count: u32| {
                let first = ((low - reach - origin) / side).floor().max(0.0) as u32;
                let last = ((high + reach - origin) / side).floor().max(0.0) as u32;
                first.min(count)..(last + 1).min(count)
            };
            let columns = span(rect.min_x(), rect.max_x(), GROUND_ORIGIN.x, across);
            let rows = span(rect.min_y(), rect.max_y(), GROUND_ORIGIN.y, down);
            let mut tell = |(column, row): (u32, u32), said: &Option<TileTold>| {
                let said = (*said)?;
                hasher.update(&[level]);
                hasher.update(&column.to_le_bytes());
                hasher.update(&row.to_le_bytes());
                hasher.update(&said.told);
                kept = kept && said.everywhere;
                Some(())
            };
            let spanned = u64::from(columns.end - columns.start) * u64::from(rows.end - rows.start);
            if spanned <= said.len() as u64 {
                for column in columns {
                    for row in rows.clone() {
                        if let Some(told) = said.get(&(column, row)) {
                            tell((column, row), told)?;
                        }
                    }
                }
            } else {
                for (&(column, row), told) in said {
                    if columns.contains(&column) && rows.contains(&row) {
                        tell((column, row), told)?;
                    }
                }
            }
        }
        Some(WorkedFrom::told(&hasher, kept))
    }
}

/// What a ground keeps in memory of itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroundHeld {
    /// The tiles kept as files and edits say them, and as they are drawn.
    pub tiles: usize,
    /// The blocks of values kept as they finally read.
    pub blocks: usize,
    pub bytes: Bytes,
}

/// A stretch of a level's values, `columns` × `rows` of them from `first`, which may begin before the
/// level does.
#[derive(Clone, Copy)]
pub(super) struct Stretch {
    pub level: u8,
    pub first: (i64, i64),
    pub columns: u32,
    pub rows: u32,
}

/// A window of a level's values, row by row, as [`GroundGrid::window`] reads it.
pub struct GroundWindow<T> {
    pub columns: u32,
    pub values: Vec<T>,
    /// Which of the values were made from the level above, where the reader asked.
    made: Vec<bool>,
}

impl<T: Value> GroundWindow<T> {
    pub fn at(&self, column: u32, row: u32) -> T {
        self.values[(row * self.columns + column) as usize]
    }

    /// Whether the value at `(column, row)` was made from the level above, rather than said by a
    /// file or an edit.
    pub fn is_made(&self, column: u32, row: u32) -> bool {
        self.made[(row * self.columns + column) as usize]
    }

    /// Whether any of the values was made from the level above.
    pub fn any_made(&self) -> bool {
        self.made.contains(&true)
    }
}

/// A window of values read out of the tiles, row by row.
struct Window<T> {
    columns: u32,
    values: Vec<T>,
}

impl<T: Value> Window<T> {
    fn at(&self, column: u32, row: u32) -> T {
        self.values[(row * self.columns + column) as usize]
    }
}

impl GroundGrid<u8> {
    /// Takes back, at every level, what is said of the ground under the pixels of `level` that
    /// `picked` picks in the `columns` × `rows` block from `first`: what finer levels say there
    /// goes, and what a coarser pixel says of more ground than that is said by the finer pixels
    /// round it instead.
    pub fn unsay(
        &mut self,
        level: u8,
        first: (u32, u32),
        columns: u32,
        rows: u32,
        picked: impl Fn(u32, u32) -> bool,
    ) {
        let top = self.top();
        if level > top {
            return;
        }
        let picked: HashSet<(u32, u32)> = (first.1..first.1 + rows)
            .flat_map(|row| (first.0..first.0 + columns).map(move |column| (column, row)))
            .filter(|&(column, row)| picked(column, row))
            .collect();
        if picked.is_empty() {
            return;
        }
        self.own();
        let mut written = HashMap::new();
        let mut over_picked = vec![picked.clone()];
        for _ in level..top {
            let below = &over_picked[over_picked.len() - 1];
            let above = below.iter().map(|&(column, row)| (column / 2, row / 2));
            over_picked.push(above.collect());
        }
        let (last_column, last_row) = self.last();
        for (above, pixels) in (level + 1..=top).zip(&over_picked[1..]).rev() {
            for &(column, row) in pixels {
                let value = self.said_alone(&mut written, above, column, row);
                if value == u8::UNSAID {
                    continue;
                }
                self.say_alone(&mut written, above, column, row, u8::UNSAID);
                let below = above - 1;
                for (column, row) in [(0, 0), (1, 0), (0, 1), (1, 1)]
                    .map(|(across, down)| (column * 2 + across, row * 2 + down))
                {
                    if column <= last_column >> below
                        && row <= last_row >> below
                        && self.said_alone(&mut written, below, column, row) == u8::UNSAID
                    {
                        self.say_alone(&mut written, below, column, row, value);
                    }
                }
            }
        }
        for &(column, row) in &picked {
            if self.said_alone(&mut written, level, column, row) != u8::UNSAID {
                self.say_alone(&mut written, level, column, row, u8::UNSAID);
            }
        }
        for key in self.sources().into_iter().filter(|key| key.level < level) {
            let shift = level - key.level;
            let origin = (key.column << TILE_SHIFT, key.row << TILE_SHIFT);
            let reaches = |from: u32, first: u32, count: u32| {
                from >> shift < first + count && (from + TILE_PIXELS - 1) >> shift >= first
            };
            if !reaches(origin.0, first.0, columns) || !reaches(origin.1, first.1, rows) {
                continue;
            }
            for y in 0..TILE_PIXELS {
                for x in 0..TILE_PIXELS {
                    let (column, row) = (origin.0 + x, origin.1 + y);
                    if picked.contains(&(column >> shift, row >> shift))
                        && self.said_alone(&mut written, key.level, column, row) != u8::UNSAID
                    {
                        self.say_alone(&mut written, key.level, column, row, u8::UNSAID);
                    }
                }
            }
        }
        let mut keys = Vec::new();
        for (key, (tile, changed)) in written {
            if changed {
                if let Err(problem) = self.base(key) {
                    Arc::make_mut(&mut self.unread).insert(key, problem);
                }
                Arc::make_mut(&mut self.edits).insert(key, Arc::new(tile));
                keys.push(key);
            }
        }
        Arc::make_mut(&mut self.over_said).extend(over(keys.iter().copied(), top));
        for key in keys {
            self.forget_over(key);
        }
        self.cache.remove_where(|_, made| made);
        self.blocks.clear();
    }

    /// What the tile holding the pixel `(column, row)` of `level` says of it itself, whatever the
    /// levels under it say there, as `written` has it where it is being written.
    fn said_alone(
        &self,
        written: &mut HashMap<TileKey, (Tile<u8>, bool)>,
        level: u8,
        column: u32,
        row: u32,
    ) -> u8 {
        let (key, x, y) = self.locate(level, column, row);
        let (tile, _) = written.entry(key).or_insert_with(|| {
            let begun = self.base(key).unwrap_or_else(|problem| {
                warn!("ground tile {} doesn't load: {problem}", key.name());
                None
            });
            let tile = begun.map_or_else(|| Tile::filled(u8::UNSAID), |tile| (*tile).clone());
            (tile, false)
        });
        tile.at(x, y)
    }

    fn say_alone(
        &self,
        written: &mut HashMap<TileKey, (Tile<u8>, bool)>,
        level: u8,
        column: u32,
        row: u32,
        value: u8,
    ) {
        let (key, x, y) = self.locate(level, column, row);
        if let Some((tile, changed)) = written.get_mut(&key) {
            tile.set(x, y, value);
            *changed = true;
        }
    }
}

impl<T: Value> GroundGrid<T> {
    /// A ground of `size` that nothing says anything of: all of it what nothing says.
    pub fn new(size: GroundSize, relief: Relief) -> GroundGrid<T> {
        GroundGrid {
            size,
            relief,
            stored: Arc::new(OrdMap::new()),
            edits: Arc::new(OrdMap::new()),
            unread: Arc::default(),
            over_said: Arc::new(HashSet::new()),
            cache: Cache::new(&DRAWN, size.top()),
            said: Cache::new(&SAID, size.top()),
            blocks: Blocks::new(&BLOCK_AGES),
            versions: Arc::new(Mutex::new(HashMap::new())),
            working: Arc::default(),
            reading: Arc::default(),
            missed: Arc::default(),
            last_top: Arc::default(),
            earlier: Arc::default(),
            found_apart: Arc::default(),
            asked: PlacesAsked::default(),
            made_heights: Arc::default(),
        }
    }

    /// A ground of `size` whose finest value `(column, row)` is `value(column, row)`: every tile
    /// held in memory, for a ground small enough to.
    pub fn filled(
        size: GroundSize,
        relief: Relief,
        value: impl Fn(u32, u32) -> T + Sync,
    ) -> GroundGrid<T> {
        let mut ground = GroundGrid::new(size, relief);
        let (across, down) = size.tiles();
        let (last_column, last_row) = ground.last();
        let tiles: Vec<(TileKey, Arc<Tile<T>>)> = (0..across * down)
            .into_par_iter()
            .map(|index| {
                let key = TileKey {
                    level: 0,
                    column: index % across,
                    row: index / across,
                };
                let side = Tile::<T>::SIDE;
                let values = (0..side)
                    .flat_map(|y| (0..side).map(move |x| (x, y)))
                    .map(|(x, y)| {
                        value(
                            (key.column * TILE_PIXELS + x).min(last_column),
                            (key.row * TILE_PIXELS + y).min(last_row),
                        )
                    })
                    .collect();
                (key, Arc::new(Tile::of(values)))
            })
            .collect();
        ground.edits = Arc::new(tiles.into_iter().collect());
        ground.over_said = Arc::new(over(ground.edits.keys().copied(), ground.top()));
        for (key, tile) in ground.edits.iter() {
            if tile.is_said() {
                ground.cache.insert(*key, tile.clone());
            }
        }
        ground
    }

    pub fn size(&self) -> GroundSize {
        self.size
    }

    pub fn relief(&self) -> Relief {
        self.relief
    }

    /// This ground held within `relief`: what its files and edits say stands, and what is made
    /// of the rest is made anew where it comes out otherwise.
    pub fn with_relief(&self, relief: Relief) -> GroundGrid<T> {
        let held = GroundGrid {
            relief,
            cache: Cache::new(&DRAWN, self.top()),
            blocks: Blocks::new(&BLOCK_AGES),
            versions: Arc::default(),
            working: Arc::default(),
            reading: Arc::default(),
            missed: Arc::default(),
            last_top: Arc::default(),
            earlier: Arc::default(),
            found_apart: Arc::default(),
            made_heights: Arc::default(),
            ..self.clone()
        };
        if let Some(kept) = held.kept_from(self, |_| true) {
            held.take_in(&kept);
        }
        held
    }

    /// The same ground with its values read at the places of `asked` alone, those past an edge at the edge
    /// too.
    pub fn held_to(&self, asked: &PlacesAsked) -> GroundGrid<T> {
        GroundGrid {
            asked: asked.nearest_in(self.size.bounds()),
            ..self.clone()
        }
    }

    /// Whether the `columns` × `rows` values of `level` from `first` were asked for, by whoever the
    /// ground is held to.
    pub(super) fn was_asked(&self, level: u8, first: (i64, i64), columns: u32, rows: u32) -> bool {
        if self.asked.are_nobodys() || columns == 0 || rows == 0 {
            return true;
        }
        let spacing = TileKey::spacing(level).0;
        let (last_column, last_row) = self.last_at(level);
        let within = |at: i64, last: u32| at.clamp(0, i64::from(last)) as f64 * spacing;
        let lies = |column: i64, row: i64| {
            let (across, down) = (within(column, last_column), within(row, last_row));
            Pos::new(GROUND_ORIGIN.x + across, GROUND_ORIGIN.y + down)
        };
        let (last_across, last_down) = (i64::from(columns) - 1, i64::from(rows) - 1);
        self.asked.hold(Rect::from_points([
            lies(first.0, first.1),
            lies(first.0 + last_across, first.1 + last_down),
        ]))
    }

    /// The ground's coarsest level.
    pub fn top(&self) -> u8 {
        self.size.top()
    }

    /// Has this ground, which nothing was said of yet, say what the files of `stood` do, but for
    /// those whose paths `stands` tells hold something else by now.
    pub fn store_as(&mut self, stood: &GroundGrid<T>, stands: impl Fn(&str) -> bool) {
        if self.size != stood.size {
            return;
        }
        let gone: Vec<TileKey> = (stood.stored.iter())
            .filter(|(key, source)| {
                stood.edits.contains_key(*key) || source.held_in_memory() || !stands(source.path())
            })
            .map(|(key, _)| *key)
            .collect();
        self.stored = stood.stored.clone();
        self.over_said = stood.over_said.clone();
        if gone.is_empty() && stood.edits.is_empty() {
            return;
        }
        let stored = Arc::make_mut(&mut self.stored);
        for key in &gone {
            stored.remove(key);
        }
        self.over_said = Arc::new(over(self.sources(), self.top()));
    }

    /// Keeps `part` as what the tile at `key` holds, to read when it is first read.
    pub fn store(&mut self, key: TileKey, part: StoredPart) {
        Arc::make_mut(&mut self.stored).insert(key, TileSource::File(part));
        let top = self.top();
        Arc::make_mut(&mut self.over_said).extend(over([key], top));
        self.forget_over(key);
        self.blocks.clear();
        self.earlier = Arc::default();
    }

    /// This ground with each tile of `tiles` worked out by `worker` over what this ground says
    /// of it, when it is first read: what everything that reads the ground as played reads,
    /// where this is the ground as its files have it. Each tile comes with what tells what the
    /// worker works it out from, beside what this ground says near the tile, so a tile nothing
    /// it is worked from changed in keeps its version through an edit elsewhere: the same only
    /// while it would work out the same values, telling whatever it reads of this ground farther
    /// off too, and none where that can't be told, for a tile worked out whenever it is read
    /// and never kept.
    pub fn worked(
        &self,
        tiles: impl IntoIterator<Item = (TileKey, Option<WorkedFrom>)>,
        worker: Arc<dyn TileWorker<T>>,
    ) -> GroundGrid<T> {
        let said = self.said_tiles();
        let ground = Arc::new(WorkedGround::new(self.clone(), worker));
        let tiles: BTreeMap<TileKey, Arc<WorkedTile<T>>> = tiles
            .into_iter()
            .map(|(key, from)| (key, ground.tile(key, &said, from)))
            .collect();
        if tiles.is_empty() {
            return self.clone();
        }
        let mut worked = self.clone();
        // A worked tile changes the levels over it and all that is made from those, so nothing
        // this ground has read holds for the worked one.
        let top = worked.top();
        worked.start_unread();
        let (stored, edits, over_said) = (
            Arc::make_mut(&mut worked.stored),
            Arc::make_mut(&mut worked.edits),
            Arc::make_mut(&mut worked.over_said),
        );
        for (key, tile) in tiles {
            stored.insert(key, TileSource::Worked(tile));
            edits.remove(&key);
            over_said.extend(over([key], top));
        }
        worked
    }

    /// As [`GroundGrid::worked`], going on from `last`, the ground an earlier worker made over `was`,
    /// these files as they were: only the tiles `changed`, and those near what the files say otherwise,
    /// are worked out by `worker`, each from what `told` tells of it, or left as the files have it where
    /// that tells nothing. The earlier worker works out all others as this one does. None where the two
    /// files differ in size or relief, and so everywhere.
    pub(super) fn worked_again(
        &self,
        (last, was): (&GroundGrid<T>, &GroundGrid<T>),
        mut changed: BTreeSet<TileKey>,
        told: impl Fn(TileKey) -> Option<Option<WorkedFrom>>,
        worker: Arc<dyn TileWorker<T>>,
    ) -> Option<GroundGrid<T>> {
        if was.size != self.size || was.relief != self.relief {
            return None;
        }
        let otherwise = self.changed_from(was);
        let near = self.read_otherwise(was);
        if !near.is_empty() {
            let worked = last.stored.iter();
            let worked = worked.filter(|(_, source)| matches!(source, TileSource::Worked(_)));
            changed.extend(worked.map(|(key, _)| *key).filter(|key| {
                let on = key.whole_rect();
                near.iter().any(|rect| rect.intersects(&on))
            }));
        }
        if changed.is_empty() && otherwise.is_empty() {
            return Some(last.clone());
        }
        let said = self.said_tiles();
        let ground = Arc::new(WorkedGround::new(self.clone(), worker));
        let mut worked = last.clone();
        worked.unread = self.unread.clone();
        worked.start_unread();
        let (stored, edits) = (
            Arc::make_mut(&mut worked.stored),
            Arc::make_mut(&mut worked.edits),
        );
        let as_files = |key: TileKey, stored: &mut Stored<T>, edits: &mut Edits<T>| {
            match self.stored.get(&key) {
                Some(source) => stored.insert(key, source.clone()),
                None => stored.remove(&key),
            };
            match self.edits.get(&key) {
                Some(edit) => edits.insert(key, edit.clone()),
                None => edits.remove(&key),
            };
        };
        for &key in &otherwise {
            if last.worked_at(key).is_none() {
                as_files(key, stored, edits);
            }
        }
        for &key in &changed {
            match told(key) {
                Some(from) => {
                    let tile = ground.tile(key, &said, from);
                    stored.insert(key, TileSource::Worked(tile));
                    edits.remove(&key);
                }
                None => as_files(key, stored, edits),
            }
        }
        let top = worked.top();
        let mut touched = otherwise.iter().chain(&changed).copied();
        if touched.clone().all(|key| worked.says(key)) {
            Arc::make_mut(&mut worked.over_said).extend(over(&mut touched, top));
        } else {
            worked.over_said = Arc::new(over(worked.sources(), top));
        }
        Some(worked)
    }

    /// The ground whose reading may go by what the files say otherwise than those of `was`: under each
    /// tile they do and as far as ground is made from it.
    pub(super) fn read_otherwise(&self, was: &GroundGrid<T>) -> Vec<Rect<Meters>> {
        let otherwise = self.changed_from(was).into_iter();
        otherwise
            .map(|key| {
                let past = MADE_REACH * TileKey::spacing(key.level).0;
                key.whole_rect().inflate(past, past)
            })
            .collect()
    }

    /// This ground, whose files are `was`, with all that is worked into it left as it stands
    /// over what `files` say instead: it costs what the two say otherwise, however much is worked
    /// in. None where a worker can't tell what it lays apart from the files it found it by.
    pub fn laid_over(&self, was: &GroundGrid<T>, files: &GroundGrid<T>) -> Option<GroundGrid<T>> {
        if was.size != files.size {
            return None;
        }
        let changed = files.changed_from(was);
        let differing = files.differing_among(was, &changed).reach();
        let relieved = files.relieved_from(was);
        let relieved = relieved.is_none_or(|relieved| relieved.any());
        let mut laid = self.clone();
        laid.relief = files.relief;
        laid.start_unread();
        let (stored, edits) = (
            Arc::make_mut(&mut laid.stored),
            Arc::make_mut(&mut laid.edits),
        );
        for &key in &changed {
            if self.worked_at(key).is_some() {
                continue;
            }
            match files.stored.get(&key) {
                Some(source) => stored.insert(key, source.clone()),
                None => stored.remove(&key),
            };
            match files.edits.get(&key) {
                Some(edit) => edits.insert(key, edit.clone()),
                None => edits.remove(&key),
            };
        }
        let change = next_revision().to_le_bytes();
        let mut grounds: Vec<(*const WorkedGround<T>, Arc<WorkedGround<T>>)> = Vec::new();
        for (&key, source) in self.stored.iter() {
            let TileSource::Worked(tile) = source else {
                continue;
            };
            let past = MADE_REACH * TileKey::spacing(key.level).0;
            let read = key.whole_rect().inflate(past, past);
            if !relieved && !differing.iter().any(|rect| rect.intersects(&read)) {
                continue;
            }
            let worked_by = Arc::as_ptr(&tile.ground);
            let known = grounds.iter().find(|(was, _)| *was == worked_by);
            let ground = match known {
                Some((_, now)) => now.clone(),
                None => {
                    let worker = tile.ground.worker.over(files)?;
                    let now = Arc::new(WorkedGround::new(files.clone(), worker));
                    grounds.push((worked_by, now.clone()));
                    now
                }
            };
            let mut hasher = blake3::Hasher::new();
            hasher.update(tile.path.as_bytes());
            hasher.update(&change);
            let from = WorkedFrom::told(&hasher, false);
            let tile = WorkedTile {
                ground,
                key,
                path: format!("worked/{}/{}", key.name(), from.hex()),
                from: Some(from),
                earlier: Mutex::default(),
            };
            stored.insert(key, TileSource::Worked(Arc::new(tile)));
        }
        let top = laid.top();
        if changed.iter().all(|&key| laid.says(key)) {
            Arc::make_mut(&mut laid.over_said).extend(over(changed, top));
        } else {
            laid.over_said = Arc::new(over(laid.sources(), top));
        }
        Some(laid)
    }

    /// Lets go of all it has read, for a ground whose files say otherwise than this one's.
    fn start_unread(&mut self) {
        let top = self.top();
        self.cache = Cache::new(&DRAWN, top);
        self.said = Cache::new(&SAID, top);
        self.blocks = Blocks::new(&BLOCK_AGES);
        self.versions = Arc::default();
        self.working = Arc::default();
        self.reading = Arc::default();
        self.missed = Arc::default();
        self.last_top = Arc::default();
        self.earlier = Arc::default();
    }

    /// What the files and edits say, tile by tile, read once to tell what they say near many
    /// stretches of the ground.
    pub fn said_tiles(&self) -> SaidTiles {
        let mut levels = vec![BTreeMap::new(); usize::from(self.top()) + 1];
        let mut said = |key: TileKey, told: Option<TileTold>| {
            if let Some(level) = levels.get_mut(usize::from(key.level)) {
                level.insert((key.column, key.row), told);
            }
        };
        for (key, part) in self.stored.iter() {
            let told = part.version().map(|version| TileTold {
                told: *blake3::hash(version.0.as_bytes()).as_bytes(),
                everywhere: !part.held_in_memory(),
            });
            said(*key, told);
        }
        for (key, edit) in self.edits.iter() {
            said(
                *key,
                Some(TileTold {
                    told: edit.told(),
                    everywhere: false,
                }),
            );
        }
        SaidTiles {
            size: self.size,
            levels,
        }
    }

    /// What the files and edits say of the tile at `key`, each value unsaid where they leave it
    /// to the level above.
    pub(super) fn said_of(&self, key: TileKey) -> Result<Vec<T>, ContentProblem> {
        Ok(match self.base(key)? {
            Some(tile) => tile.values(),
            None => vec![T::UNSAID; (Tile::<T>::SIDE * Tile::<T>::SIDE) as usize],
        })
    }

    /// Every tile a file or an edit says anything of, by level, coarsest last.
    pub fn sources(&self) -> BTreeSet<TileKey> {
        self.stored
            .keys()
            .chain(self.edits.keys())
            .copied()
            .collect()
    }

    /// Whether anything says anything of the ground: none of it is what nothing says.
    pub fn is_said(&self) -> bool {
        !self.stored.is_empty() || !self.edits.is_empty()
    }

    /// The file the tile at `key` holds its values as, while it holds them as read from there:
    /// none once they change, nor for a tile no file holds.
    pub fn stored_at(&self, key: TileKey) -> Option<&str> {
        if self.edits.contains_key(&key) {
            return None;
        }
        self.stored.get(&key).map(TileSource::path)
    }

    /// Whether a file or an edit says anything of the tile at `key`.
    pub fn says(&self, key: TileKey) -> bool {
        self.edits.contains_key(&key) || self.stored.contains_key(&key)
    }

    /// This ground holding in memory what `from` holds of it: each tile `alike` says reads the
    /// same in both, and made from tiles above that all do, so nothing kept was made from what
    /// changed. Nothing is kept where the two differ in how many levels they have or in relief.
    /// With it, the ground the two read otherwise.
    pub fn keeping(
        &self,
        from: &GroundGrid<T>,
        alike: impl Fn(TileKey) -> bool,
    ) -> (GroundGrid<T>, Vec<Rect<Meters>>) {
        let mut kept = self.clone();
        let Some(kept_from) = self.kept_from(from, alike) else {
            return (kept, self.none_or_all_from(from));
        };
        kept.cache = from.cache.fork(|key, made| kept_from.keeps_made(key, made));
        kept.said = from.said.fork(|key, _| !kept_from.tainted.contains(&key));
        kept.blocks = from.blocks.fork(|key| kept_from.keeps_block(key));
        kept.cache.take_in(&self.cache, |_, _| true);
        kept.said.take_in(&self.said, |_, _| true);
        kept.blocks.take_in(&self.blocks, |_| true);
        kept.earlier = Arc::default();
        kept.lend_tiles(&kept_from);
        kept.missed = Arc::default();
        kept.last_top = Arc::new(Mutex::new(lock(&from.last_top).clone()));
        kept.made_heights.go_on_from(&from.made_heights);
        (kept, kept_from.differing.reach())
    }

    /// The ground this one and `from`, which keep nothing of each other's, read otherwise: none
    /// where the two share all they hold, and all of it where they differ in more than that.
    fn none_or_all_from(&self, from: &GroundGrid<T>) -> Vec<Rect<Meters>> {
        if Arc::ptr_eq(&self.cache, &from.cache) {
            return Vec::new();
        }
        vec![self.size.bounds().union(&from.size.bounds())]
    }

    /// The ground under what this ground reads otherwise than `from`, an earlier load of it, given
    /// each tile `alike` says the files of both say alike: all of it where the two differ in how
    /// many levels they have or in relief.
    pub fn apart_from(
        &self,
        from: &GroundGrid<T>,
        alike: impl Fn(TileKey) -> bool,
    ) -> Vec<Rect<Meters>> {
        if let Some(read) = self.found_from(from, |found| found.read.clone()) {
            return read;
        }
        let Some(kept) = self.kept_from(from, alike) else {
            return self.none_or_all_from(from);
        };
        // The finest values read as they are said. Over a coarser one a finer level may say the
        // ground, so there it is read, with what is made of it.
        let (coarse, finest): (Vec<SaidOver>, Vec<SaidOver>) =
            (kept.differing.said.iter().copied()).partition(|over| over.level > 0);
        let coarse = coarse.into_iter().map(|said| MadeOver {
            reach: said.on,
            level: said.level,
        });
        // What the limits alone make otherwise is told from what was noted of it: as wide as a
        // world where all of one lies at a limit, too much to read.
        let beyond = &kept.differing.beyond;
        let read = (coarse.chain(kept.differing.made.iter().copied()))
            .filter(|over| !beyond.iter().any(|told| told.contains_rect(&over.reach)));
        let read = self.told_once(read, &kept.differing.over);
        let read: Vec<Vec<Rect<Meters>>> = (read.par_iter())
            .map(|told| self.made_otherwise(from, told))
            .collect();
        let mut apart = Vec::new();
        (finest.into_iter().map(|over| over.on))
            .chain(beyond.iter().copied())
            .chain(read.into_iter().flatten())
            .for_each(|rect| join(&mut apart, rect));
        self.find_from(from, |found| found.read = Some(apart.clone()));
        apart
    }

    /// Takes into memory what the earlier load of this ground `kept` is of holds of it and this
    /// ground holds nothing of yet, as [`GroundGrid::keeping`] keeps it: so a ground loaded again
    /// starts with what an earlier load of it worked out, where that still reads the same, and
    /// a read at hand makes do with the coarsest level as the earlier last held it.
    pub fn take_in(&self, kept: &KeptGround<T>) {
        self.made_heights.go_on_from(&kept.from.made_heights);
        self.cache
            .take_in(&kept.from.cache, |key, made| kept.keeps_made(key, made));
        // A ground held within other limits says what it did, out of the same memory.
        if !Arc::ptr_eq(&self.said, &kept.from.said) {
            (self.said).take_in(&kept.from.said, |key, _| !kept.tainted.contains(&key));
        }
        self.blocks
            .take_in(&kept.from.blocks, |key| kept.keeps_block(key));
        self.lend_worked(kept);
        self.lend_tiles(kept);
        let earlier_tops = lock(&kept.from.last_top).clone();
        let mut last_top = lock(&self.last_top);
        for (key, block) in earlier_tops {
            last_top.entry(key).or_insert(block);
        }
        drop(last_top);
        let mut earlier = kept.clone();
        earlier.from.earlier = Arc::default();
        self.earlier.kept.store(Some(Arc::new(earlier)));
    }

    /// Hands each tile worked out otherwise than in the earlier load what that one worked out, so
    /// only what differs is worked out again.
    fn lend_worked(&self, kept: &KeptGround<T>) {
        for key in &kept.tainted {
            let Some(TileSource::Worked(tile)) = self.stored.get(key) else {
                continue;
            };
            // Where only one of the two files says the whole tile, the same ground may be said by
            // the one and made in the other.
            if self.edits.contains_key(key) || !self.says_like(&kept.from, *key) {
                continue;
            }
            let past = MADE_REACH * TileKey::spacing(key.level).0;
            let ground = key.whole_rect().inflate(past, past);
            let begun = |tile| WorkedEarlier {
                tile,
                apart: Vec::new(),
            };
            let was = match kept.from.stored.get(key) {
                Some(TileSource::Worked(was_tile)) if !kept.from.edits.contains_key(key) => {
                    // Over said tiles, what is held in memory of the tile is what those say there
                    // too.
                    let held = kept.from.said.get(*key);
                    let held = if kept.from.over_said.contains(key) {
                        held.and_then(|said| said.own.clone())
                    } else {
                        held
                    };
                    held.map(|held| begun(EarlierTile::Held(held)))
                        .or_else(|| lock(&was_tile.earlier).clone())
                        .or_else(|| Some(begun(EarlierTile::Stored(was_tile.kept_as()?))))
                }
                // The files alone said it: outside what it is worked out by now, it says that yet.
                _ if !tile.ground.worker.says_all() => (kept.from.base(*key).ok()).map(|said| {
                    let said = said.unwrap_or_else(|| Arc::new(Tile::filled(T::UNSAID)));
                    begun(EarlierTile::Held(said))
                }),
                _ => None,
            };
            if let Some(was) = was {
                let mut apart = kept.read_apart();
                apart.retain(|rect| rect.intersects(&ground));
                *lock(&tile.earlier) = Some(was.handed_on(apart));
            }
        }
        // One worked out over what only memory holds is in no store to read again.
        for (key, source) in self
            .stored
            .iter()
            .filter(|(_, source)| source.held_in_memory())
        {
            if let TileSource::Worked(tile) = source
                && !kept.tainted.contains(key)
                && let Some(TileSource::Worked(was)) = kept.from.stored.get(key)
                && !Arc::ptr_eq(tile, was)
                && let Some(was) = lock(&was.earlier).clone()
            {
                *lock(&tile.earlier) = Some(was);
            }
        }
    }

    /// Hands on each tile that says or reads otherwise than in the earlier load as that one last
    /// held it, or as it was handed on to that one and never asked for.
    fn lend_tiles(&self, kept: &KeptGround<T>) {
        let lend = |lent: &Lent<T>, key: TileKey, earlier: WorkedEarlier<T>| {
            lock(lent).insert(key, earlier);
        };
        let lent_said = lock(&kept.from.earlier.said).clone();
        let lend_said = |key: TileKey, mut earlier: WorkedEarlier<T>| {
            if let EarlierTile::Held(tile) = &mut earlier.tile
                && tile.own.is_some()
                && !self.same_source(&kept.from, key)
            {
                Arc::make_mut(tile).own = None;
            }
            lend(&self.earlier.said, key, earlier);
        };
        let unread = |key: &&TileKey| self.over_said.contains(*key) && !self.said.contains(**key);
        for &key in kept.tainted.iter().filter(unread) {
            if let Some(tile) = kept.from.said.get(key) {
                let (tile, apart) = (EarlierTile::Held(tile), kept.said_apart());
                lend_said(key, WorkedEarlier { tile, apart });
            } else if let Some(was) = lent_said.get(&key) {
                lend_said(key, was.handed_on(kept.said_apart()));
            } else if let Some(stored) = kept.from.kept_as(key) {
                let (tile, apart) = (EarlierTile::Stored(stored), kept.said_apart());
                lend_said(key, WorkedEarlier { tile, apart });
            }
        }
        for (key, was) in lent_said {
            if kept.tainted.contains(&key) {
                continue;
            }
            let held = kept.from.said.get(key).map(|tile| WorkedEarlier {
                tile: EarlierTile::Held(tile),
                apart: Vec::new(),
            });
            lend_said(key, held.unwrap_or(was));
        }
        // What lies over a file or an edit held in memory alone is in no store either.
        let in_memory = (self.stored.iter()).filter(|(_, source)| source.held_in_memory());
        let in_memory = in_memory.map(|(key, _)| key).chain(self.edits.keys());
        for key in over(in_memory.copied(), self.top()) {
            if !kept.tainted.contains(&key)
                && let Some(tile) = kept.from.said.get(key)
            {
                let (tile, apart) = (EarlierTile::Held(tile), Vec::new());
                lend_said(key, WorkedEarlier { tile, apart });
            }
        }
        let drawn = |key: TileKey| -> Option<Vec<Rect<Meters>>> {
            (T::SAMPLED && !self.cache.contains(key)).then(|| kept.drawn_apart())
        };
        for (key, tile) in kept
            .from
            .cache
            .made_where(|key| !kept.keeps_made(key, true))
        {
            if let Some(apart) = drawn(key) {
                let tile = EarlierTile::Held(tile);
                lend(&self.earlier.drawn, key, WorkedEarlier { tile, apart });
            }
        }
        let lent_drawn = lock(&kept.from.earlier.drawn).clone();
        for (key, was) in lent_drawn {
            if !kept.from.cache.contains(key)
                && let Some(apart) = drawn(key)
            {
                lend(&self.earlier.drawn, key, was.handed_on(apart));
            }
        }
    }

    /// All that its tiles hold values of, past the ground's far edges too.
    fn held_rect(&self) -> Rect<Meters> {
        self.top_key().whole_rect()
    }

    /// Where the ground made over all of `said` may read otherwise than in `was`: a value of a level
    /// above that lies there says what they do, and ground is made of it as far as that level's values
    /// lie apart, wherever nothing finer says any. Nothing where no such value lies there. The levels
    /// are gone down once for them all: what is made of the values over one is much of what is made of
    /// those over the next.
    fn made_over(&self, was: &GroundGrid<T>, said: &[SaidOver]) -> Vec<MadeOver> {
        let mut otherwise: Vec<Vec<TileWindow>> = vec![Vec::new(); usize::from(self.top()) + 1];
        for said in said {
            let mut on = said.on;
            for level in said.level + 1..=self.top() {
                let Some(mut apart) = self.values_on(level, &on) else {
                    break;
                };
                // A cell says what the four under it come to, so it says otherwise only where they do.
                if !T::SAMPLED {
                    let Some(cells) = self.cells_apart(was, level, &apart) else {
                        break;
                    };
                    on = self.ground_under(level, &cells);
                    apart = cells;
                }
                otherwise[usize::from(level)].push(apart);
            }
        }
        let mut made = Vec::new();
        let mut apart = Vec::new();
        for level in (1..=self.top()).rev() {
            apart.append(&mut otherwise[usize::from(level)]);
            apart = self.made_under(was, level, TileWindow::joined(apart), &mut made);
        }
        // What lies within wider ground is told with that.
        let area = |over: &MadeOver| over.reach.size.width * over.reach.size.height;
        made.sort_by(|a, b| area(b).total_cmp(&area(a)));
        let mut told: Vec<MadeOver> = Vec::new();
        for over in made {
            if !(told.iter()).any(|wider| wider.reach.contains_rect(&over.reach)) {
                told.push(over);
            }
        }
        told
    }

    /// The window round those of `cells` of `level` that this ground says otherwise than `was`.
    fn cells_apart(
        &self,
        was: &GroundGrid<T>,
        level: u8,
        cells: &TileWindow,
    ) -> Option<TileWindow> {
        let [mut now, mut before] = [self, was].map(|ground| ground.reads_said(level));
        (cells.all())
            .filter(|&(column, row)| now(column, row) != before(column, row))
            .map(TileWindow::of_one)
            .reduce(|all, cell| all.with(&cell))
    }

    /// As far as anything made of the levels over `said` may ever reach, told without reading any:
    /// none where no value of a level above lies there.
    fn made_at_most(&self, said: SaidOver) -> Option<Rect<Meters>> {
        (said.level + 1..=self.top())
            .map_while(|level| {
                let values = self.values_on(level, &said.on)?;
                let past = MADE_REACH * TileKey::spacing(level).0;
                Some(self.ground_under(level, &values).inflate(past, past))
            })
            .reduce(|all, reach| all.union(&reach))
    }

    /// The values of `level` that lie on `rect`: samples within it, and cells it lies over any of.
    fn values_on(&self, level: u8, rect: &Rect<Meters>) -> Option<TileWindow> {
        let spacing = TileKey::spacing(level).0;
        let (last_column, last_row) = self.last_at(level);
        let along = |low: f64, high: f64, origin: f64, last: u32| {
            let (low, high) = ((low - origin) / spacing, (high - origin) / spacing);
            let (first, end) = if T::SAMPLED {
                (low.ceil(), high.floor() + 1.0)
            } else {
                (low.floor(), high.ceil().max(low.floor() + 1.0))
            };
            let window = first.max(0.0) as u32..(end.max(0.0) as u32).min(last + 1);
            (!window.is_empty()).then_some(window)
        };
        Some(TileWindow {
            columns: along(rect.min_x(), rect.max_x(), GROUND_ORIGIN.x, last_column)?,
            rows: along(rect.min_y(), rect.max_y(), GROUND_ORIGIN.y, last_row)?,
        })
    }

    /// The ground that reads the values of `level` within `values`: a cell's own, and a sample's as
    /// far as the next.
    fn ground_under(&self, level: u8, values: &TileWindow) -> Rect<Meters> {
        let spacing = TileKey::spacing(level).0;
        let corner = Pos::new(
            GROUND_ORIGIN.x + f64::from(values.columns.start) * spacing,
            GROUND_ORIGIN.y + f64::from(values.rows.start) * spacing,
        );
        let along = |values: &std::ops::Range<u32>| {
            f64::from(values.len() as u32 - u32::from(T::SAMPLED)) * spacing
        };
        let under = Rect::new(
            corner,
            Size::new(along(&values.columns), along(&values.rows)),
        );
        if T::SAMPLED {
            under.inflate(spacing, spacing)
        } else {
            under
        }
    }

    /// The values of the level under `level` that are made of those of it within `apart`, which say
    /// otherwise than in `was`, as nothing says them; and adds the ground under them to `made`. What is
    /// said there reads as it says, whatever lies over it.
    fn made_under(
        &self,
        was: &GroundGrid<T>,
        level: u8,
        apart: Vec<TileWindow>,
        made: &mut Vec<MadeOver>,
    ) -> Vec<TileWindow> {
        let below = level - 1;
        let mut finds = was.finds_unsaid(below);
        let mut unsaid = Vec::new();
        for over in apart {
            let under = self.made_of(below, &over);
            if under.count() > MOST_LOOKED_AT {
                let past = MADE_REACH * TileKey::spacing(level).0;
                let reach = self.ground_under(level, &over).inflate(past, past);
                made.push(MadeOver { reach, level });
                continue;
            }
            unsaid.extend(under.cells(TOLD_CELL).filter_map(|cell| finds(&cell)));
        }
        let unsaid = TileWindow::joined(unsaid);
        made.extend(unsaid.iter().map(|window| MadeOver {
            reach: self.ground_under(below, window),
            level,
        }));
        unsaid
    }

    /// The values of `level` made of any of those of the level above within `over`.
    fn made_of(&self, level: u8, over: &TileWindow) -> TileWindow {
        let (last_column, last_row) = self.last_at(level);
        // Each is made of the four of the level above round it each way: from one before the one
        // it lies on to two past it.
        let along = |over: &std::ops::Range<u32>, last: u32| {
            let first = over.start.saturating_sub(2) << 1;
            first..((over.end + 1) << 1).min(last + 1).max(first)
        };
        TileWindow {
            columns: along(&over.columns, last_column),
            rows: along(&over.rows, last_row),
        }
    }

    /// The ground to read to tell what each of `made` makes otherwise, over what is `said`: at samples
    /// [`MADE_TOLD`] levels finer than the ones the ground is made of there, or as many finer as
    /// [`MOST_TOLD`] lets it. Ground laid over other ground is read once, as the one or with it.
    fn told_once(&self, made: impl Iterator<Item = MadeOver>, said: &[SaidOver]) -> Vec<ToldOver> {
        let mut read: BTreeMap<u8, Vec<Rect<Meters>>> = BTreeMap::new();
        for over in made {
            let Some(reach) = over.reach.intersection(&self.held_rect()) else {
                continue;
            };
            let finest = over.level.saturating_sub(MADE_TOLD);
            let level = (finest..over.level).find(|&level| {
                let spacing = TileKey::spacing(level).0;
                reach.size.width / spacing * (reach.size.height / spacing) <= MOST_TOLD
            });
            join(read.entry(level.unwrap_or(over.level)).or_default(), reach);
        }
        let mut told: Vec<ToldOver> = Vec::new();
        for (level, reaches) in read {
            // Close by, what finer levels than those samples make isn't seen in them.
            let past = MADE_REACH * TileKey::spacing(level).0;
            let finer = said.iter().filter(|said| said.level < level);
            let finer: Vec<Rect<Meters>> = finer.map(|said| said.on.inflate(past, past)).collect();
            for reach in reaches {
                if told.iter().any(|finer| finer.reach.contains_rect(&reach)) {
                    continue;
                }
                let beside = finer.iter().filter_map(|on| on.intersection(&reach));
                told.push(ToldOver {
                    reach,
                    level,
                    beside: beside.collect(),
                });
            }
        }
        told
    }

    /// The ground in `told` this ground reads otherwise than `was` does, as far as it is read to
    /// tell, and as far round each sample that differs as ground is made of it.
    fn made_otherwise(&self, was: &GroundGrid<T>, told: &ToldOver) -> Vec<Rect<Meters>> {
        let ToldOver {
            reach,
            level,
            beside,
        } = told;
        let level = *level;
        let spacing = TileKey::spacing(level).0;
        let (last_x, last_y) = self.last_at(level);
        let along = |low: f64, high: f64, origin: f64, last: u32| {
            let first = ((low - origin) / spacing).floor().max(0.0) as u32;
            let end = ((high - origin) / spacing).ceil().max(0.0) as u32;
            (first.min(last), end.min(last) + 1)
        };
        let (left, right) = along(reach.min_x(), reach.max_x(), GROUND_ORIGIN.x, last_x);
        let (upper, lower) = along(reach.min_y(), reach.max_y(), GROUND_ORIGIN.y, last_y);
        let (columns, rows) = (right - left, lower - upper);
        let first = (i64::from(left), i64::from(upper));
        let [now, before] = [self, was].map(|ground| ground.block_at(level, first, columns, rows));
        let differs = |column: u32, row: u32| {
            let at = (row * columns + column) as usize;
            now[at] != before[at]
        };
        let cells = (0..rows.div_ceil(TOLD_CELL)).flat_map(|row| {
            (0..columns.div_ceil(TOLD_CELL)).map(move |column| {
                let along = |cell: u32, count: u32| {
                    let first = cell * TOLD_CELL;
                    first..(first + TOLD_CELL).min(count)
                };
                TileWindow {
                    columns: along(column, columns),
                    rows: along(row, rows),
                }
            })
        });
        let past = if level == 0 {
            0.0
        } else {
            MADE_REACH * spacing
        };
        let ground = |window: &TileWindow| {
            let corner = Pos::new(
                GROUND_ORIGIN.x + f64::from(left + window.columns.start) * spacing,
                GROUND_ORIGIN.y + f64::from(upper + window.rows.start) * spacing,
            );
            let size = Size::new(
                window.columns.len() as f64 * spacing,
                window.rows.len() as f64 * spacing,
            );
            Rect::new(corner, size).inflate(past, past)
        };
        let apart = TileWindow::joined(cells.filter_map(|cell| cell.around(differs)));
        (apart.iter().map(ground).chain(beside.iter().copied()))
            .filter_map(|on| on.intersection(&self.held_rect()))
            .collect()
    }

    /// Which tiles of `from`, an earlier load of this ground, read the same in this one, given
    /// each tile `alike` says the files of both say alike; none where the two differ in how many
    /// levels they have or in how rugged they are made, or where this ground holds the very memory
    /// `from` does, and so all it holds.
    pub fn kept_from(
        &self,
        from: &GroundGrid<T>,
        alike: impl Fn(TileKey) -> bool,
    ) -> Option<KeptGround<T>> {
        if from.top() != self.top() || Arc::ptr_eq(&self.cache, &from.cache) {
            return None;
        }
        self.relieved_from(from)?;
        let top = self.top();
        let changed: Vec<TileKey> = self
            .sources()
            .into_iter()
            .chain(from.sources())
            .filter(|&key| !alike(key))
            .collect();
        let differing = self.differing_among(from, &changed);
        let by_one: Vec<SaidOver> = (changed.iter())
            .flat_map(|&key| self.came_or_went(from, key))
            .collect();
        let read_apart = differing.reach();
        self.keep_differing(from, &read_apart);
        // What a tile worked out says is worked into the ground as it reads, made ground too:
        // what others say is their own.
        let worked: Vec<Rect<Meters>> = (changed.iter())
            .filter(|&&key| self.worked_at(key).is_some() || from.worked_at(key).is_some())
            .map(|key| key.whole_rect())
            .collect();
        let remade = differing.made.iter().map(|over| over.reach);
        let remade = remade
            .flat_map(|reach| (worked.iter()).filter_map(move |tile| reach.intersection(tile)));
        let mut said_apart = Vec::new();
        (differing.said.iter().map(|over| over.on))
            .chain(remade)
            .chain(differing.beyond.iter().copied())
            .chain(by_one.iter().map(|over| over.on))
            .for_each(|rect| join(&mut said_apart, rect));
        let made = self.made_over(from, &by_one).into_iter();
        let drawn_apart = (read_apart.iter().copied())
            .chain(made.map(|made| made.reach))
            .chain(by_one.iter().map(|over| over.on))
            .collect();
        let mut tainted = over(changed.iter().copied(), top);
        tainted.extend(changed);
        Some(KeptGround {
            tainted,
            differing,
            read_apart,
            said_apart,
            drawn_apart,
            past_ends: self.past_ends(from),
            made_since: Arc::default(),
            top,
            from: from.clone(),
        })
    }

    /// Which heights come out otherwise in this ground than in `was` by their limits: none where
    /// their reliefs may have more than those come out otherwise.
    fn relieved_from(&self, was: &GroundGrid<T>) -> Option<Relieved<T>> {
        Relieved::between(self.relief, was.relief)
    }

    /// The ground under what this ground made or worked out that comes out otherwise by
    /// `relieved`, and what tells what it makes of that from now on.
    fn beyond(&self, relieved: Relieved<T>) -> (Vec<Rect<Meters>>, Watching<T>) {
        let (beyond, watching) = self.made_heights.watched(&relieved);
        (self.beyond_under(&beyond), watching)
    }

    /// The ground that reads otherwise where `beyond` comes out so, with what is made of the levels
    /// over it where they may say it.
    fn beyond_under(&self, beyond: &[Beyond]) -> Vec<Rect<Meters>> {
        let mut under: BTreeMap<(u8, bool), Vec<Rect<Meters>>> = BTreeMap::new();
        for beyond in beyond {
            if let Some(on) = (self.ground_beyond(beyond)).intersection(&self.held_rect()) {
                let level = beyond.patch.level;
                join(under.entry((level, beyond.worked)).or_default(), on);
            }
        }
        let mut reaches = Vec::new();
        for ((level, worked), under) in under {
            for on in under {
                let made = worked.then(|| self.made_at_most(SaidOver { on, level }));
                join(
                    &mut reaches,
                    made.flatten().map_or(on, |made| made.union(&on)),
                );
            }
        }
        reaches
    }

    /// The ground under the values of `beyond`, and as far as ground is made of them.
    fn ground_beyond(&self, beyond: &Beyond) -> Rect<Meters> {
        let (level, window) = (beyond.patch.level, &beyond.window);
        let spacing = TileKey::spacing(level).0;
        let past = match level {
            0 => 0.0,
            _ => MADE_REACH * spacing,
        };
        let first = beyond.patch.first();
        let corner = Pos::new(
            GROUND_ORIGIN.x + f64::from(first.0 + window.columns.start) * spacing,
            GROUND_ORIGIN.y + f64::from(first.1 + window.rows.start) * spacing,
        );
        let size = Size::new(
            window.columns.len() as f64 * spacing,
            window.rows.len() as f64 * spacing,
        );
        Rect::new(corner, size).inflate(past, past)
    }

    /// Notes what the tile at `key` was worked out as within `window`.
    pub(super) fn note_worked(
        &self,
        key: TileKey,
        window: &TileWindow,
        value: impl Fn(u32, u32) -> T,
    ) {
        if T::limits(self.relief).is_none() {
            return;
        }
        let values: Vec<T> = (window.rows.clone())
            .flat_map(|row| window.columns.clone().map(move |column| (column, row)))
            .map(|(column, row)| value(column, row))
            .collect();
        let first = (
            key.column * TILE_PIXELS + window.columns.start,
            key.row * TILE_PIXELS + window.rows.start,
        );
        let columns = window.columns.len() as u32;
        (self.made_heights).note(key.level, first, columns, &values, Came::Worked);
    }

    /// The ground that lies past the end of the smaller of this ground and `was`, or is made of
    /// what does: a level's last values stand for all that lies past them. None where the two
    /// are of one size, and all of it where one has levels the other hasn't.
    fn past_ends(&self, was: &GroundGrid<T>) -> Vec<Rect<Meters>> {
        if self.size == was.size {
            return Vec::new();
        }
        let held = self.top_key().whole_rect();
        if self.top() != was.top() {
            return vec![held.union(&was.top_key().whole_rect())];
        }
        let (now, before) = (self.size.meters(), was.size.meters());
        let ends = |level: u8| {
            let past = MADE_REACH * TileKey::spacing(level).0;
            let along = |now: u32, was: u32| {
                (now != was).then(|| f64::from(now.min(was)) * TileKey::side(level).0 - past)
            };
            let (across, down) = self.size.tiles_at(level);
            let (was_across, was_down) = was.size.tiles_at(level);
            (along(across, was_across), along(down, was_down))
        };
        let shorter = |now: f64, was: f64| (now != was).then(|| now.min(was));
        let sizes = (
            shorter(now.width, before.width),
            shorter(now.height, before.height),
        );
        let mut past = Vec::new();
        for (across, down) in (0..=self.top()).map(ends).chain([sizes]) {
            let right = across.map(|across| {
                let corner = Pos::new(held.min_x() + across.max(0.0), held.min_y());
                Rect::from_points([corner, Pos::new(held.max_x(), held.max_y())])
            });
            let lower = down.map(|down| {
                let corner = Pos::new(held.min_x(), held.min_y() + down.max(0.0));
                Rect::from_points([corner, Pos::new(held.max_x(), held.max_y())])
            });
            (right.into_iter().chain(lower)).for_each(|rect| join(&mut past, rect));
        }
        past
    }

    /// The tile at `key` as its PNG, none where no file nor edit says anything of it.
    pub fn encode_tile(&self, key: TileKey) -> Result<Option<Arc<[u8]>>, ContentProblem> {
        Ok(self.tile_to_write(key)?.map(|encode| encode()))
    }

    /// What makes the tile at `key` as its PNG, none where no file nor edit says anything of it:
    /// an edit is made into one only once that is asked for, and a file is read here, so one that
    /// doesn't read is told before anything is written.
    pub fn tile_to_write(&self, key: TileKey) -> Result<Option<TileEncode>, ContentProblem> {
        if let Some(problem) = self.unread.get(&key) {
            return Err(problem.clone());
        }
        if let Some(tile) = self.edits.get(&key).cloned() {
            let ground = self.clone();
            return Ok(Some(Box::new(move || {
                let png = tile.png();
                ground.wrote(&tile, &png);
                png
            })));
        }
        let Some(source) = self.stored.get(&key) else {
            return Ok(None);
        };
        let png: Arc<[u8]> = source.png()?.into();
        Ok(Some(Box::new(move || png.clone())))
    }

    /// Takes into memory the edits the grounds of the process wrote this one's files from, and
    /// what those grounds read and worked out wherever both read from the same sources: a ground
    /// loaded from the files an edit was just written to starts with all the edited ground held
    /// of it, so nothing of the edit is decoded or worked out a second time.
    pub fn take_in_written(&self) {
        let mut writers: Vec<GroundGrid<T>> = Vec::new();
        let mut tiles: Vec<(TileKey, Arc<Tile<T>>)> = Vec::new();
        if written().is_empty() && !self.stored.values().any(TileSource::held_in_memory) {
            return;
        }
        // Telling a version may write the edit it is of, which files itself among the written.
        let versions: Vec<(TileKey, FileVersion)> = (self.stored.iter())
            .filter_map(|(&key, part)| Some((key, part.version()?)))
            .collect();
        {
            let written = written();
            for (key, version) in versions {
                let Some(written) = written.get(&(TypeId::of::<T>(), version)) else {
                    continue;
                };
                if let Some(tile) = written.tile.upgrade()
                    && !self.over_said.contains(&key)
                {
                    let tile = tile
                        .downcast::<Tile<T>>()
                        .expect("an edit written as the type it is filed under");
                    tiles.push((key, tile));
                }
                let writer = written
                    .by
                    .downcast_ref::<WeakGround<T>>()
                    .and_then(WeakGround::upgrade);
                if let Some(writer) = writer
                    && !writers
                        .iter()
                        .any(|known| Arc::ptr_eq(&known.cache, &writer.cache))
                {
                    writers.push(writer);
                }
            }
        }
        for (key, tile) in tiles {
            self.said.insert(key, tile);
        }
        for writer in writers {
            if let Some(kept) = self.kept_from(&writer, |key| self.same_source(&writer, key)) {
                self.take_in(&kept);
            }
        }
    }

    /// How much memory a copy of this ground keeps that nothing else may let go of: its edits, its
    /// coarsest level, and what it goes on from of an earlier load.
    pub fn kept_bytes(&self) -> Bytes {
        let edits: u64 = self.edits.values().map(|tile| tile.bytes()).sum();
        let top = u64::from(TILE_PIXELS).pow(2) * size_of::<T>() as u64;
        let lent = [&self.earlier.said, &self.earlier.drawn];
        let lent: u64 = (lent.into_iter())
            .map(|lent| lock(lent).values().map(WorkedEarlier::bytes).sum::<u64>())
            .sum();
        let worked = (self.stored.values())
            .filter_map(|source| match source {
                TileSource::Worked(tile) => lock(&tile.earlier).as_ref().map(WorkedEarlier::bytes),
                TileSource::File(_) => None,
            })
            .sum::<u64>();
        Bytes(edits + top + lent + worked)
    }

    /// Whether `other` reads the very files and edits this ground does, as a copy of it does.
    pub fn shares_sources(&self, other: &GroundGrid<T>) -> bool {
        Arc::ptr_eq(&self.stored, &other.stored) && Arc::ptr_eq(&self.edits, &other.edits)
    }

    /// Whether this ground says just what `other` does, tile for tile, by the same files and edits.
    pub fn says_as(&self, other: &GroundGrid<T>) -> bool {
        if self.relief == other.relief
            && Arc::ptr_eq(&self.edits, &other.edits)
            && Arc::ptr_eq(&self.stored, &other.stored)
        {
            return true;
        }
        self.size == other.size
            && self.relief == other.relief
            && (self.written_since(other).into_iter()).all(|key| self.same_source(other, key))
    }

    /// Whether the tile at `key` changed from `before`'s: the files of the two differ.
    pub fn changed(&self, before: &GroundGrid<T>, key: TileKey) -> bool {
        match (self.edits.get(&key), before.edits.get(&key)) {
            (Some(now), Some(was)) => now != was,
            (Some(_), None) | (None, Some(_)) => !self.same_source(before, key),
            (None, None) => (self.says(key) || before.says(key)) && !self.same_source(before, key),
        }
    }

    /// The ground under the values the tile at `key` may say otherwise than it does in `was`, and
    /// under what is made from them at the levels below. A tile worked out is not worked out for
    /// it: it says otherwise only where its files do and where its worker works out otherwise.
    fn differs_under(&self, was: &GroundGrid<T>, key: TileKey) -> Vec<Rect<Meters>> {
        let (worked, files) = self.layers_apart(was, key);
        let bounds = self.held_rect();
        let past = MADE_REACH * TileKey::spacing(key.level).0;
        let tile = key.whole_rect().inflate(past, past);
        let mut under: Vec<Rect<Meters>> = Vec::new();
        let layered = !worked.is_empty();
        for layer in worked {
            let apart = layer.apart(key);
            let near = apart.iter().filter_map(|rect| {
                let read = rect.inflate(past, past).intersection(&tile)?;
                read.intersection(&bounds)
            });
            under.extend(near);
        }
        if let Some([now, was]) = files {
            under.extend(now.said_apart_under(was, key));
            // What the files alone leave to the level above may read as before by themselves, and
            // otherwise under what is worked into that level.
            if layered && !now.says_like(was, key) {
                let said = now.said_by_one(was, key).into_iter();
                under.extend(said.filter_map(|on| on.inflate(past, past).intersection(&bounds)));
            }
        }
        under
    }

    /// The part of `within` where the coarse tile at `key`, worked out in this ground or in `was`,
    /// comes out otherwise in the two: worked out to tell, where that takes a few values, since each
    /// of them lies under a wide stretch of the ground made from it.
    fn worked_apart_in(
        &self,
        was: &GroundGrid<T>,
        key: TileKey,
        within: Rect<Meters>,
    ) -> Option<Rect<Meters>> {
        let worked = [self, was].map(|ground| ground.worked_at(key));
        if key.level == 0 || worked.iter().all(Option::is_none) {
            return Some(within);
        }
        let window = TileWindow::over::<T>(key, &[within])?;
        if window.columns.len() * window.rows.len() > FEW_VALUES {
            return Some(within);
        }
        let says = |ground: &GroundGrid<T>, worked: Option<&Arc<WorkedGround<T>>>| match worked {
            Some(worked) => {
                let said = worked.files.said_of(key).ok()?;
                Some(worked.worker.work_out(key, said, &window))
            }
            None => ground.said_of(key).ok(),
        };
        let (Some(now), Some(before)) = (says(self, worked[0]), says(was, worked[1])) else {
            return Some(within);
        };
        let side = Tile::<T>::SIDE;
        let differs = window.around(|column, row| {
            let at = (row * side + column) as usize;
            now[at] != before[at]
        })?;
        let past = MADE_REACH * TileKey::spacing(key.level).0;
        (differs.ground(key).inflate(past, past)).intersection(&self.held_rect())
    }

    /// What works the tile at `key` out over the files in this ground and in `was`, from the last
    /// worked in down, and the grounds under them where those say the tile otherwise.
    fn layers_apart<'a>(
        &'a self,
        was: &'a GroundGrid<T>,
        key: TileKey,
    ) -> (Vec<LayerApart<'a, T>>, Option<[&'a GroundGrid<T>; 2]>) {
        let (mut now, mut before) = (self, was);
        let mut layers = Vec::new();
        loop {
            let layer = match (now.worked_at(key), before.worked_at(key)) {
                (None, None) => break,
                (Some(worked), None) => LayerApart::One(worked),
                (None, Some(worked)) => LayerApart::One(worked),
                (Some(worked), Some(was)) => LayerApart::Both(worked, was),
            };
            now = now.worked_at(key).map_or(now, |worked| &worked.files);
            before = before.worked_at(key).map_or(before, |worked| &worked.files);
            layers.push(layer);
        }
        let changed = layers.is_empty() || now.changed(before, key);
        (layers, changed.then_some([now, before]))
    }

    /// Whether [`GroundGrid::differing`] tells all that the tile at `key` says otherwise than in
    /// `was`: not of one that only one of the two says whole, of which it tells what reads
    /// otherwise alone.
    fn says_like(&self, was: &GroundGrid<T>, key: TileKey) -> bool {
        match (self.worked_at(key), was.worked_at(key)) {
            (Some(now), Some(was)) => match (now.worker.says_all(), was.worker.says_all()) {
                (true, true) => true,
                (false, false) => now.files.says_like(&was.files, key),
                _ => false,
            },
            (Some(now), None) if !now.worker.says_all() => now.files.says_like(was, key),
            (None, Some(was)) if !was.worker.says_all() => self.says_like(&was.files, key),
            (None, None) => {
                let sayer = match (self.says(key), was.says(key)) {
                    (true, false) => self,
                    (false, true) => was,
                    _ => return true,
                };
                (sayer.base_kept(key)).is_ok_and(|said| said.is_none_or(|said| !said.is_said()))
            }
            _ => false,
        }
    }

    /// The values that only one of this ground and `was` says of the tile at `key`, though both
    /// may read them the same, told as said of the level under theirs: a level over them says
    /// them, their own does so for the ground made beside them.
    fn came_or_went(&self, was: &GroundGrid<T>, key: TileKey) -> Vec<SaidOver> {
        if self.says_like(was, key) {
            return Vec::new();
        }
        let level = key.level.saturating_sub(1);
        let by_one = self.said_by_one(was, key).into_iter();
        by_one.map(|on| SaidOver { on, level }).collect()
    }

    /// The ground under the values of the tile at `key` that only one of this ground and `was`
    /// says, where [`GroundGrid::says_like`] tells there are any: all of the tile's where that
    /// can't be told.
    fn said_by_one(&self, was: &GroundGrid<T>, key: TileKey) -> Vec<Rect<Meters>> {
        let sayer = match (self.says(key), was.says(key)) {
            (true, false) => self,
            (false, true) => was,
            _ => return vec![key.whole_rect()],
        };
        if sayer.worked_at(key).is_some() {
            return vec![key.whole_rect()];
        }
        match sayer.base_kept(key) {
            Ok(Some(tile)) => (Tile::filled(T::UNSAID).apart_from(&tile).iter())
                .map(|window| window.ground(key))
                .collect(),
            _ => vec![key.whole_rect()],
        }
    }

    /// What works the tile at `key` out, where that is what says it.
    fn worked_at(&self, key: TileKey) -> Option<&Arc<WorkedGround<T>>> {
        if self.edits.contains_key(&key) {
            return None;
        }
        match self.stored.get(&key)? {
            TileSource::Worked(tile) => Some(&tile.ground),
            TileSource::File(_) => None,
        }
    }

    /// The ground under the values the files or edits of the tile at `key` say otherwise than
    /// those of `was`, with what is made from them: none where both say the same, and all the
    /// tile's ground where either doesn't read.
    fn said_apart_under(&self, was: &GroundGrid<T>, key: TileKey) -> Vec<Rect<Meters>> {
        if let Some(known) = self.found_from(was, |found| found.under.get(&key).cloned()) {
            return known;
        }
        let under = self.said_apart_found(was, key);
        self.find_from(was, |found| {
            found.under.insert(key, under.clone());
        });
        under
    }

    /// What `of` tells of what this ground was found to say and read otherwise than `was`.
    fn found_from<R>(
        &self,
        was: &GroundGrid<T>,
        of: impl FnOnce(&FoundApart<T>) -> Option<R>,
    ) -> Option<R> {
        let between = [self, was].map(SaysAs::of);
        let found = lock(&self.found_apart);
        of(found.iter().find(|found| found.between == between)?)
    }

    /// Has `find` add to what this ground was found to say and read otherwise than `was`.
    fn find_from(&self, was: &GroundGrid<T>, find: impl FnOnce(&mut FoundApart<T>)) {
        let between = [self, was].map(SaysAs::of);
        let mut found = lock(&self.found_apart);
        found.retain(|found| found.between.iter().all(SaysAs::stands));
        if let Some(found) = found.iter_mut().find(|found| found.between == between) {
            return find(found);
        }
        let mut first = FoundApart {
            between,
            under: HashMap::new(),
            differing: None,
            read: None,
            painted: None,
        };
        find(&mut first);
        found.push(first);
    }

    fn said_apart_found(&self, was: &GroundGrid<T>, key: TileKey) -> Vec<Rect<Meters>> {
        let Ok(told) = self.told_apart(was, key) else {
            return vec![key.whole_rect()];
        };
        let Some([now, before]) = told else {
            return Vec::new();
        };
        let apart = now.apart_from(&before);
        // Both say it, by versions known to differ: what reads alike all the same may be one file
        // read for both, written over since the first was loaded.
        if apart.is_empty() && self.says(key) && was.says(key) {
            return vec![key.whole_rect()];
        }
        let past = MADE_REACH * TileKey::spacing(key.level).0;
        (apart.iter())
            .map(|window| window.ground(key).inflate(past, past))
            .filter_map(|under| under.intersection(&self.held_rect()))
            .collect()
    }

    /// What tells the tile at `key` apart from the one in `was`: what each says of it, or where one
    /// alone says anything, that beside nothing said. One said whole tells more than what changed,
    /// as most of it says what the level above makes there unsaid, so all each holds is compared.
    /// None where neither says anything.
    fn told_apart(
        &self,
        was: &GroundGrid<T>,
        key: TileKey,
    ) -> Result<Option<[Arc<Tile<T>>; 2]>, ContentProblem> {
        // What is in memory is read here: a thread that hands it to a busy pool waits for the pool.
        let (now, before) = if self.base_at_hand(key) && was.base_at_hand(key) {
            (self.base_kept(key), was.base_kept(key))
        } else {
            rayon::join(|| self.base_kept(key), || was.base_kept(key))
        };
        let unsaid = || Arc::new(Tile::filled(T::UNSAID));
        Ok(match (now?, before?) {
            (None, None) => None,
            (Some(now), Some(before)) => Some([now, before]),
            (Some(now), None) if !now.is_said() => Some([now, unsaid()]),
            (None, Some(before)) if !before.is_said() => Some([unsaid(), before]),
            _ => {
                let (now, before) = if self.cache.contains(key) && was.cache.contains(key) {
                    (self.resolve(key), was.resolve(key))
                } else {
                    rayon::join(|| self.resolve(key), || was.resolve(key))
                };
                Some([now?, before?])
            }
        })
    }

    /// The ground outside which this ground reads as `before` does: under what its tiles say
    /// otherwise, as their files and edits say, and as far as ground may be made of that. Within
    /// a tile only what lies under the values that differ, so an edit reaches as far as it
    /// changed the ground rather than as far as the tiles it lies on do.
    pub fn differing(&self, before: &GroundGrid<T>) -> Vec<Rect<Meters>> {
        if let Some(known) = self.found_from(before, |found| found.differing.clone()) {
            return known;
        }
        let reach = (self.differing_among(before, &self.changed_from(before))).reach();
        self.keep_differing(before, &reach);
        reach
    }

    /// Has [`GroundGrid::differing`] tell `reach` for as long as the two stand: not where their limits
    /// differ, which make more of `before` otherwise as it goes on being read.
    fn keep_differing(&self, before: &GroundGrid<T>, reach: &[Rect<Meters>]) {
        let relieved = self.relieved_from(before);
        if relieved.is_some_and(|relieved| !relieved.any()) {
            self.find_from(before, |found| found.differing = Some(reach.to_vec()));
        }
    }

    /// What this ground's tiles at `keys` say otherwise than `before`'s, and where ground is made
    /// of that.
    fn differing_among(&self, before: &GroundGrid<T>, keys: &[TileKey]) -> Differing<T> {
        // Tiles share their workers, so where those work out otherwise is found once for all of
        // them, before threads that would each find it.
        let mut made_on: Vec<([usize; 2], Differing<T>)> = Vec::new();
        for &key in keys {
            for layer in self.layers_apart(before, key).0 {
                if let LayerApart::Both(..) = layer {
                    layer.apart(key);
                }
                if let Some((between, now, was)) = layer.read_whole()
                    && made_on.iter().all(|(known, _)| *known != between)
                {
                    made_on.push((between, now.differing_among(was, &now.changed_from(was))));
                }
            }
        }
        let under = |key: &TileKey| {
            let apart = (self.differs_under(before, *key).into_iter())
                .filter_map(|apart| self.worked_apart_in(before, *key, apart));
            // A tile worked out whole reads what its files say and make there.
            let (layers, _) = self.layers_apart(before, *key);
            let on = key.whole_rect();
            let read = (layers.iter())
                .filter_map(LayerApart::read_whole)
                .filter_map(|(between, ..)| made_on.iter().find(|(known, _)| *known == between))
                .flat_map(|(_, differing)| {
                    let said = differing.said.iter().map(|over| over.on);
                    said.chain(differing.beyond.iter().copied())
                })
                .filter_map(|under| under.intersection(&on));
            let mut said = Vec::new();
            (apart.chain(read)).for_each(|rect| join(&mut said, rect));
            let level = key.level;
            let said = said.into_iter().map(|on| SaidOver { on, level });
            let said: Vec<SaidOver> = said.collect();
            let by_one = if T::MADE_BY_READING {
                Vec::new()
            } else {
                self.came_or_went(before, *key)
            };
            (said, by_one)
        };
        let told: Vec<(Vec<SaidOver>, Vec<SaidOver>)> =
            if keys.iter().all(|&key| self.compares_at_hand(before, key)) {
                keys.iter().map(under).collect()
            } else {
                keys.par_iter().map(under).collect()
            };
        let mut differing = Differing::default();
        let past_ends = self.past_ends(before).into_iter();
        (differing.said).extend(past_ends.map(|on| SaidOver { on, level: 0 }));
        match self.relieved_from(before) {
            Some(relieved) => {
                (differing.beyond, differing.watching) = before.beyond(relieved);
            }
            None => (differing.said).push(SaidOver {
                on: self.held_rect(),
                level: 0,
            }),
        }
        for (said, by_one) in told {
            differing.over.extend(said.iter().chain(&by_one));
            differing.said.extend(said);
        }
        differing.made = self.made_over(before, &differing.over);
        // What the files under a worked tile make otherwise, it reads.
        for (_, files) in made_on {
            differing.over.extend(files.over);
            differing.made.extend(files.made);
            differing.beyond.extend(files.beyond);
        }
        differing
    }

    /// Whether [`GroundGrid::differing`] has been told already, or tells without comparing anything.
    pub fn told_differing(&self, before: &GroundGrid<T>) -> bool {
        (self.found_from(before, |found| found.differing.as_ref().map(|_| ()))).is_some()
            || (self.size == before.size
                && self.relief == before.relief
                && self.changed_from(before).is_empty())
    }

    /// Whether what tells the tile at `key` apart is in memory, so nothing is decoded or worked out.
    fn compares_at_hand(&self, before: &GroundGrid<T>, key: TileKey) -> bool {
        let (layers, files) = self.layers_apart(before, key);
        if !layers.iter().all(LayerApart::at_hand) {
            return false;
        }
        let innermost = |ground: &GroundGrid<T>| {
            (ground.worked_at(key)).is_none_or(|worked| worked.files.base_at_hand(key))
        };
        if key.level > 0 && !layers.is_empty() && !(innermost(self) && innermost(before)) {
            return false;
        }
        let Some([now, before]) = files else {
            return true;
        };
        let mut sayers = [now, before].into_iter().filter(|ground| ground.says(key));
        let (first, second) = (sayers.next(), sayers.next());
        let at_hand =
            |sayer: Option<&GroundGrid<T>>| sayer.is_none_or(|sayer| sayer.base_at_hand(key));
        let told = at_hand(first) && at_hand(second);
        let said_whole = |sayer: &GroundGrid<T>| {
            let said = sayer.base_kept(key);
            said.is_ok_and(|said| said.is_some_and(|said| said.is_said()))
        };
        let whole = told && second.is_none() && first.is_some_and(said_whole);
        told && (!whole || (now.cache.contains(key) && before.cache.contains(key)))
    }

    /// The tiles whose files or edits differ from `before`'s.
    fn changed_from(&self, before: &GroundGrid<T>) -> Vec<TileKey> {
        (self.written_since(before).into_iter())
            .filter(|&key| self.changed(before, key))
            .collect()
    }

    /// The tiles only one of this ground and `before` was given as it has them, by a file or an
    /// edit: every other tile the two share.
    fn written_since(&self, before: &GroundGrid<T>) -> BTreeSet<TileKey> {
        let mut keys = given_since(&self.edits, &before.edits);
        keys.append(&mut given_since(&self.stored, &before.stored));
        keys
    }

    /// Checks the files of the tiles at `keys`, keeping none of what it reads: each that doesn't
    /// decode, or holds a value outside the relief, is refused.
    pub fn check(&self, keys: &[TileKey]) -> TilesChecked {
        let refused = keys
            .par_iter()
            .filter_map(|&key| self.check_tile(key).err().map(|problem| (key, problem)))
            .collect();
        TilesChecked { refused }
    }

    /// The pairs of tiles beside each other that files or edits hold, one of them `among`, whose
    /// shared edge says two things: only samples share their edges.
    pub fn seams_apart(&self, among: impl Fn(TileKey) -> bool + Sync) -> Vec<(TileKey, TileKey)> {
        if !T::SAMPLED {
            return Vec::new();
        }
        let sources = self.sources();
        let mut beside: Vec<(TileKey, TileKey, bool)> = Vec::new();
        for &key in &sources {
            let east = TileKey {
                column: key.column + 1,
                ..key
            };
            let south = TileKey {
                row: key.row + 1,
                ..key
            };
            for (next, is_east) in [(east, true), (south, false)] {
                if sources.contains(&next) && (among(key) || among(next)) {
                    beside.push((key, next, is_east));
                }
            }
        }
        let last = Tile::<T>::SIDE - 1;
        beside
            .into_par_iter()
            .filter(|&(key, next, is_east)| {
                let (Ok(Some(tile)), Ok(Some(other))) = (self.base(key), self.base(next)) else {
                    return false;
                };
                (0..=last).any(|along| {
                    let (mine, theirs) = if is_east {
                        (tile.at(last, along), other.at(0, along))
                    } else {
                        (tile.at(along, last), other.at(along, 0))
                    };
                    mine != theirs && mine != T::UNSAID && theirs != T::UNSAID
                })
            })
            .map(|(key, next, _)| (key, next))
            .collect()
    }

    /// Which values the tile at `key` holds now: the same version only while they are the same
    /// values, in memory or let go of and read in again; none for a tile not read since it last
    /// changed.
    pub fn version_of(&self, key: TileKey) -> TileVersion {
        TileVersion(self.cache.revision(key).unwrap_or(0))
    }

    pub fn version(&self, at: TileAt) -> TileVersion {
        self.version_of(at.key())
    }

    /// The values of the tile at `key`, read into memory from its file or made from the level
    /// above where it isn't there, `TILE_PIXELS` across and down, and one more for samples.
    pub fn tile_values(&self, key: TileKey) -> Result<Arc<[T]>, ContentProblem> {
        self.resolve(key).map(|tile| Arc::from(tile.values()))
    }

    /// The `columns` × `rows` values of `level` from `first`, row by row, which may begin before
    /// the level does: each the nearest within the level, as its files and edits say it and made
    /// from the level above where they say nothing, with which of them were made. What nothing
    /// says where a file doesn't load.
    pub(super) fn window(
        &self,
        level: u8,
        first: (i64, i64),
        columns: u32,
        rows: u32,
    ) -> GroundWindow<T> {
        debug_assert!(
            self.was_asked(level, first, columns, rows),
            "{first:?} was never asked for"
        );
        match self.window_at(level, first, columns, rows, true) {
            Ok(window) => window,
            Err(problem) => {
                warn!("ground of level {level} doesn't load: {problem}");
                let count = (columns * rows) as usize;
                GroundWindow {
                    columns,
                    values: vec![T::BLANK; count],
                    made: vec![false; count],
                }
            }
        }
    }

    /// The values [`GroundGrid::window`] reads, alone.
    pub(super) fn block_at(&self, level: u8, first: (i64, i64), columns: u32, rows: u32) -> Vec<T> {
        debug_assert!(
            self.was_asked(level, first, columns, rows),
            "{first:?} was never asked for"
        );
        match self.window_at(level, first, columns, rows, false) {
            Ok(window) => window.values,
            Err(problem) => {
                warn!("ground of level {level} doesn't load: {problem}");
                vec![T::BLANK; (columns * rows) as usize]
            }
        }
    }

    /// The values [`GroundGrid::block_at`] reads, through the blocks kept at hand: what one
    /// reader works out of the ground the next finds there, where `block_at` makes anew, from
    /// the top level down, whatever no file says.
    pub(super) fn block_kept(
        &self,
        level: u8,
        first: (i64, i64),
        columns: u32,
        rows: u32,
    ) -> Vec<T> {
        debug_assert!(
            self.was_asked(level, first, columns, rows),
            "{first:?} was never asked for"
        );
        let (last_x, last_y) = self.last_at(level);
        let clamp = |at: i64, last: u32| at.clamp(0, i64::from(last)) as u32;
        let blocks = self.blocks_at(level);
        // A sample on the seam of two blocks is read from the one the rest of the stretch lies
        // in, so a stretch that ends on a seam works out no block for that one line.
        let (from_x, from_y) = (clamp(first.0, last_x), clamp(first.1, last_y));
        let on_seam =
            |at: u32, from: u32| u32::from(T::SAMPLED && at > from && at & (BLOCK_PIXELS - 1) == 0);
        let mut held: Option<(BlockKey, Arc<Block<T>>)> = None;
        let mut values = Vec::with_capacity(columns as usize * rows as usize);
        for row in 0..rows {
            let y = clamp(first.1 + i64::from(row), last_y);
            let seam_y = on_seam(y, from_y);
            for column in 0..columns {
                let x = clamp(first.0 + i64::from(column), last_x);
                let seam_x = on_seam(x, from_x);
                let (key, local_x, local_y) =
                    BlockKey::holding::<T>(level, (x - seam_x, y - seam_y), blocks);
                let (local_x, local_y) = (local_x + seam_x, local_y + seam_y);
                if held.as_ref().is_none_or(|(of, _)| *of != key) {
                    held = Some((key, self.block_of(key)));
                }
                let (_, block) = held.as_ref().expect("the block just held");
                values.push(block.at(local_x, local_y));
            }
        }
        values
    }

    /// Whether [`GroundGrid::block_kept`] reads `stretch` from memory alone; what lacks is noted for
    /// [`GroundGrid::work_out_missed`].
    pub(super) fn is_at_hand(&self, stretch: Stretch) -> bool {
        let mut lies = true;
        for key in self.blocks_over(stretch) {
            if self.held_block(key).is_none() {
                self.miss(key);
                lies = false;
            }
        }
        lies
    }

    /// The blocks `stretch` reads, cut to the ground.
    fn blocks_over(&self, stretch: Stretch) -> impl Iterator<Item = BlockKey> + use<T> {
        let ((left, upper), (right, lower)) = self.ends_of(stretch);
        let blocks = self.blocks_at(stretch.level);
        let (low, ..) = BlockKey::holding::<T>(stretch.level, (left, upper), blocks);
        let (high, ..) = BlockKey::holding::<T>(stretch.level, (right, lower), blocks);
        (low.row..=high.row)
            .flat_map(move |row| (low.column..=high.column).map(move |column| (column, row)))
            .map(move |(column, row)| BlockKey { column, row, ..low })
    }

    /// The first and the last values `stretch` reads, cut to the ground.
    fn ends_of(&self, stretch: Stretch) -> ((u32, u32), (u32, u32)) {
        let (last_x, last_y) = self.last_at(stretch.level);
        let end = |(x, y): (i64, i64)| {
            (
                x.clamp(0, i64::from(last_x)) as u32,
                y.clamp(0, i64::from(last_y)) as u32,
            )
        };
        let last = (
            stretch.first.0 + i64::from(stretch.columns) - 1,
            stretch.first.1 + i64::from(stretch.rows) - 1,
        );
        (end(stretch.first), end(last))
    }

    /// Whether what the files and edits say of the tile at `key` is in memory, so reading it
    /// reads no file.
    pub fn is_read(&self, key: TileKey) -> bool {
        if self.over_said.contains(&key) {
            return self.said.contains(key);
        }
        self.edits.contains_key(&key) || !self.stored.contains_key(&key) || self.said.contains(key)
    }

    /// Reads what the files and edits say of the tile at `key` into memory, unless it is there
    /// already; refuses a file that isn't the tile's picture.
    pub fn read(&self, key: TileKey) -> Result<(), ContentProblem> {
        self.said_under(key).map(drop)
    }

    /// Holds the finest values of the ground within `rect` at hand, worked out where they
    /// aren't, through every age for as long as what this hands back lives: for whoever reads
    /// them a point at a time and can't wait for them to be worked out again.
    pub fn hold(&self, rect: Rect<Meters>) -> AgedHold {
        let hold = self.blocks.hold(self.blocks_within(rect));
        self.warm(rect);
        hold
    }

    /// Works out the finest values of the ground within `rect`, so whoever reads them a point at
    /// a time next reads them at once.
    pub fn warm(&self, rect: Rect<Meters>) {
        for key in self.blocks_within(rect) {
            self.block_of(key);
        }
    }

    /// Whether the finest values of all the ground within `rect` are at hand, so reading any of
    /// them a point at a time works nothing out.
    pub fn is_warm(&self, rect: Rect<Meters>) -> bool {
        self.blocks_within(rect)
            .all(|key| self.held_block(key).is_some())
    }

    /// What the ground keeps in memory now, besides what its edits say.
    pub fn held(&self) -> GroundHeld {
        GroundHeld {
            tiles: self.said.len() + self.cache.len(),
            blocks: self.blocks.len(),
            bytes: Bytes(self.said.bytes().0 + self.cache.bytes().0 + self.blocks.bytes().0),
        }
    }

    /// Reads the top tile into memory whole, for those who draw the ground a tile at a time.
    pub fn read_top(&self) -> Result<(), ContentProblem> {
        if self.top_read() {
            return Ok(());
        }
        self.say_under(vec![self.top_key()])?;
        self.resolve(self.top_key()).map(drop)
    }

    /// Works out what is said under the ground at each of `places`, for whoever is about to read
    /// it there a point at a time: the first such read works all of it out by itself, a tile
    /// after another.
    pub fn read_said_at(
        &self,
        places: impl IntoIterator<Item = Pos<Meters>>,
    ) -> Result<(), ContentProblem> {
        let over: HashSet<TileKey> = places
            .into_iter()
            .filter_map(|at| {
                let TileAt { column, row } = self.size.tile_at(at);
                self.said_over(TileKey {
                    level: 0,
                    column,
                    row,
                })
            })
            .collect();
        self.say_under(over.into_iter().collect())
    }

    /// Works out what is said within `rect` at `level` and at every level over it, for whoever is
    /// about to read it there or write to it: each tile read by itself works out what it needs a
    /// tile after another.
    pub fn read_said_within(&self, level: u8, rect: Rect<Meters>) -> Result<(), ContentProblem> {
        let keys = (level..=self.top()).flat_map(|level| self.size.keys_within(level, rect));
        self.say_under(keys.collect())
    }

    /// Writes into this ground what `worker` makes of it on the finest tiles within `reached`.
    pub fn write_worked(&mut self, worker: &dyn TileWorker<T>, reached: &[Rect<Meters>]) {
        let keys: BTreeSet<TileKey> = (reached.iter())
            .flat_map(|rect| self.size.keys_within(0, *rect))
            .collect();
        for key in keys {
            let Some(window) = TileWindow::over::<T>(key, reached) else {
                continue;
            };
            let side = Tile::<T>::SIDE;
            let (columns, rows) = (window.columns.len() as u32, window.rows.len() as u32);
            let first = (
                key.column * TILE_PIXELS + window.columns.start,
                key.row * TILE_PIXELS + window.rows.start,
            );
            let from = (i64::from(first.0), i64::from(first.1));
            let before = self.block_at(0, from, columns, rows);
            let mut said = vec![T::UNSAID; (side * side) as usize];
            for (at, &value) in window.places(side).zip(&before) {
                said[at] = value;
            }
            let worked = worker.work_out(key, said, &window);
            let after: Vec<T> = window.places(side).map(|at| worked[at]).collect();
            if before == after {
                continue;
            }
            self.put_block(0, first, columns, rows, |column, row| {
                let (column, row) = (column.checked_sub(first.0)?, row.checked_sub(first.1)?);
                let at =
                    (column < columns && row < rows).then(|| (row * columns + column) as usize)?;
                (before[at] != after[at]).then_some(after[at])
            });
        }
    }

    /// The nearest tile over the one at `key`, or that one, which the files or edits say
    /// something of and which lies over more that they say: where a tile made from the levels
    /// above it first finds something said to be made from.
    fn said_over(&self, mut key: TileKey) -> Option<TileKey> {
        loop {
            if self.says(key) && self.over_said.contains(&key) {
                return Some(key);
            }
            if key.level >= self.top() {
                return None;
            }
            key = key.parent();
        }
    }

    /// Works out what the tiles at `over` say with what is said under them, a level at a time
    /// from the finest, a level's tiles side by side: the work on one tile stays on its thread,
    /// as a turn's must, and finds what the level under it says worked out.
    fn say_under(&self, over: Vec<TileKey>) -> Result<(), ContentProblem> {
        // From the top down, what each tile over said tiles says is taken from memory or from
        // the derived store where either holds it; only under those neither holds is the level
        // below looked at, so a ground read before costs what changed under its top. Of a tile
        // handed on from an earlier load, that is only where the two say otherwise.
        let mut unknown: Vec<Vec<TileKey>> = Vec::new();
        let mut level = over;
        level.retain(|key| self.over_said.contains(key));
        while !level.is_empty() {
            // Whoever asks for what is at hand, as a dab does, waits for no worker of the pool.
            level.retain(|key| self.said.with(*key, |_| ()).is_none());
            let (lent_to, unlent): (Vec<TileKey>, Vec<TileKey>) =
                (level.iter()).partition(|key| lock(&self.earlier.said).contains_key(key));
            let mut missed = lent_to;
            missed.extend(
                self.shared_out(unlent, |ground, key| {
                    ground.said_kept(key).is_none().then_some(key)
                })
                .into_iter()
                .flatten(),
            );
            let lent = lock(&self.earlier.said);
            level = missed
                .iter()
                .filter(|key| key.level > 0)
                // Of what lies under a handed on tile of samples, it reads its own samples alone.
                .filter(|key| !T::SAMPLED || !lent.contains_key(*key))
                .flat_map(|key| {
                    let apart = lent.get(key).map(|was| &was.apart);
                    key.children().into_iter().filter(move |child| {
                        apart.is_none_or(|apart| TileWindow::over::<T>(*child, apart).is_some())
                    })
                })
                .filter(|child| self.over_said.contains(child))
                .collect();
            drop(lent);
            unknown.push(missed);
        }
        for level in unknown.into_iter().rev() {
            (self.shared_out(level, |ground, key| ground.said_under(key).map(drop)))
                .into_iter()
                .collect::<Result<(), ContentProblem>>()?;
        }
        Ok(())
    }

    /// What `make` makes of this ground at each of `keys`, on this thread and on the workers of
    /// the pool that are free meanwhile.
    fn shared_out<R: Send + 'static>(
        &self,
        keys: Vec<TileKey>,
        make: impl Fn(&GroundGrid<T>, TileKey) -> R + Send + Sync + 'static,
    ) -> Vec<R> {
        let ground = self.clone();
        par::share_out(keys.len(), move |at| make(&ground, keys[at]))
    }

    /// Whether the top tile is in memory whole already, so reading it costs nothing.
    pub fn top_read(&self) -> bool {
        self.cache.contains(self.top_key())
    }

    fn top_key(&self) -> TileKey {
        TileKey {
            level: self.top(),
            column: 0,
            row: 0,
        }
    }

    /// The ground read at hand, a point at a time: a read works nothing out. Where the block it
    /// reads isn't in memory it reads the nearest level above that is, bare ground where nothing
    /// of it is, and the block is noted for [`GroundGrid::work_out_missed`]. For whoever can't
    /// wait (a frame), and makes do with the ground coarser until someone beside it has worked the
    /// rest out.
    pub fn at_hand(&self) -> GroundReads<'_, T> {
        GroundReads::new(self, true)
    }

    /// The ground read whole, a point at a time: what isn't in memory is worked out by the read,
    /// which is why nobody gets one on a frame.
    pub fn whole<'g>(&'g self, _: &'g OffFrame) -> GroundReads<'g, T> {
        GroundReads::new(self, false)
    }

    /// The ground read whole by what works more of the ground out, which is never done on a frame.
    pub(super) fn read_beneath(&self) -> GroundReads<'_, T> {
        GroundReads::new(self, false)
    }

    /// Whether reads at hand of this ground found blocks missing that nobody has worked out yet.
    pub fn missed_any(&self) -> bool {
        !lock(&self.missed).is_empty()
    }

    /// Works out the blocks reads at hand of this ground found missing, so the reads after find
    /// them: for a thread beside the one that reads.
    pub fn work_out_missed(&self) {
        let missed: Vec<BlockKey> = lock(&self.missed).drain().collect();
        missed.into_par_iter().for_each(|key| {
            self.block_of(key);
        });
    }

    /// How many blocks `level` is across and down.
    pub(super) fn blocks_at(&self, level: u8) -> (u32, u32) {
        let (across, down) = self.size.tiles_at(level);
        let per_tile = TILE_PIXELS / BLOCK_PIXELS;
        (across * per_tile, down * per_tile)
    }

    /// The finest blocks holding any ground of `rect`, row by row.
    fn blocks_within(&self, rect: Rect<Meters>) -> impl Iterator<Item = BlockKey> + use<T> {
        let (across, down) = self.blocks_at(0);
        let side = f64::from(BLOCK_PIXELS) / f64::from(SAMPLES_PER_METER);
        let along = |value: f64, origin: f64, count: u32| {
            (((value - origin) / side).floor().max(0.0) as u64).min(u64::from(count - 1)) as u32
        };
        let (left, upper) = (
            along(rect.min_x(), GROUND_ORIGIN.x, across),
            along(rect.min_y(), GROUND_ORIGIN.y, down),
        );
        let (right, lower) = (
            along(rect.max_x(), GROUND_ORIGIN.x, across),
            along(rect.max_y(), GROUND_ORIGIN.y, down),
        );
        (upper..=lower).flat_map(move |row| {
            (left..=right).map(move |column| BlockKey {
                level: 0,
                column,
                row,
            })
        })
    }

    /// The block at `key` in memory: this ground's own, or what the earlier load it took in from
    /// holds there that reads the same here.
    pub(super) fn held_block(&self, key: BlockKey) -> Option<Arc<Block<T>>> {
        if let Some(block) = self.blocks.get(key) {
            return Some(block);
        }
        let earlier = self.earlier.kept.load();
        let kept = earlier.as_ref().filter(|kept| kept.keeps_block(key))?;
        let block = kept.from.blocks.get(key)?;
        self.blocks.insert(key, block.clone());
        Some(block)
    }

    /// The value at `(column, row)` of `level` where memory holds it: in the tile as it is drawn,
    /// or said by the files or an edit.
    pub(super) fn value_in_memory(&self, level: u8, column: u32, row: u32) -> Option<T> {
        let (tile, x, y) = self.locate(level, column, row);
        let value = |tile: &Tile<T>| tile.at(x, y);
        (self.cache.with(tile, value)).or_else(|| {
            self.said
                .with(tile, value)
                .filter(|said| *said != T::UNSAID)
        })
    }

    /// The lowest and the highest of the values from `low` to `high` of `level`, both included, that
    /// [`GroundGrid::value_in_memory`] finds, and whether it finds every one of them.
    pub(super) fn extremes_in_memory(
        &self,
        level: u8,
        low: (u32, u32),
        high: (u32, u32),
    ) -> (Option<(T, T)>, bool) {
        let (first, _, _) = self.locate(level, low.0, low.1);
        let (last, _, _) = self.locate(level, high.0, high.1);
        let (mut found, mut is_whole) = (None, true);
        for row in first.row..=last.row {
            for column in first.column..=last.column {
                let tile = TileKey { level, column, row };
                let along = |at: u32, tile: u32| {
                    (at.max(tile << TILE_SHIFT) - (tile << TILE_SHIFT)).min(Tile::<T>::SIDE - 1)
                };
                let (left, right) = (along(low.0, column), along(high.0, column));
                let (upper, lower) = (along(low.1, row), along(high.1, row));
                let extremes = |tile: &Tile<T>| {
                    (upper..=lower)
                        .flat_map(|y| (left..=right).map(move |x| (x, y)))
                        .map(|(x, y)| tile.at(x, y))
                        .fold((None, true), |(found, is_whole), value| {
                            if value == T::UNSAID {
                                (found, false)
                            } else {
                                (wider(found, (value, value)), is_whole)
                            }
                        })
                };
                let told =
                    (self.cache.with(tile, extremes)).or_else(|| self.said.with(tile, extremes));
                let (told, is_told) = told.unwrap_or((None, false));
                if let Some(told) = told {
                    found = wider(found, told);
                }
                is_whole &= is_told;
            }
        }
        (found, is_whole)
    }

    /// Whether a finer tile of a file or an edit lies under the tile at `key`.
    pub(super) fn is_over_said(&self, key: TileKey) -> bool {
        self.over_said.contains(&key)
    }

    /// The block at `key` of the coarsest level as memory has it, working nothing out: as it
    /// reads now, cut from the top tile where that is there whole, else as it was last there.
    pub(super) fn top_in_memory(&self, key: BlockKey) -> Option<Arc<Block<T>>> {
        if let Some(block) = self.held_block(key) {
            let mut last = lock(&self.last_top);
            if last.get(&key).is_none_or(|last| !Arc::ptr_eq(last, &block)) {
                last.insert(key, block.clone());
            }
            return Some(block);
        }
        let drawn = self.cache.with(self.top_key(), |tile| {
            let (last_column, last_row) = self.last_at(key.level);
            let (column, row) = key.first();
            let side = Block::<T>::SIDE + 2 * BLOCK_MARGIN;
            let along = |first: u32, step: u32, last: u32| {
                (first + step).saturating_sub(BLOCK_MARGIN).min(last)
            };
            let padded: Vec<T> = (0..side)
                .flat_map(|down| (0..side).map(move |across| (across, down)))
                .map(|(across, down)| {
                    tile.at(
                        along(column, across, last_column),
                        along(row, down, last_row),
                    )
                })
                .collect();
            Arc::new(Block::of(&padded))
        });
        if let Some(block) = drawn {
            self.blocks.insert(key, block.clone());
            lock(&self.last_top).insert(key, block.clone());
            return Some(block);
        }
        self.miss(key);
        lock(&self.last_top).get(&key).cloned()
    }

    /// Notes that a read at hand found no block at `key` in memory.
    pub(super) fn miss(&self, key: BlockKey) {
        let mut missed = lock(&self.missed);
        if missed.len() < MOST_MISSED || key.level >= self.top() {
            missed.insert(key);
        }
    }

    /// The block at `key` as its level finally reads there, worked out where it isn't at hand.
    pub(super) fn block_of(&self, key: BlockKey) -> Arc<Block<T>> {
        if let Some(block) = self.held_block(key) {
            return block;
        }
        let side = Block::<T>::SIDE + 2 * BLOCK_MARGIN;
        let (column, row) = key.first();
        let first = (
            i64::from(column) - i64::from(BLOCK_MARGIN),
            i64::from(row) - i64::from(BLOCK_MARGIN),
        );
        let padded = match self.window_at(key.level, first, side, side, false) {
            Ok(window) => window.values,
            Err(problem) => {
                warn!("ground of level {} doesn't load: {problem}", key.level);
                vec![T::BLANK; (side * side) as usize]
            }
        };
        let block = Arc::new(Block::of(&padded));
        self.blocks.insert(key, block.clone());
        if key.level >= self.top() {
            lock(&self.last_top).insert(key, block.clone());
        }
        block
    }

    /// The tile at `key` in memory, reading it from its file or making it from the level above
    /// where it isn't.
    fn resolve(&self, key: TileKey) -> Result<Arc<Tile<T>>, ContentProblem> {
        if let Some(tile) = self.cache.get(key) {
            return Ok(tile);
        }
        self.reading.take(
            key,
            || self.cache.get(key).map(Ok),
            || {
                let base = self.said_under(key)?;
                let tile = match base {
                    Some(base) if base.is_said() => base,
                    base if key.level >= self.top() => {
                        let tile =
                            base.map_or_else(|| Tile::filled(T::BLANK), |base| (*base).clone());
                        Arc::new(tile.said_as(T::BLANK))
                    }
                    base => Arc::new(self.make(key, base.as_deref())?),
                };
                Ok(self.cache.insert_read(key, tile))
            },
        )
    }

    /// What the files and edits say of the tile at `key`, leaving the rest to the level above.
    fn base(&self, key: TileKey) -> Result<Option<Arc<Tile<T>>>, ContentProblem> {
        if let Some(edit) = self.edits.get(&key) {
            return Ok(Some(edit.clone()));
        }
        let Some(part) = self.stored.get(&key) else {
            return Ok(None);
        };
        decoded(part).map(Some)
    }

    /// What [`GroundGrid::base`] says of the tile at `key`, from what its saying holds of it where
    /// that is in memory.
    fn own_of(&self, key: TileKey) -> Result<Option<Arc<Tile<T>>>, ContentProblem> {
        let own = (!self.edits.contains_key(&key) && self.over_said.contains(&key))
            .then(|| self.said.with(key, |said| said.own.clone()).flatten())
            .flatten();
        own.map_or_else(|| self.base(key), |own| Ok(Some(own)))
    }

    /// What [`GroundGrid::base`] says of the tile at `key`, kept to read again where it is all that
    /// is said there: where no finer tile says anything under it.
    fn base_kept(&self, key: TileKey) -> Result<Option<Arc<Tile<T>>>, ContentProblem> {
        let filed = !self.edits.contains_key(&key) && self.stored.contains_key(&key);
        if !filed || self.over_said.contains(&key) {
            return self.base(key);
        }
        if let Some(tile) = self.said.get(key) {
            return Ok(Some(tile));
        }
        let tile = self.base(key)?;
        if let Some(tile) = &tile {
            self.said.insert(key, tile.clone());
        }
        Ok(tile)
    }

    fn base_at_hand(&self, key: TileKey) -> bool {
        self.edits.contains_key(&key)
            || (!self.over_said.contains(&key) && self.said.contains(key))
            || (self.stored.get(&key)).is_none_or(|part| {
                decoded_key::<T>(part)
                    .and_then(|key| held_as::<T>(&key))
                    .is_some()
            })
    }

    /// What the tile at `key` says, and what the tiles said under it say there, finer winning: the
    /// files and edits of the tile alone where nothing is said under it.
    fn said_under(&self, key: TileKey) -> Result<Option<Arc<Tile<T>>>, ContentProblem> {
        if !self.over_said.contains(&key) {
            return self.base_kept(key);
        }
        if let Some(tile) = self.said.get(key) {
            return Ok(Some(tile));
        }
        self.working.take(
            key,
            || self.said.get(key).map(|tile| Ok(Some(tile))),
            || self.work_out_said(key),
        )
    }

    /// What [`GroundGrid::said_under`] says of the tile at `key`, over said tiles, worked out
    /// anew: from the derived store where it holds it.
    fn work_out_said(&self, key: TileKey) -> Result<Option<Arc<Tile<T>>>, ContentProblem> {
        let before = lock(&self.earlier.said).get(&key).cloned();
        if let Some((mut tile, apart)) = before.and_then(WorkedEarlier::read) {
            let base = OnceCell::new();
            for window in TileWindow::each::<T>(key, &apart) {
                tile.set_many(window.values(self.said_within(key, &window, &base)?));
            }
            if let Some(Some(base)) = base.into_inner() {
                tile.own = Some(base);
            }
            let tile = Arc::new(tile);
            self.said.insert(key, tile.clone());
            return Ok(Some(tile));
        }
        if let Some(tile) = self.said_kept(key) {
            return Ok(Some(tile));
        }
        let kept = self.kept_as(key);
        let store = derived::store();
        let tile = self.said_whole(key)?;
        if let (Some(store), Some(kept)) = (store, kept) {
            let tile = tile.clone();
            store.write_behind(kept, move || tile.kept_png());
        }
        let tile = Arc::new(tile);
        self.said.insert(key, tile.clone());
        Ok(Some(tile))
    }

    /// What the tile at `key` says with the tiles said under it. Its own file or edit is read only
    /// where those leave a value of it unsaid.
    fn said_whole(&self, key: TileKey) -> Result<Tile<T>, ContentProblem> {
        let half = TILE_PIXELS / 2;
        let mut said = Tile::filled(T::UNSAID);
        for (index, child) in (0..).zip(key.children()) {
            if let Some(below) = self.said_under(child)? {
                let (left, upper) = (index % 2 * half, index / 2 * half);
                let over = below.over();
                said.set_many(over.map(|(x, y, value)| (left + x, upper + y, value)));
            }
        }
        if said.is_said() {
            return Ok(said);
        }
        Ok(match self.base(key)? {
            Some(base) => {
                let mut tile = base.under(&said);
                tile.own = Some(base);
                tile
            }
            None => said,
        })
    }

    /// The values of `window` of what the tile at `key` says with the tiles said under it, row by
    /// row. Its own file or edit is read into `base` only where those leave a value of it unsaid:
    /// a file is decoded whole, however little of it is asked for.
    fn said_within(
        &self,
        key: TileKey,
        window: &TileWindow,
        base: &OnceCell<Option<Arc<Tile<T>>>>,
    ) -> Result<Vec<T>, ContentProblem> {
        let (columns, rows) = (&window.columns, &window.rows);
        let mut values = vec![T::UNSAID; columns.len() * rows.len()];
        let half = TILE_PIXELS / 2;
        let reach = half + T::SAMPLED as u32;
        let across = columns.len();
        for (index, child) in key.children().into_iter().enumerate() {
            let (left, upper) = ((index as u32 % 2) * half, (index as u32 / 2) * half);
            let within = |asked: &std::ops::Range<u32>, from: u32| {
                asked.start.max(from)..asked.end.min(from + reach)
            };
            let (xs, ys) = (within(columns, left), within(rows, upper));
            if xs.is_empty() || ys.is_empty() {
                continue;
            }
            if T::SAMPLED {
                if let Some((part, said)) = self.said_at_samples(key, window, child)? {
                    window.lay(&mut values, &part, said);
                }
                continue;
            }
            let Some(below) = self.said_under(child)? else {
                continue;
            };
            for y in ys {
                for x in xs.clone() {
                    let (column, row) = ((x - left) * 2, (y - upper) * 2);
                    let over = T::over([
                        below.at(column, row),
                        below.at(column + 1, row),
                        below.at(column, row + 1),
                        below.at(column + 1, row + 1),
                    ]);
                    if over != T::UNSAID {
                        let at = (y - rows.start) as usize * across + (x - columns.start) as usize;
                        values[at] = over;
                    }
                }
            }
        }
        if !values.contains(&T::UNSAID) {
            return Ok(values);
        }
        let base = match base.get() {
            Some(base) => base,
            None => {
                let read = self.base(key)?;
                base.get_or_init(|| read)
            }
        };
        if let Some(base) = base {
            let places = (rows.clone()).flat_map(|y| columns.clone().map(move |x| (x, y)));
            for (value, (x, y)) in values.iter_mut().zip(places) {
                if *value == T::UNSAID {
                    *value = base.at(x, y);
                }
            }
        }
        Ok(values)
    }

    /// What the tile at `under` says, with the tiles said under it, at those samples of `window`
    /// of the tile at `over`, a coarser one, that lie on it: none where nothing is said there. A
    /// sample of a level is the finer levels' sample at its place, so a coarse tile costs the few
    /// samples it takes of what lies under it: a tile that isn't in memory is worked out at those
    /// alone.
    fn said_at_samples(
        &self,
        over: TileKey,
        window: &TileWindow,
        under: TileKey,
    ) -> Result<Option<(TileWindow, Vec<T>)>, ContentProblem> {
        if !self.over_said.contains(&under) && !self.says(under) {
            return Ok(None);
        }
        let Some(on) = window.on_finer(over, under) else {
            return Ok(None);
        };
        let read = |tile: &Tile<T>| -> Vec<T> {
            let up = over.level - under.level;
            let local = |at: u32, over: u32, under: u32| {
                let at = (u64::from(over) << TILE_SHIFT) + u64::from(at);
                ((at << up) - (u64::from(under) << TILE_SHIFT)) as u32
            };
            (on.rows.clone())
                .map(|row| local(row, over.row, under.row))
                .flat_map(|y| {
                    (on.columns.clone())
                        .map(move |column| (local(column, over.column, under.column), y))
                })
                .map(|(x, y)| tile.at(x, y))
                .collect()
        };
        if let Some(SaidTile::Tile(tile)) = self.said_tile_in_memory(under) {
            let values = read(&tile);
            return Ok(Some((on, values)));
        }
        let mut values = vec![T::UNSAID; on.columns.len() * on.rows.len()];
        if self.over_said.contains(&under) {
            for child in under.children() {
                if let Some((part, said)) = self.said_at_samples(over, &on, child)? {
                    on.lay(&mut values, &part, said);
                }
            }
        }
        if values.contains(&T::UNSAID) {
            let own = match self.worked_at(under) {
                Some(worked) if worked.worker.says_all() => {
                    let side = Tile::<T>::SIDE;
                    let unsaid = vec![T::UNSAID; (side * side) as usize];
                    let said = worked.worker.work_out(over, unsaid, &on);
                    worked.files.note_worked(over, &on, |column, row| {
                        said[(row * side + column) as usize]
                    });
                    Some(on.places(side).map(|at| said[at]).collect())
                }
                _ => self.own_of(under)?.map(|tile| read(&tile)),
            };
            for (value, own) in values.iter_mut().zip(own.unwrap_or_default()) {
                if *value == T::UNSAID {
                    *value = own;
                }
            }
        }
        Ok(Some((on, values)))
    }

    /// What [`GroundGrid::said_under`] says of the tile at `key`, over said tiles, read into
    /// memory from the derived store where that holds it as its files stand.
    fn said_kept(&self, key: TileKey) -> Option<Arc<Tile<T>>> {
        let bytes = derived::store()?.read(&self.kept_as(key)?)?;
        let tile = Arc::new(Tile::decode(&bytes).ok()?);
        self.note_worked(key, &TileWindow::whole::<T>(), |x, y| tile.at(x, y));
        self.said.insert(key, tile.clone());
        Some(tile)
    }

    /// What the derived store keeps what the tile at `key` says over said tiles as, while no
    /// edit lies under it.
    fn kept_as(&self, key: TileKey) -> Option<DerivedKey> {
        let versions = *self.versions_under(key)?.kept()?;
        Some(DerivedKey::of(
            std::any::type_name::<T>(),
            [key.name().as_bytes(), versions.as_slice()],
        ))
    }

    /// The hash of the versions of the files and the values of the edits of the tile at `key`
    /// and every tile said under it: none where a file can't tell its version.
    fn versions_under(&self, key: TileKey) -> Option<WorkedFrom> {
        if let Some(known) = self.versions.lock().expect("the versions lock").get(&key) {
            return *known;
        }
        let worked_out = (|| {
            let mut hasher = blake3::Hasher::new();
            let mut kept = true;
            if let Some(edit) = self.edits.get(&key) {
                hasher.update(b"edit");
                hasher.update(&edit.told());
                kept = false;
            } else if let Some(part) = self.stored.get(&key) {
                hasher.update(part.version()?.0.as_bytes());
                kept = !part.held_in_memory();
            }
            if key.level > 0 {
                for child in key.children() {
                    if self.over_said.contains(&child) || self.says(child) {
                        hasher.update(&child.name().into_bytes());
                        kept = self.versions_under(child)?.tell(&mut hasher) && kept;
                    }
                }
            }
            Some(WorkedFrom::told(&hasher, kept))
        })();
        self.versions
            .lock()
            .expect("the versions lock")
            .insert(key, worked_out);
        worked_out
    }

    /// Lets go of what was worked out from the tile at `key`: what every tile over it says with
    /// it, and those tiles as read.
    fn forget_over(&self, key: TileKey) {
        let mut versions = self.versions.lock().expect("the versions lock");
        let mut above = key;
        loop {
            versions.remove(&above);
            self.said.remove_if(above, |_| true);
            self.cache.remove_if(above, |_| true);
            if above.level >= self.top() {
                break;
            }
            above = above.parent();
        }
    }

    /// The tile at `key` with every value `base` leaves unsaid made from the level above.
    fn make(&self, key: TileKey, base: Option<&Tile<T>>) -> Result<Tile<T>, ContentProblem> {
        let before = lock(&self.earlier.drawn).get(&key).cloned();
        let mut tile = match before.and_then(WorkedEarlier::read) {
            Some((mut tile, apart)) => {
                for window in TileWindow::each::<T>(key, &apart) {
                    tile.set_many(window.values(self.drawn_within(key, base, &window)?));
                }
                tile
            }
            None => Tile::of(self.drawn_within(key, base, &TileWindow::whole::<T>())?),
        };
        tile.made = true;
        Ok(tile)
    }

    /// The values of `window` of the tile at `key`, row by row: as `base` says them, and made from
    /// the level above where it leaves them unsaid.
    fn drawn_within(
        &self,
        key: TileKey,
        base: Option<&Tile<T>>,
        window: &TileWindow,
    ) -> Result<Vec<T>, ContentProblem> {
        let (columns, rows) = (&window.columns, &window.rows);
        let origin = (key.column * TILE_PIXELS, key.row * TILE_PIXELS);
        let from = (origin.0 + columns.start, origin.1 + rows.start);
        let to = (origin.0 + columns.end - 1, origin.1 + rows.end - 1);
        let mut values = self.made_window(key.level, from, to)?.values;
        if let Some(base) = base {
            let places = rows
                .clone()
                .flat_map(|y| columns.clone().map(move |x| (x, y)));
            for (value, (x, y)) in values.iter_mut().zip(places) {
                let said = base.at(x, y);
                if said != T::UNSAID {
                    *value = said;
                }
            }
        }
        Ok(values)
    }

    /// The values of `level` from `from` to `to`, both within the level, each made from the
    /// level above as though nothing said it. Each made value comes of its place alone, so a
    /// window of them is made from no more of the level above than it lies under, whichever
    /// tiles that crosses; and where that holds one value all over and the value is made alike
    /// ([`Value::made_alike`]), every value made from it is that value.
    fn made_window(
        &self,
        level: u8,
        from: (u32, u32),
        to: (u32, u32),
    ) -> Result<Window<T>, ContentProblem> {
        let under = (from.0 >> 1, from.1 >> 1);
        let span = (to.0 >> 1) - under.0 + 4;
        let first = (i64::from(under.0) - 1, i64::from(under.1) - 1);
        let mut above = self.window_at(level + 1, first, span, (to.1 >> 1) - under.1 + 4, false)?;
        self.lend(level + 1, first, &mut above);
        let span = span as usize;
        let columns = to.0 - from.0 + 1;
        let count = columns as usize * (to.1 - from.1 + 1) as usize;
        if let Some(&first) = above.values.first()
            && T::made_alike(self.relief)
            && above.values.iter().all(|&value| value == first)
        {
            return Ok(Window {
                columns,
                values: vec![first; count],
            });
        }
        let relief = self.relief;
        let make = move |y: u32, made: &mut [T]| {
            let at = ((y >> 1) - under.1) as usize * span;
            let rows = [
                &above.values[at..at + span],
                &above.values[at + span..at + 2 * span],
                &above.values[at + 2 * span..at + 3 * span],
                &above.values[at + 3 * span..at + 4 * span],
            ];
            for (x, value) in (from.0..=to.0).zip(made) {
                let p = ((x >> 1) - under.0) as usize;
                let parents = [
                    [rows[0][p], rows[0][p + 1], rows[0][p + 2], rows[0][p + 3]],
                    [rows[1][p], rows[1][p + 1], rows[1][p + 2], rows[1][p + 3]],
                    [rows[2][p], rows[2][p + 1], rows[2][p + 2], rows[2][p + 3]],
                    [rows[3][p], rows[3][p + 1], rows[3][p + 2], rows[3][p + 3]],
                ];
                let at = MadePoint {
                    level,
                    column: x,
                    row: y,
                };
                *value = T::made(&parents, at, relief);
            }
        };
        let rows = to.1 - from.1 + 1;
        let each = if count < SHARED_OUT {
            rows
        } else {
            ROWS_SHARED
        };
        let shares = par::share_out(rows.div_ceil(each) as usize, move |share| {
            let first = share as u32 * each;
            let rows = each.min(rows - first);
            let mut values = vec![T::UNSAID; (rows * columns) as usize];
            for (y, row) in (from.1 + first..).zip(values.chunks_exact_mut(columns as usize)) {
                make(y, row);
            }
            values
        });
        let values = shares.concat();
        if T::limits(relief).is_some() {
            self.made_heights
                .note(level, from, columns, &values, Came::Made);
        }
        Ok(Window { columns, values })
    }

    /// Leaves in `window`, read of `level` from `first`, of every value a finer level says only
    /// what the ground made beside it takes of it ([`Value::lent`]).
    fn lend(&self, level: u8, first: (i64, i64), window: &mut GroundWindow<T>) {
        let (last_x, last_y) = self.last_at(level);
        let clamp = |at: i64, last: u32| at.clamp(0, i64::from(last)) as u32;
        let rows = window.values.len() as u32 / window.columns;
        let (first_key, ..) = self.locate(level, clamp(first.0, last_x), clamp(first.1, last_y));
        let (last_key, ..) = self.locate(
            level,
            clamp(first.0 + i64::from(window.columns) - 1, last_x),
            clamp(first.1 + i64::from(rows) - 1, last_y),
        );
        let finer_says = (first_key.row..=last_key.row).any(|row| {
            (first_key.column..=last_key.column)
                .any(|column| self.over_said.contains(&TileKey { level, column, row }))
        });
        if !finer_says {
            return;
        }
        for (index, value) in window.values.iter_mut().enumerate() {
            let lent = value.lent();
            if lent == *value {
                continue;
            }
            let x = clamp(first.0 + i64::from(index as u32 % window.columns), last_x);
            let y = clamp(first.1 + i64::from(index as u32 / window.columns), last_y);
            let (key, local_x, local_y) = self.locate(level, x, y);
            if self.said_from_below(key, local_x, local_y) {
                *value = lent;
            }
        }
    }

    /// Whether what the tile at `key` says at `(x, y)` within it is said by a tile under it.
    fn said_from_below(&self, key: TileKey, x: u32, y: u32) -> bool {
        if !self.over_said.contains(&key) {
            return false;
        }
        let column = ((key.column << TILE_SHIFT) + x) << 1;
        let row = ((key.row << TILE_SHIFT) + y) << 1;
        self.holders(key.level - 1, column, row)
            .into_iter()
            .filter(|(below, ..)| below.parent() == key)
            .any(|(below, x, y)| {
                let said = self.said_under(below).ok().flatten();
                said.is_some_and(|tile| tile.at(x, y) != T::UNSAID)
            })
    }

    /// The `columns` × `rows` values of `level` from `first`, row by row, each the nearest within
    /// the level: what its tiles say, read into memory where they aren't, and made from the level
    /// above, without keeping it, where they say nothing. With which of them were made where
    /// `masked` asks.
    fn window_at(
        &self,
        level: u8,
        first: (i64, i64),
        columns: u32,
        rows: u32,
        masked: bool,
    ) -> Result<GroundWindow<T>, ContentProblem> {
        let count = columns as usize * rows as usize;
        if count == 0 {
            return Ok(GroundWindow {
                columns,
                values: Vec::new(),
                made: Vec::new(),
            });
        }
        let (last_x, last_y) = self.last_at(level);
        let clamp = |at: i64, last: u32| at.clamp(0, i64::from(last)) as u32;
        let xs: Vec<u32> = (0..columns)
            .map(|column| clamp(first.0 + i64::from(column), last_x))
            .collect();
        let ys: Vec<u32> = (0..rows)
            .map(|row| clamp(first.1 + i64::from(row), last_y))
            .collect();
        let (from, to) = ((xs[0], ys[0]), (xs[xs.len() - 1], ys[ys.len() - 1]));
        let (first_key, ..) = self.locate(level, from.0, from.1);
        let (last_key, ..) = self.locate(level, to.0, to.1);
        let across = (last_key.column - first_key.column + 1) as usize;
        let top = level >= self.top();
        let mut tiles = Vec::with_capacity(across * (last_key.row - first_key.row + 1) as usize);
        let mut unsaid: Option<((u32, u32), (u32, u32))> = None;
        for row in first_key.row..=last_key.row {
            for column in first_key.column..=last_key.column {
                let said = self.said_under(TileKey { level, column, row })?;
                if !top && !said.as_ref().is_some_and(|said| said.is_said()) {
                    let last = Tile::<T>::SIDE - 1;
                    let (left, upper) = (column * TILE_PIXELS, row * TILE_PIXELS);
                    let (tile_from, tile_to) = (
                        (from.0.max(left), from.1.max(upper)),
                        (to.0.min(left + last), to.1.min(upper + last)),
                    );
                    unsaid = Some(match unsaid {
                        Some((was_from, was_to)) => (
                            (was_from.0.min(tile_from.0), was_from.1.min(tile_from.1)),
                            (was_to.0.max(tile_to.0), was_to.1.max(tile_to.1)),
                        ),
                        None => (tile_from, tile_to),
                    });
                }
                tiles.push(said);
            }
        }
        let made = unsaid
            .map(|(from, to)| self.made_window(level, from, to).map(|made| (from, made)))
            .transpose()?;
        let mut values = Vec::with_capacity(count);
        let mut mask = Vec::with_capacity(if masked { count } else { 0 });
        for &y in &ys {
            for &x in &xs {
                let (key, local_x, local_y) = self.locate(level, x, y);
                let at = (key.row - first_key.row) as usize * across
                    + (key.column - first_key.column) as usize;
                let said = tiles[at]
                    .as_ref()
                    .map(|tile| tile.at(local_x, local_y))
                    .filter(|said| *said != T::UNSAID);
                values.push(match (said, &made) {
                    (Some(said), _) => said,
                    (None, Some((from, made))) => made.at(x - from.0, y - from.1),
                    (None, None) => T::BLANK,
                });
                if masked {
                    mask.push(said.is_none());
                }
            }
        }
        Ok(GroundWindow {
            columns,
            values,
            made: mask,
        })
    }

    /// The tile of `level` holding its value `(column, row)`, and where in the tile it lies:
    /// past the last tile, in the last.
    pub(super) fn locate(&self, level: u8, column: u32, row: u32) -> (TileKey, u32, u32) {
        let (across, down) = self.size.tiles_at(level);
        let along = |at: u32, count: u32| {
            let tile = (at >> TILE_SHIFT).min(count - 1);
            let local = (at - (tile << TILE_SHIFT)).min(Tile::<T>::SIDE - 1);
            (tile, local)
        };
        let (column, x) = along(column, across);
        let (row, y) = along(row, down);
        (TileKey { level, column, row }, x, y)
    }

    /// The finest value at `(column, row)`, cut to the ground.
    pub(super) fn clamp(&self, column: u32, row: u32) -> (u32, u32) {
        let (last_column, last_row) = self.last();
        (column.min(last_column), row.min(last_row))
    }

    /// The last finest value across and down within the ground.
    pub(super) fn last(&self) -> (u32, u32) {
        let (columns, rows) = if T::SAMPLED {
            self.size.samples()
        } else {
            self.size.paint_pixels()
        };
        (columns.saturating_sub(1), rows.saturating_sub(1))
    }

    /// The last value of `level` across and down, past the ground to the end of its tiles.
    pub(super) fn last_at(&self, level: u8) -> (u32, u32) {
        let (across, down) = self.size.tiles_at(level);
        let seam = T::SAMPLED as u32;
        (
            (across << TILE_SHIFT) + seam - 1,
            (down << TILE_SHIFT) + seam - 1,
        )
    }

    /// Every tile of `level` holding the value at its `(column, row)`, with the value's place in
    /// it: the tile it falls in, and the one before it along each seam samples lie on.
    fn holders(&self, level: u8, column: u32, row: u32) -> Vec<(TileKey, u32, u32)> {
        let (across, down) = self.size.tiles_at(level);
        let along = |at: u32, count: u32| {
            let own = at >> TILE_SHIFT;
            let mut holders = Vec::with_capacity(2);
            if own < count {
                holders.push((own, at - (own << TILE_SHIFT)));
            }
            if T::SAMPLED && at.is_multiple_of(TILE_PIXELS) && own > 0 && own - 1 < count {
                holders.push((own - 1, TILE_PIXELS));
            }
            holders
        };
        let mut holders = Vec::with_capacity(4);
        for (tile_column, x) in along(column, across) {
            for &(tile_row, y) in &along(row, down) {
                holders.push((
                    TileKey {
                        level,
                        column: tile_column,
                        row: tile_row,
                    },
                    x,
                    y,
                ));
            }
        }
        holders
    }

    /// Sets the finest value at `(column, row)`.
    fn put(&mut self, column: u32, row: u32, value: T) {
        self.put_on(0, column, row, value);
    }

    /// Sets the value of `level` at its `(column, row)`: what lies under it on the levels below
    /// is made from it, and the levels above say it where nothing finer says otherwise. Where a
    /// finer level already says what lies there, that stands and nothing changes.
    pub fn put_on(&mut self, level: u8, column: u32, row: u32, value: T) {
        let top = self.top();
        let (last_column, last_row) = self.last();
        let reach = |last: u32| (last + (1 << level) - 1) >> level;
        if level > top
            || column > reach(last_column)
            || row > reach(last_row)
            || self.said_below(level, column, row)
        {
            return;
        }
        self.own();
        let was = self.said_value(level, column, row);
        self.put_at(level, column, row, value);
        let highest = self.carry_up(level, column, row, was, value);
        if highest > 0 {
            let shift = highest - level;
            let at = (column >> shift, row >> shift);
            self.forget_made_below(highest, at, at);
        }
        self.forget_blocks(level, (column, row), (column, row), highest);
    }

    /// Sets every value of `level` that `value` gives one for at its `(column, row)`, as
    /// [`GroundGrid::put_on`] sets each, but tile by tile at once: what lies under it is made
    /// from it, the levels above say it, and wherever a finer level already says what lies there,
    /// that stands.
    pub fn put_level(&mut self, level: u8, value: impl Fn(u32, u32) -> Option<T> + Sync) {
        if level > self.top() {
            return;
        }
        let (across, down) = self.size.tiles_at(level);
        let keys = (0..down)
            .flat_map(|row| (0..across).map(move |column| TileKey { level, column, row }))
            .collect();
        self.put_tiles(level, keys, None, value);
        self.forget_from(level + 1);
    }

    /// Sets the values of `level`'s `columns` × `rows` block from `first` that `value` gives one
    /// for at their `(column, row)`, as [`GroundGrid::put_on`] sets each, but tile by tile at
    /// once: only the tiles the block reaches are written, and only the levels over and under
    /// them worked out again, so a block costs what it covers however wide the ground.
    pub fn put_block(
        &mut self,
        level: u8,
        first: (u32, u32),
        columns: u32,
        rows: u32,
        value: impl Fn(u32, u32) -> Option<T> + Sync,
    ) {
        if columns == 0 || rows == 0 || level > self.top() {
            return;
        }
        let (across, down) = self.size.tiles_at(level);
        let seam = T::SAMPLED as u32;
        let tiles = |first: u32, count: u32, tiles: u32| {
            let last = first + count - 1;
            let from = (first.saturating_sub(seam) >> TILE_SHIFT).min(tiles - 1);
            let to = (last >> TILE_SHIFT).min(tiles - 1);
            from..=to
        };
        let rows_of = tiles(first.1, rows, down);
        let keys = tiles(first.0, columns, across)
            .flat_map(|column| {
                rows_of
                    .clone()
                    .map(move |row| TileKey { level, column, row })
            })
            .collect();
        let last = (first.0 + columns - 1, first.1 + rows - 1);
        let written = self.put_tiles(level, keys, Some((first, last)), value);
        self.carry_block_up(level, written, (first, last));
        let carried = self.carried(level, first, last);
        let up = carried - level;
        self.forget_made_below(
            carried,
            (first.0 >> up, first.1 >> up),
            (last.0 >> up, last.1 >> up),
        );
    }

    /// Keeps the tiles over the values of `from` from `first` to `last`, just written in the
    /// tiles `written`, in step with them wherever they are in memory, as they are said and as
    /// they are drawn: each of their values over the block is set to what the level under it has
    /// come to say, level by level. So a stroke leaves the levels over it at hand, and whoever
    /// reads them next reads no file and works nothing out. From the first level that can't be
    /// told from what is in memory, the tiles over the block are let go, to be worked out when
    /// next read.
    fn carry_block_up(&self, from: u8, written: Vec<TileKey>, block: ((u32, u32), (u32, u32))) {
        let top = self.top();
        let over_block = over(written, top);
        for level in from + 1..=top {
            let Some(said) = self.said_over_block(from, level, block) else {
                for key in over_block.iter().filter(|key| key.level >= level) {
                    self.said.remove_if(*key, |_| true);
                    self.cache.remove_if(*key, |_| true);
                }
                return;
            };
            for (key, said) in said {
                let set = |tile: &mut Tile<T>| tile.set_many(said.iter().copied());
                self.said.update(key, set);
                // A tile drawn partly as made from the level above would keep what it made of
                // the values that changed there.
                if self.cache.made(key) == Some(true) {
                    self.cache.remove_if(key, |_| true);
                } else {
                    self.cache.update(key, set);
                }
            }
        }
    }

    /// What `level` comes to say at each of its values over the values of `from` in `block`, as
    /// the level under it says them in memory now, by the tiles of `level` that hold them: none
    /// where that level isn't in memory to read there, or that can't be told of one of them.
    fn said_over_block(
        &self,
        from: u8,
        level: u8,
        (first, last): ((u32, u32), (u32, u32)),
    ) -> Option<Vec<(TileKey, SaidInTile<T>)>> {
        let up = level - from;
        // A sample of a level is the sample of the level under it at its place; any other value
        // is told from the four of the level under it.
        let over = |at: u32| {
            if T::SAMPLED {
                at.div_ceil(1 << up)
            } else {
                at >> up
            }
        };
        let columns = (over(first.0), last.0 >> up);
        let rows = (over(first.1), last.1 >> up);
        if columns.0 > columns.1 || rows.0 > rows.1 {
            return Some(Vec::new());
        }
        let across = columns.1 - columns.0 + 1;
        let mut read_from = self.said_reader(from);
        let mut read_under = self.said_reader(level - 1);
        let mut own: Option<(TileKey, Option<Arc<Tile<T>>>)> = None;
        // What a tile says itself where nothing finer does, while that is in memory.
        let mut read_own = |column: u32, row: u32| {
            let (key, x, y) = self.locate(level, column, row);
            if own.as_ref().is_none_or(|(at, _)| *at != key) {
                if !self.base_at_hand(key) {
                    return None;
                }
                own = Some((key, self.base(key).ok()?));
            }
            let (_, tile) = own.as_ref()?;
            Some(tile.as_ref().map_or(T::UNSAID, |tile| tile.at(x, y)))
        };
        let mut said: Vec<Option<T>> =
            Vec::with_capacity((across * (rows.1 - rows.0 + 1)) as usize);
        for row in rows.0..=rows.1 {
            for column in columns.0..=columns.1 {
                let value = if T::SAMPLED {
                    read_from(column << up, row << up)?
                } else {
                    let under = [(0, 0), (1, 0), (0, 1), (1, 1)];
                    let mut four = [T::UNSAID; 4];
                    for (said, (dx, dy)) in four.iter_mut().zip(under) {
                        *said = read_under(column * 2 + dx, row * 2 + dy)?;
                    }
                    match T::over(four) {
                        over if over == T::UNSAID => read_own(column, row)?,
                        over => over,
                    }
                };
                // Writing leaves nothing unsaid that was said, so a sample unsaid now is one the
                // block left as it was.
                said.push((!T::SAMPLED || value != T::UNSAID).then_some(value));
            }
        }
        let (tiles_across, tiles_down) = self.size.tiles_at(level);
        let mut by_tile = Vec::new();
        for (tile_row, (top, bottom)) in tile_spans::<T>(rows, tiles_down) {
            for (tile_column, (left, right)) in tile_spans::<T>(columns, tiles_across) {
                let values = (top..=bottom)
                    .flat_map(|row| (left..=right).map(move |column| (column, row)))
                    .filter_map(|(column, row)| {
                        let at = ((row - rows.0) * across + column - columns.0) as usize;
                        Some((
                            column - (tile_column << TILE_SHIFT),
                            row - (tile_row << TILE_SHIFT),
                            said[at]?,
                        ))
                    })
                    .collect();
                let key = TileKey {
                    level,
                    column: tile_column,
                    row: tile_row,
                };
                by_tile.push((key, values));
            }
        }
        Some(by_tile)
    }

    /// Finds the window round the values of `level` within another that nothing says, with what is said
    /// under them, or that can't be read.
    fn finds_unsaid(&self, level: u8) -> impl FnMut(&TileWindow) -> Option<TileWindow> + '_ {
        let mut tiles: HashMap<TileKey, Option<Option<Arc<Tile<T>>>>> = HashMap::new();
        move |window| {
            let mut unsaid: Option<TileWindow> = None;
            let mut add = |part: TileWindow| {
                unsaid = Some(unsaid.as_ref().map_or(part.clone(), |all| all.with(&part)));
            };
            for (key, part) in self.by_tile(level, window) {
                let said = (tiles.entry(key)).or_insert_with(|| self.said_under(key).ok());
                match said {
                    Some(Some(tile)) if tile.is_said() => {}
                    Some(Some(tile)) => (part.all())
                        .filter(|&(column, row)| {
                            let (_, x, y) = self.locate(level, column, row);
                            tile.at(x, y) == T::UNSAID
                        })
                        .for_each(|place| add(TileWindow::of_one(place))),
                    Some(None) | None => add(part),
                }
            }
            unsaid
        }
    }

    /// `window` of the values of `level`, tile by tile.
    fn by_tile(&self, level: u8, window: &TileWindow) -> Vec<(TileKey, TileWindow)> {
        let (across, down) = self.size.tiles_at(level);
        let along =
            |values: &std::ops::Range<u32>, count: u32| -> Vec<(u32, std::ops::Range<u32>)> {
                let tile = |at: u32| (at >> TILE_SHIFT).min(count - 1);
                if values.is_empty() {
                    return Vec::new();
                }
                let last = tile(values.end - 1);
                (tile(values.start)..=last)
                    .map(|at| {
                        let end = if at == last {
                            values.end
                        } else {
                            (at + 1) << TILE_SHIFT
                        };
                        (at, values.start.max(at << TILE_SHIFT)..end)
                    })
                    .collect()
            };
        let columns = along(&window.columns, across);
        let rows = along(&window.rows, down).into_iter();
        rows.flat_map(|(row, rows)| {
            columns.iter().map(move |(column, columns)| {
                let (column, columns, rows) = (*column, columns.clone(), rows.clone());
                (TileKey { level, column, row }, TileWindow { columns, rows })
            })
        })
        .collect()
    }

    /// Reads what the files and edits say at `(column, row)` of `level`, with what is said under
    /// it, reading or working out what isn't in memory: none where that can't be read.
    fn reads_said(&self, level: u8) -> impl FnMut(u32, u32) -> Option<T> + '_ {
        let mut tiles: HashMap<TileKey, Option<Option<Arc<Tile<T>>>>> = HashMap::new();
        move |column, row| {
            let (key, x, y) = self.locate(level, column, row);
            let said = (tiles.entry(key)).or_insert_with(|| self.said_under(key).ok());
            let said = said.as_ref()?.as_ref();
            Some(said.map_or(T::UNSAID, |tile| tile.at(x, y)))
        }
    }

    /// Reads what `level` says at a `(column, row)` with the levels under it, from memory alone:
    /// unsaid where no file nor edit says anything there, and none where what says it isn't in
    /// memory. It keeps hold of the tile it read last, for values that lie in a few tiles each,
    /// read one after another.
    fn said_reader(&self, level: u8) -> impl FnMut(u32, u32) -> Option<T> + '_ {
        let mut last: Option<(TileKey, Option<SaidTile<T>>)> = None;
        move |column, row| {
            let (key, x, y) = self.locate(level, column, row);
            if last.as_ref().is_none_or(|(at, _)| *at != key) {
                last = Some((key, self.said_tile_in_memory(key)));
            }
            match last.as_ref().and_then(|(_, said)| said.as_ref())? {
                SaidTile::Unsaid => Some(T::UNSAID),
                SaidTile::Tile(tile) => Some(tile.at(x, y)),
            }
        }
    }

    /// What the tile at `key` says with the levels under it, held in memory: none where what says
    /// it isn't.
    fn said_tile_in_memory(&self, key: TileKey) -> Option<SaidTile<T>> {
        if !self.over_said.contains(&key) {
            if let Some(edit) = self.edits.get(&key) {
                return Some(SaidTile::Tile(edit.clone()));
            }
            if !self.stored.contains_key(&key) {
                return Some(SaidTile::Unsaid);
            }
        }
        self.said.get(key).map(SaidTile::Tile)
    }

    /// Writes the values `value` gives of the tiles at `keys`, each from what it says now, within
    /// the first and the last value of `within` across and down where it is given: the keys of
    /// the tiles written, with what they make of the levels below let go.
    fn put_tiles(
        &mut self,
        level: u8,
        keys: Vec<TileKey>,
        within: Option<((u32, u32), (u32, u32))>,
        value: impl Fn(u32, u32) -> Option<T> + Sync,
    ) -> Vec<TileKey> {
        self.own();
        let (last_column, last_row) = self.last();
        let reach = |last: u32| (last + (1 << level) - 1) >> level;
        let (reach_column, reach_row) = (reach(last_column), reach(last_row));
        let write = |key: TileKey| {
            let (begun, unread) = match self.own_of(key) {
                Ok(begun) => (begun, None),
                Err(problem) => (None, Some(problem)),
            };
            let finer = level > 0 && self.says_under(key);
            let origin = (key.column << TILE_SHIFT, key.row << TILE_SHIFT);
            let span = |origin: u32, first: u32, last: u32| {
                first.saturating_sub(origin)..=last.saturating_sub(origin).min(Tile::<T>::SIDE - 1)
            };
            let (xs, ys) = match within {
                Some((first, last)) => (
                    span(origin.0, first.0, last.0),
                    span(origin.1, first.1, last.1),
                ),
                None => (0..=Tile::<T>::SIDE - 1, 0..=Tile::<T>::SIDE - 1),
            };
            let mut said_below = self.said_below_reader(level);
            let set = ys
                .flat_map(|y| xs.clone().map(move |x| (x, y)))
                .filter_map(|(x, y)| {
                    let (column, row) = (origin.0 + x, origin.1 + y);
                    let out = column > reach_column
                        || row > reach_row
                        || (finer && said_below(column, row));
                    if out {
                        return None;
                    }
                    value(column, row).map(|value| (x, y, value))
                });
            let unsaid = || vec![T::UNSAID; (Tile::<T>::SIDE * Tile::<T>::SIDE) as usize];
            // A tile written whole is made from its values, so one that comes out all
            // alike shares them; one written in part has those values set in it.
            let (tile, set) = match (within, begun) {
                (None, begun) => {
                    let mut values = begun.map_or_else(unsaid, |tile| tile.values());
                    for (x, y, value) in set {
                        values[(y * Tile::<T>::SIDE + x) as usize] = value;
                    }
                    (Tile::of(values), Vec::new())
                }
                (Some(_), begun) => {
                    let mut tile =
                        begun.map_or_else(|| Tile::filled(T::UNSAID), |tile| (*tile).clone());
                    let set: SaidInTile<T> = set.collect();
                    tile.set_many(set.iter().copied());
                    (tile, set)
                }
            };
            (key, tile, set, unread)
        };
        let few = within.is_some_and(|(first, last)| {
            (last.0 - first.0 + 1) as usize * ((last.1 - first.1 + 1) as usize) < SHARED_OUT
        });
        let written: Vec<TileWritten<T>> = if few {
            keys.into_iter().map(write).collect()
        } else {
            keys.into_par_iter().map(write).collect()
        };
        let top = self.top();
        let edits = Arc::make_mut(&mut self.edits);
        let mut written_keys = Vec::with_capacity(written.len());
        for (key, tile, set, unread) in written {
            if let Some(problem) = unread {
                Arc::make_mut(&mut self.unread).insert(key, problem);
            }
            edits.insert(key, Arc::new(tile));
            written_keys.push(key);
            // Only what no finer tile says was set, so what the tile says with those is set alike.
            if within.is_some() && self.over_said.contains(&key) {
                self.said.update(key, |said| {
                    said.set_many(set);
                    said.own = None;
                });
            } else {
                self.said.remove_if(key, |_| true);
            }
        }
        if level < top {
            Arc::make_mut(&mut self.over_said).extend(over(written_keys.iter().copied(), top));
        }
        for key in &written_keys {
            self.cache.remove_if(*key, |_| true);
            self.forget_versions_over(*key);
        }
        for key in &written_keys {
            if let Some(edit) = self.edits.get(key).filter(|edit| edit.is_said()) {
                self.cache.insert(*key, edit.clone());
            }
        }
        match within {
            Some((first, last)) => {
                self.forget_blocks(level, first, last, self.carried(level, first, last));
            }
            None => {
                self.cache
                    .remove_where(|key, made| made && key.level < level);
                self.blocks.clear();
            }
        }
        written_keys
    }

    /// Whether any level finer than `key`'s says anything under it.
    fn says_under(&self, key: TileKey) -> bool {
        let (across, down) = self.size.tiles_at(key.level - 1);
        (0..2).any(|dy| {
            (0..2).any(|dx| {
                let (column, row) = ((key.column << 1) + dx, (key.row << 1) + dy);
                column < across
                    && row < down
                    && self
                        .said_under(TileKey {
                            level: key.level - 1,
                            column,
                            row,
                        })
                        .ok()
                        .flatten()
                        .is_some()
            })
        })
    }

    /// Whether a level finer than `level` says what lies at its `(column, row)`.
    fn said_below(&self, level: u8, column: u32, row: u32) -> bool {
        self.said_below_reader(level)(column, row)
    }

    /// Answers [`GroundGrid::said_below`] of many a place of `level`: it keeps hold of the tile it
    /// read last, as places near one another lie in a few tiles.
    fn said_below_reader(&self, level: u8) -> impl FnMut(u32, u32) -> bool + '_ {
        let mut last: Option<(TileKey, Option<Arc<Tile<T>>>)> = None;
        move |column, row| {
            if level == 0 {
                return false;
            }
            let (key, x, y) = self.locate(level - 1, column << 1, row << 1);
            if last.as_ref().is_none_or(|(at, _)| *at != key) {
                last = Some((key, self.said_under(key).ok().flatten()));
            }
            let Some(tile) = last.as_ref().and_then(|(_, said)| said.as_ref()) else {
                return false;
            };
            let finer = if T::SAMPLED {
                tile.at(x, y)
            } else {
                T::over([(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| tile.at(x + dx, y + dy)))
            };
            finer != T::UNSAID
        }
    }

    /// What `level` says at its `(column, row)`, its own or what finer levels say there.
    fn said_value(&self, level: u8, column: u32, row: u32) -> T {
        let (key, x, y) = self.locate(level, column, row);
        match self.said_under(key) {
            Ok(Some(tile)) => tile.at(x, y),
            _ => T::UNSAID,
        }
    }

    /// Carries a change of what `level` says at its `(column, row)`, from `was` to `now`, up the
    /// levels above while it changes what they say, keeping what they say in memory in step:
    /// the highest level whose saying changed.
    fn carry_up(&mut self, level: u8, column: u32, row: u32, was: T, now: T) -> u8 {
        let top = self.top();
        let (mut was, mut now) = (was, now);
        let (mut x, mut y) = (column, row);
        let mut changed = level;
        for above in level + 1..=top {
            if was == now || (T::SAMPLED && (x % 2 != 0 || y % 2 != 0)) {
                break;
            }
            let (below_x, below_y) = (x & !1, y & !1);
            let over = |with: T| -> Option<T> {
                if T::SAMPLED {
                    return Some(with);
                }
                let (key, local_x, local_y) = self.locate(above - 1, below_x, below_y);
                let tile = self.said_under(key).ok().flatten()?;
                Some(T::over([(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| {
                    if (below_x + dx, below_y + dy) == (x, y) {
                        with
                    } else {
                        tile.at(local_x + dx, local_y + dy)
                    }
                })))
            };
            let (Some(over_was), Some(over_now)) = (over(was), over(now)) else {
                self.forget_from(above);
                return top;
            };
            (x, y) = (x >> 1, y >> 1);
            if over_was == over_now {
                break;
            }
            let own = |over: T, ground: &GroundGrid<T>| {
                if over != T::UNSAID {
                    return over;
                }
                let (key, local_x, local_y) = ground.locate(above, x, y);
                match ground.base(key) {
                    Ok(Some(tile)) => tile.at(local_x, local_y),
                    _ => T::UNSAID,
                }
            };
            (was, now) = (own(over_was, self), own(over_now, self));
            for (key, local_x, local_y) in self.holders(above, x, y) {
                self.said
                    .update(key, |tile| tile.set(local_x, local_y, now));
                if now == T::UNSAID {
                    self.cache.remove_if(key, |_| true);
                } else {
                    self.cache
                        .update(key, |tile| tile.set(local_x, local_y, now));
                }
            }
            changed = above;
        }
        changed
    }

    /// Lets go of everything worked out at `level` and above, where a change reaches it.
    fn forget_from(&self, level: u8) {
        self.said.remove_where(|key, _| key.level >= level);
        self.cache.remove_where(|key, _| key.level >= level);
        self.blocks.clear();
        self.versions
            .lock()
            .expect("the versions lock")
            .retain(|key, _| key.level < level);
    }

    /// Sets the value of `level` at its `(column, row)` in every tile holding it. A tile no edit
    /// set before begins as its files say it, leaving the rest to the level above: an edit says
    /// what it sets, and nothing else.
    fn put_at(&mut self, level: u8, column: u32, row: u32, value: T) {
        for (key, x, y) in self.holders(level, column, row) {
            if !self.edits.contains_key(&key) {
                let begun = match self.base(key) {
                    Ok(Some(base)) => (*base).clone(),
                    Ok(None) => Tile::filled(T::UNSAID),
                    Err(problem) => {
                        Arc::make_mut(&mut self.unread).insert(key, problem);
                        Tile::filled(T::UNSAID)
                    }
                };
                Arc::make_mut(&mut self.edits).insert(key, Arc::new(begun));
                let top = self.top();
                if key.level < top && !self.over_said.contains(&key.parent()) {
                    Arc::make_mut(&mut self.over_said).extend(over([key], top));
                }
            }
            self.forget_versions_over(key);
            let read = self.cache.get(key);
            let edits = Arc::make_mut(&mut self.edits);
            let edit = edits.get_mut(&key).expect("the tile begun");
            let shared_with_cache = read.as_ref().is_some_and(|read| Arc::ptr_eq(read, edit));
            drop(read);
            if shared_with_cache {
                self.cache.remove_if(key, |_| true);
            }
            let edits = Arc::make_mut(&mut self.edits);
            let edit = edits.get_mut(&key).expect("the tile begun");
            Arc::make_mut(edit).set(x, y, value);
            self.said.update(key, |tile| tile.set(x, y, value));
            if edit.is_said() {
                self.cache.insert(key, edit.clone());
            } else {
                self.cache.update(key, |tile| tile.set(x, y, value));
            }
        }
    }

    /// Lets go of the versions worked out for the tile at `key` and every tile over it.
    fn forget_versions_over(&self, key: TileKey) {
        let mut versions = self.versions.lock().expect("the versions lock");
        let mut above = key;
        loop {
            versions.remove(&above);
            if above.level >= self.top() {
                break;
            }
            above = above.parent();
        }
    }

    /// Lets go of every tile in memory below `level` with values made from its values from `low`
    /// to `high`, however many levels down: looking each up, or going through every tile in
    /// memory where that is fewer.
    fn forget_made_below(&self, level: u8, low: (u32, u32), high: (u32, u32)) {
        let mut reaches = Vec::with_capacity(level as usize);
        let (mut low, mut high) = (
            (i64::from(low.0), i64::from(low.1)),
            (i64::from(high.0), i64::from(high.1)),
        );
        let mut count = 0u64;
        for below in (0..level).rev() {
            low = (low.0 * 2 - 3, low.1 * 2 - 3);
            high = (high.0 * 2 + 3, high.1 * 2 + 3);
            let (across, down) = self.size.tiles_at(below);
            let tiles = |low: i64, high: i64, count: u32| {
                let first = (low.max(0) >> TILE_SHIFT).min(i64::from(count) - 1) as u32;
                let last = (high.max(0) >> TILE_SHIFT).min(i64::from(count) - 1) as u32;
                (first, last)
            };
            let columns = tiles(low.0, high.0, across);
            let rows = tiles(low.1, high.1, down);
            count += u64::from(columns.1 - columns.0 + 1) * u64::from(rows.1 - rows.0 + 1);
            reaches.push((below, columns, rows));
        }
        let within = |key: TileKey| {
            reaches.iter().any(|&(below, columns, rows)| {
                key.level == below
                    && (columns.0..=columns.1).contains(&key.column)
                    && (rows.0..=rows.1).contains(&key.row)
            })
        };
        if count > self.cache.len() as u64 {
            self.cache.remove_where(|key, made| made && within(key));
            return;
        }
        for &(below, columns, rows) in &reaches {
            for row in rows.0..=rows.1 {
                for column in columns.0..=columns.1 {
                    let key = TileKey {
                        level: below,
                        column,
                        row,
                    };
                    self.cache.remove_if(key, |made| made);
                }
            }
        }
    }

    /// The highest level that says any of the values of `level` from `low` to `high` too: a level
    /// says a sample of the level below that lies on one of its own, and a pixel wherever most of
    /// the four under it agree.
    fn carried(&self, level: u8, low: (u32, u32), high: (u32, u32)) -> u8 {
        let top = self.top();
        if !T::SAMPLED {
            return top;
        }
        let (mut low, mut high, mut carried) = (low, high, level);
        while carried < top {
            let above = (
                (low.0.div_ceil(2), low.1.div_ceil(2)),
                (high.0 / 2, high.1 / 2),
            );
            if above.0.0 > above.1.0 || above.0.1 > above.1.1 {
                break;
            }
            (low, high) = above;
            carried += 1;
        }
        carried
    }

    /// Lets go of every block holding, or made from, the values of `level` from `low` to `high`
    /// that changed, where the levels up to `carried` say them too.
    fn forget_blocks(&self, level: u8, low: (u32, u32), high: (u32, u32), carried: u8) {
        if self.blocks.is_empty() {
            return;
        }
        let shift = carried.max(level) - level;
        let mut reach = (
            (i64::from(low.0 >> shift), i64::from(low.1 >> shift)),
            (i64::from(high.0 >> shift), i64::from(high.1 >> shift)),
        );
        let mut reaches = Vec::with_capacity(usize::from(carried) + 1);
        let mut count = 0u64;
        for at in (0..=carried.max(level)).rev() {
            let (across, down) = self.blocks_at(at);
            // A block reads its own values and those within its margin of them.
            let blocks = |low: i64, high: i64, count: u32| {
                let margin = i64::from(BLOCK_MARGIN);
                let last = i64::from(count) - 1;
                let first = ((low - margin - 1) >> BLOCK_SHIFT).clamp(0, last) as u32;
                let last = ((high + margin) >> BLOCK_SHIFT).clamp(0, last) as u32;
                (first, last)
            };
            let columns = blocks(reach.0.0, reach.1.0, across);
            let rows = blocks(reach.0.1, reach.1.1, down);
            count += u64::from(columns.1 - columns.0 + 1) * u64::from(rows.1 - rows.0 + 1);
            reaches.push((at, columns, rows));
            // A value is made from the values of the level above from one before the two it
            // lies between to one after them.
            reach = (
                (reach.0.0 * 2 - 4, reach.0.1 * 2 - 4),
                (reach.1.0 * 2 + 3, reach.1.1 * 2 + 3),
            );
        }
        if count > self.blocks.len() as u64 {
            self.blocks.remove_where(|key| {
                reaches.iter().any(|&(at, columns, rows)| {
                    key.level == at
                        && (columns.0..=columns.1).contains(&key.column)
                        && (rows.0..=rows.1).contains(&key.row)
                })
            });
            return;
        }
        for &(at, columns, rows) in &reaches {
            for row in rows.0..=rows.1 {
                for column in columns.0..=columns.1 {
                    self.blocks.remove(BlockKey {
                        level: at,
                        column,
                        row,
                    });
                }
            }
        }
    }

    /// Whether `other` holds the tile at `key` from the same source: the same edit, the same
    /// version of the same file with no edit over it, or an edit in one and in the other the file
    /// it was written to.
    pub fn same_source(&self, other: &GroundGrid<T>, key: TileKey) -> bool {
        match (self.edits.get(&key), other.edits.get(&key)) {
            (Some(mine), Some(theirs)) => Arc::ptr_eq(mine, theirs),
            (None, None) => match (self.stored.get(&key), other.stored.get(&key)) {
                (Some(mine), Some(theirs)) => {
                    mine.path() == theirs.path()
                        && mine
                            .version()
                            .is_some_and(|version| Some(version) == theirs.version())
                }
                _ => false,
            },
            (Some(edit), None) => other.stored.get(&key).is_some_and(|part| holds(part, edit)),
            (None, Some(edit)) => self.stored.get(&key).is_some_and(|part| holds(part, edit)),
        }
    }

    /// Files `tile`, an edit of this ground, as what a file holding `png` holds.
    fn wrote(&self, tile: &Arc<Tile<T>>, png: &[u8]) {
        let mut written = written();
        if written.len() >= 2 * WRITTEN_SWEPT.load(Ordering::Relaxed).max(1024) {
            written.retain(|_, written| written.tile.strong_count() > 0);
            WRITTEN_SWEPT.store(written.len(), Ordering::Relaxed);
        }
        let held: Arc<dyn Any + Send + Sync> = tile.clone();
        written.insert(
            (TypeId::of::<T>(), FileVersion::of_bytes(png)),
            Written {
                tile: Arc::downgrade(&held),
                by: Box::new(WeakGround {
                    size: self.size,
                    relief: self.relief,
                    stored: Arc::downgrade(&self.stored),
                    edits: Arc::downgrade(&self.edits),
                    over_said: Arc::downgrade(&self.over_said),
                    cache: Arc::downgrade(&self.cache),
                    said: Arc::downgrade(&self.said),
                    blocks: Arc::downgrade(&self.blocks),
                    versions: Arc::downgrade(&self.versions),
                    working: Arc::downgrade(&self.working),
                    reading: Arc::downgrade(&self.reading),
                    made_heights: Arc::downgrade(&self.made_heights),
                }),
            },
        );
    }

    /// Keeps what this copy reads apart from the copies that share it, before a value changes.
    fn own(&mut self) {
        self.earlier = Arc::default();
        if Arc::strong_count(&self.cache) > 1 {
            self.cache = self.cache.fork(|_, _| true);
        }
        if Arc::strong_count(&self.said) > 1 {
            self.said = self.said.fork(|_, _| true);
        }
        if Arc::strong_count(&self.blocks) > 1 {
            self.blocks = self.blocks.fork(|_| true);
            self.missed = Arc::default();
            let last_top = lock(&self.last_top).clone();
            self.last_top = Arc::new(Mutex::new(last_top));
        }
        if Arc::strong_count(&self.versions) > 1 {
            let versions = self.versions.lock().expect("the versions lock").clone();
            self.versions = Arc::new(Mutex::new(versions));
        }
    }

    /// Refuses the tile at `key` where its file doesn't decode, or holds a value outside the
    /// relief.
    fn check_tile(&self, key: TileKey) -> Result<(), ContentProblem> {
        let Some(tile) = self.base(key)? else {
            return Ok(());
        };
        if let Some(outside) = tile.find(|value| !value.within(self.relief)) {
            return Err(ContentProblem::new(
                "outside the relief",
                format!("{outside:?}"),
                format!(
                    "heights from {} to {} m, as the area's relief says",
                    self.relief.lowest.0, self.relief.highest.0
                ),
            ));
        }
        Ok(())
    }
}

/// The tile `part` holds, decoded once for every ground of the process that reads that version
/// of its file while any of them holds it: a ground read again from the same files, as after an
/// edit elsewhere in its bundle, finds its tiles decoded, and every copy keeps one of each.
fn decoded<T: Value>(part: &TileSource<T>) -> Result<Arc<Tile<T>>, ContentProblem> {
    let decode = || part.tile().map(Arc::new);
    let Some(key) = decoded_key::<T>(part) else {
        return decode();
    };
    if let Some(tile) = held_as::<T>(&key) {
        file_decoded(key, &tile);
        return Ok(tile);
    }
    DECODING.take(
        key.clone(),
        || held_as::<T>(&key).map(Ok),
        || {
            let tile = decode()?;
            file_decoded(key.clone(), &tile);
            Ok(tile)
        },
    )
}

/// Files `tile` by `key` for as long as a ground of the process holds it.
fn file_decoded<T: Value>(key: DecodedKey, tile: &Arc<Tile<T>>) {
    let mut decoded = shared_tiles();
    if decoded.len() >= 2 * DECODED_SWEPT.load(Ordering::Relaxed).max(1024) {
        decoded.retain(|_, tile| tile.strong_count() > 0);
        DECODED_SWEPT.store(decoded.len(), Ordering::Relaxed);
    }
    let held: Arc<dyn Any + Send + Sync> = tile.clone();
    decoded.insert(key, Arc::downgrade(&held));
}

type DecodedKey = (TypeId, String, FileVersion);

/// What the tile `part` holds is filed by once decoded: none for one decoded at every read.
fn decoded_key<T: Value>(part: &TileSource<T>) -> Option<DecodedKey> {
    Some((TypeId::of::<T>(), part.path().to_owned(), part.version()?))
}

/// The tile filed by `key`, while a ground of the process holds it decoded or as the edit its
/// file was written from.
fn held_as<T: Value>(key: &DecodedKey) -> Option<Arc<Tile<T>>> {
    let decoded = shared_tiles().get(key).and_then(Weak::upgrade);
    match decoded {
        Some(tile) => Some(
            tile.downcast::<Tile<T>>()
                .expect("a tile decoded as the type it is filed under"),
        ),
        None => written_as::<T>(&key.2),
    }
}

fn shared_tiles() -> MutexGuard<'static, HashMap<DecodedKey, Weak<dyn Any + Send + Sync>>> {
    DECODED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Values a tile comes to say, each at its `(column, row)` within the tile.
type SaidInTile<T> = Vec<(u32, u32, T)>;

/// A tile written, the values it came to say, and why the file it was begun over doesn't read.
type TileWritten<T> = (TileKey, Tile<T>, SaidInTile<T>, Option<ContentProblem>);

/// The tiles decoded from files, by their type, file and its version, while any ground holds them.
static DECODED: LazyLock<Mutex<HashMap<DecodedKey, Weak<dyn Any + Send + Sync>>>> =
    LazyLock::new(Mutex::default);

/// The tiles being decoded, or worked out over what files say, each by the first to want it.
static DECODING: LazyLock<Turns<DecodedKey>> = LazyLock::new(Turns::default);

/// How many tiles `DECODED` filed when those no ground held were last swept out of it.
static DECODED_SWEPT: AtomicUsize = AtomicUsize::new(0);

/// An edit a ground of the process encoded, and that ground as it stood then.
struct Written {
    tile: Weak<dyn Any + Send + Sync>,
    /// The [`WeakGround`] of the tile's type.
    by: Box<dyn Any + Send + Sync>,
}

/// The edits the grounds of the process encoded, by their type and the version a folder that
/// tells versions by the bytes gives the file they were written to, while the ground that wrote
/// one holds it: whoever reads that file reads what was written rather than decoding it.
static WRITTEN: LazyLock<Mutex<HashMap<(TypeId, FileVersion), Written>>> =
    LazyLock::new(Mutex::default);

/// How many edits `WRITTEN` filed when those no ground held were last swept out of it.
static WRITTEN_SWEPT: AtomicUsize = AtomicUsize::new(0);

fn written() -> MutexGuard<'static, HashMap<(TypeId, FileVersion), Written>> {
    WRITTEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The edit a ground of the process wrote as the file of `version`, while that ground holds it.
fn written_as<T: Value>(version: &FileVersion) -> Option<Arc<Tile<T>>> {
    let tile = written()
        .get(&(TypeId::of::<T>(), version.clone()))
        .and_then(|written| written.tile.upgrade())?;
    Some(
        tile.downcast::<Tile<T>>()
            .expect("an edit written as the type it is filed under"),
    )
}

/// Whether `part` is the file `edit` was written to, as it was written.
fn holds<T: Value>(part: &TileSource<T>, edit: &Arc<Tile<T>>) -> bool {
    part.version()
        .and_then(|version| written_as::<T>(&version))
        .is_some_and(|written| Arc::ptr_eq(&written, edit))
}

/// A ground for as long as someone else holds what its copies share.
struct WeakGround<T: Value> {
    size: GroundSize,
    relief: Relief,
    stored: Weak<Stored<T>>,
    edits: Weak<Edits<T>>,
    over_said: Weak<HashSet<TileKey>>,
    cache: Weak<Cache<T>>,
    said: Weak<Cache<T>>,
    blocks: Weak<Blocks<T>>,
    versions: Weak<Mutex<HashMap<TileKey, Option<WorkedFrom>>>>,
    working: Weak<Turns<TileKey>>,
    reading: Weak<Turns<TileKey>>,
    made_heights: Weak<MadeHeights<T>>,
}

impl<T: Value> WeakGround<T> {
    fn upgrade(&self) -> Option<GroundGrid<T>> {
        Some(GroundGrid {
            size: self.size,
            relief: self.relief,
            stored: self.stored.upgrade()?,
            edits: self.edits.upgrade()?,
            unread: Arc::default(),
            over_said: self.over_said.upgrade()?,
            cache: self.cache.upgrade()?,
            said: self.said.upgrade()?,
            blocks: self.blocks.upgrade()?,
            versions: self.versions.upgrade()?,
            working: self.working.upgrade()?,
            reading: self.reading.upgrade()?,
            missed: Arc::default(),
            last_top: Arc::default(),
            earlier: Arc::default(),
            found_apart: Arc::default(),
            asked: PlacesAsked::default(),
            made_heights: self.made_heights.upgrade()?,
        })
    }
}

/// Alike where every tile says the same: tiles held from the same source are alike without
/// being read, so grids that share most of their tiles are told apart by the rest alone.
impl<T: Value> PartialEq for GroundGrid<T> {
    fn eq(&self, other: &GroundGrid<T>) -> bool {
        if self.size != other.size || self.relief != other.relief {
            return false;
        }
        if Arc::ptr_eq(&self.stored, &other.stored) && Arc::ptr_eq(&self.edits, &other.edits) {
            return true;
        }
        self.written_since(other).into_iter().all(|key| {
            self.same_source(other, key)
                || match (self.resolve(key), other.resolve(key)) {
                    (Ok(a), Ok(b)) => a.holds_as(&b),
                    _ => false,
                }
        })
    }
}

impl<T: Level> GroundGrid<T> {
    /// A grid of `size` whose finest sample `(column, row)` is `height(column, row)`.
    pub fn from_fn(
        size: GroundSize,
        relief: Relief,
        height: impl Fn(u32, u32) -> Meters + Sync,
    ) -> GroundGrid<T> {
        GroundGrid::filled(size, relief, |column, row| {
            T::from_millimeters(super::GroundHeight::of(height(column, row)).0)
        })
    }

    /// Samples across and down.
    pub fn samples(&self) -> (u32, u32) {
        self.size.samples()
    }

    /// This grid over a ground of `size`, kept from the top-left corner: what reaches past the
    /// new edge is cut, and new ground is made from the levels above.
    pub fn resized(&self, size: GroundSize) -> GroundGrid<T> {
        resized(self, size)
    }

    /// Sets the samples of the `columns` × `rows` block from `first` that `height` gives a height
    /// for, each held within the relief, as [`GroundGrid::set_sample`] sets one, but tile by tile
    /// at once.
    pub fn set_samples(
        &mut self,
        first: (u32, u32),
        columns: u32,
        rows: u32,
        height: impl Fn(u32, u32) -> Option<Meters> + Sync,
    ) {
        let relief = self.relief;
        self.put_block(0, first, columns, rows, |column, row| {
            let height = relief.clamp(height(column, row)?);
            Some(T::from_millimeters(super::GroundHeight::of(height).0))
        });
    }

    /// Sets sample `(column, row)` to `height`, held within the relief.
    pub fn set_sample(&mut self, column: u32, row: u32, height: Meters) {
        let height = self.relief.clamp(height);
        self.put(
            column,
            row,
            T::from_millimeters(super::GroundHeight::of(height).0),
        );
    }

    /// Where sample `(column, row)` lies on the ground.
    pub fn sample_pos(column: u32, row: u32) -> Pos<Meters> {
        let step = 1.0 / f64::from(SAMPLES_PER_METER);
        Pos::new(
            GROUND_ORIGIN.x + f64::from(column) * step,
            GROUND_ORIGIN.y + f64::from(row) * step,
        )
    }

    /// The sample nearest `at`, the nearest one past the edge.
    pub fn sample_near(&self, at: Pos<Meters>) -> (u32, u32) {
        let first = Self::sample_pos(0, 0);
        let (columns, rows) = self.samples();
        let nearest = |along: f64, samples: u32| {
            ((along * f64::from(SAMPLES_PER_METER)).round().max(0.0) as u32).min(samples - 1)
        };
        (
            nearest(at.x - first.x, columns),
            nearest(at.y - first.y, rows),
        )
    }
}

impl GroundGrid<super::GroundHeight> {
    pub fn flat(size: GroundSize, relief: Relief) -> GroundGrid<super::GroundHeight> {
        GroundGrid::new(size, relief)
    }
}

impl GroundGrid<super::LiquidLevel> {
    /// No liquid anywhere over ground of `size`.
    pub fn dry(size: GroundSize, relief: Relief) -> GroundGrid<super::LiquidLevel> {
        GroundGrid::new(size, relief)
    }

    /// Whether no liquid lies anywhere: no tile says any does.
    pub fn is_dry(&self) -> bool {
        !self.is_said()
    }
}

impl GroundGrid<u8> {
    /// All the first index.
    pub fn plain(size: GroundSize) -> GroundGrid<u8> {
        GroundGrid::new(size, Relief::default())
    }

    /// A grid of `size` whose pixel `(column, row)` is the index `index(column, row)`.
    pub fn from_fn(size: GroundSize, index: impl Fn(u32, u32) -> u8 + Sync) -> GroundGrid<u8> {
        GroundGrid::filled(size, Relief::default(), index)
    }

    /// Pixels across and down.
    pub fn pixels(&self) -> (u32, u32) {
        self.size.paint_pixels()
    }

    /// This grid over a ground of `size`, kept from the top-left corner: what reaches past the
    /// new edge is cut, and new ground is made from the levels above.
    pub fn resized(&self, size: GroundSize) -> GroundGrid<u8> {
        resized(self, size)
    }

    /// Whether [`GroundGrid::window`] reads `stretch` from memory alone; where it doesn't, its blocks
    /// are noted for [`GroundGrid::read_missed`].
    pub(super) fn is_window_at_hand(&self, stretch: Stretch) -> bool {
        let (mut low, mut high) = self.ends_of(stretch);
        for level in stretch.level..=self.top() {
            let (first, ..) = self.locate(level, low.0, low.1);
            let (last, ..) = self.locate(level, high.0, high.1);
            let keys = (first.row..=last.row)
                .flat_map(|row| (first.column..=last.column).map(move |column| (column, row)))
                .map(|(column, row)| TileKey { level, column, row });
            let mut is_said = true;
            for key in keys {
                if !self.is_read(key) {
                    self.blocks_over(stretch).for_each(|key| self.miss(key));
                    return false;
                }
                let said = self.said_under(key).ok().flatten();
                is_said &= said.is_some_and(|tile| tile.is_said());
            }
            if is_said || level == self.top() {
                break;
            }
            // As far over its edges as a made value reads of the level above.
            let (last_x, last_y) = self.last_at(level + 1);
            low = (
                (low.0 >> 1).saturating_sub(1),
                (low.1 >> 1).saturating_sub(1),
            );
            high = (
                ((high.0 >> 1) + 2).min(last_x),
                ((high.1 >> 1) + 2).min(last_y),
            );
        }
        true
    }

    /// Works out what reads at hand of this paint found missing, what the files say there read
    /// with it: for a thread beside the one that reads.
    pub fn read_missed(&self) {
        let missed = std::mem::take(&mut *lock(&self.missed));
        missed.into_par_iter().for_each(|key| {
            self.block_of(key);
            let (column, row) = key.first();
            let first = (i64::from(column), i64::from(row));
            self.window(key.level, first, BLOCK_PIXELS, BLOCK_PIXELS);
        });
    }

    /// Sets pixel `(column, row)` to the index `index`.
    pub fn set(&mut self, column: u32, row: u32, index: u8) {
        self.put(column, row, index);
    }

    /// The middle of pixel `(column, row)` on the ground.
    pub fn pixel_pos(column: u32, row: u32) -> Pos<Meters> {
        let step = 1.0 / f64::from(SAMPLES_PER_METER);
        Pos::new(
            GROUND_ORIGIN.x + (f64::from(column) + 0.5) * step,
            GROUND_ORIGIN.y + (f64::from(row) + 0.5) * step,
        )
    }

    /// The indices a file or edit names in the tile at `key`, read where it isn't in memory.
    pub fn names_said_by(&self, key: TileKey) -> PaintNames {
        let Ok(Some(tile)) = self.base(key) else {
            return PaintNames::default();
        };
        let said = tile.values().into_iter();
        let said: Vec<u8> = said.filter(|&value| value != u8::UNSAID).collect();
        PaintNames::of(&said)
    }

    /// The indices the finest tile at `at` names, as it is read now: all it holds where it is in
    /// memory, else those the finest tile above it in memory holds, which names nothing it
    /// doesn't but now and then the index beside one.
    pub fn names_on(&self, at: TileAt) -> PaintNames {
        self.names_on_key(at.key())
    }

    /// The indices the tile at `key` names, as it is read now: all it holds where it is in
    /// memory, else those the finest tile above it in memory holds.
    pub fn names_on_key(&self, key: TileKey) -> PaintNames {
        let mut at = key;
        loop {
            if let Some(names) = self.cache.with(at, Tile::names) {
                return names;
            }
            if at.level >= self.top() {
                return PaintNames::of(&[u8::BLANK]);
            }
            at = at.parent();
        }
    }

    /// The ground painted by one of `numbers` both here and in `was`, tile by tile: all a tile covers
    /// where its pixels aren't in memory. Told once for as long as the two stand.
    pub fn painted_in_both(&self, was: &GroundGrid<u8>, numbers: PaintNames) -> Vec<Rect<Meters>> {
        if numbers.is_empty() {
            return Vec::new();
        }
        // The first is what lies wherever nothing is painted.
        if numbers.contains(u8::BLANK) {
            return vec![self.size.bounds()];
        }
        if let Some(known) = self.found_from(was, |found| found.painted_by(numbers).cloned()) {
            return known;
        }
        let said: BTreeSet<TileKey> = self.sources().into_iter().chain(was.sources()).collect();
        let in_both = |key: TileKey| {
            let names = [self, was].map(|paint| paint.names_on_key(key));
            if !names.iter().all(|names| names.meets(numbers)) {
                return None;
            }
            let pixels = [self, was].map(|paint| paint.cache.with(key, |tile| tile.values()));
            let [Some(now), Some(before)] = pixels else {
                return Some(key.rect(self.size));
            };
            let window = TileWindow::whole::<u8>().around(|column, row| {
                let at = (row * Tile::<u8>::SIDE + column) as usize;
                now[at] == before[at] && numbers.contains(now[at])
            })?;
            window.ground(key).intersection(&self.size.bounds())
        };
        let painted: Vec<Rect<Meters>> = said.into_iter().filter_map(in_both).collect();
        self.find_from(was, |found| {
            found.painted = Some((numbers, painted.clone()));
        });
        painted
    }

    /// Whether [`GroundGrid::painted_in_both`] has been told already, or tells without looking.
    pub fn told_in_both(&self, was: &GroundGrid<u8>, numbers: PaintNames) -> bool {
        let told = |found: &FoundApart<u8>| found.painted_by(numbers).map(|_| ());
        numbers.is_empty() || numbers.contains(u8::BLANK) || self.found_from(was, told).is_some()
    }

    /// The pixel under `at`.
    pub fn pixel_at(&self, at: Pos<Meters>) -> (u32, u32) {
        let (last_column, last_row) = self.last();
        let column = ((at.x - GROUND_ORIGIN.x) * f64::from(SAMPLES_PER_METER)).floor();
        let row = ((at.y - GROUND_ORIGIN.y) * f64::from(SAMPLES_PER_METER)).floor();
        (
            (column.max(0.0) as u32).min(last_column),
            (row.max(0.0) as u32).min(last_row),
        )
    }
}

impl GroundGrid<super::RainShare> {
    /// All of the downpour everywhere.
    pub fn everywhere(size: GroundSize) -> GroundGrid<super::RainShare> {
        GroundGrid::new(size, Relief::default())
    }

    /// A grid of `size` whose pixel `(column, row)` gets the share `share(column, row)`.
    pub fn from_fn(
        size: GroundSize,
        share: impl Fn(u32, u32) -> f64 + Sync,
    ) -> GroundGrid<super::RainShare> {
        GroundGrid::filled(size, Relief::default(), |column, row| {
            super::RainShare::of(share(column, row))
        })
    }

    /// This grid over a ground of `size`, kept from the top-left corner: what reaches past the
    /// new edge is cut, and new ground is made from the levels above.
    pub fn resized(&self, size: GroundSize) -> GroundGrid<super::RainShare> {
        resized(self, size)
    }
}

impl GroundGrid<super::AirWarmth> {
    /// The climate's own warmth everywhere.
    pub fn climates(size: GroundSize) -> GroundGrid<super::AirWarmth> {
        GroundGrid::new(size, Relief::default())
    }

    /// A grid of `size` whose pixel `(column, row)` lies `warmth(column, row)` warm at height
    /// zero.
    pub fn from_fn(
        size: GroundSize,
        warmth: impl Fn(u32, u32) -> Celsius + Sync,
    ) -> GroundGrid<super::AirWarmth> {
        GroundGrid::filled(size, Relief::default(), |column, row| {
            super::AirWarmth::of(warmth(column, row))
        })
    }

    /// This grid over a ground of `size`, kept from the top-left corner: what reaches past the
    /// new edge is cut, and new ground is made from the levels above.
    pub fn resized(&self, size: GroundSize) -> GroundGrid<super::AirWarmth> {
        resized(self, size)
    }
}

/// `ground` over a ground of `size`, its tiles kept from the top-left corner.
fn resized<T: Value>(ground: &GroundGrid<T>, size: GroundSize) -> GroundGrid<T> {
    let mut resized = GroundGrid::new(size, ground.relief);
    let keep = |key: &TileKey| {
        let (across, down) = size.tiles_at(key.level);
        key.column < across && key.row < down
    };
    resized.stored = Arc::new(
        ground
            .stored
            .iter()
            .filter(|(key, _)| keep(key))
            .map(|(key, part)| (*key, part.clone()))
            .collect(),
    );
    resized.edits = Arc::new(
        ground
            .edits
            .iter()
            .filter(|(key, _)| keep(key))
            .map(|(key, tile)| (*key, tile.clone()))
            .collect(),
    );
    let top = resized.top();
    resized.over_said = Arc::new(over(resized.sources(), top));
    resized
}

/// What a tile says, as memory holds it.
enum SaidTile<T: Value> {
    /// Nothing says anything there.
    Unsaid,
    Tile(Arc<Tile<T>>),
}

/// The tiles of a level `count` tiles along that hold the values `from` to `to` along it, each
/// with the first and the last of them it holds: a sampled tile holds the first sample of the
/// tile after it too, where it closes its edge.
fn tile_spans<T: Value>((from, to): (u32, u32), count: u32) -> Vec<(u32, (u32, u32))> {
    let closes = T::SAMPLED as u32;
    let first_tile = (from >> TILE_SHIFT).saturating_sub(closes);
    let last_tile = (to >> TILE_SHIFT).min(count - 1);
    (first_tile..=last_tile)
        .filter_map(|tile| {
            let first = (tile << TILE_SHIFT).max(from);
            let last = ((tile << TILE_SHIFT) + TILE_PIXELS - 1 + closes).min(to);
            (first <= last).then_some((tile, (first, last)))
        })
        .collect()
}

/// The tiles only one of `now` and `was` holds, or that they hold otherwise.
fn given_since<V: Clone + PartialEq>(
    now: &OrdMap<TileKey, V>,
    was: &OrdMap<TileKey, V>,
) -> BTreeSet<TileKey> {
    let apart = was.diff(now).map(|apart| match apart {
        DiffItem::Add(key, _) | DiffItem::Remove(key, _) => *key,
        DiffItem::Update { new: (key, _), .. } => *key,
    });
    apart.collect()
}

/// Every tile over the tiles at `keys`, up to the level `top`.
fn over(keys: impl IntoIterator<Item = TileKey>, top: u8) -> HashSet<TileKey> {
    let mut over = HashSet::new();
    for key in keys {
        let mut above = key;
        while above.level < top {
            above = above.parent();
            if !over.insert(above) {
                break;
            }
        }
    }
    over
}

/// Work on tiles one reader at a time each: the first reader to want a tile works it out, and the
/// rest wait for it rather than working it out again. A reader working on a tile only ever waits
/// for the turns of tiles that a reader of those never waits on in turn: reading a tile waits on
/// those above it, working out what is said over a tile on those under it. Work done in a turn
/// never hands any of itself to rayon: a rayon thread waiting on its share takes up other work
/// meanwhile, which may want a turn the thread itself holds further down its stack.
struct Turns<Key>(Mutex<HashMap<Key, Arc<Mutex<()>>>>);

impl<Key> Default for Turns<Key> {
    fn default() -> Turns<Key> {
        Turns(Mutex::default())
    }
}

impl<Key: Clone + Eq + Hash> Turns<Key> {
    /// What `work` comes to on the tile at `key`, once whoever works on it first is done, unless
    /// `done` finds it worked out by then.
    fn take<R>(&self, key: Key, done: impl Fn() -> Option<R>, work: impl FnOnce() -> R) -> R {
        let turn = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key.clone())
            .or_default()
            .clone();
        let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(done) = done() {
            return done;
        }
        let worked = work();
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&key);
        worked
    }
}
/// How many of a level's values past one of them the ground made from it lies, every finer level
/// together: each level reads three of its own values past what it is made from, half as far in
/// the values of the level above at each level down.
const MADE_REACH: f64 = 3.0;

/// How many values made at once are shared out among threads, and how many rows of them a share
/// is: few enough that a tile takes many threads, and enough that one is worth handing out.
const SHARED_OUT: usize = 1 << 15;
const ROWS_SHARED: u32 = 32;

/// How many values of a tile are worked out at the most only to tell whether they changed.
const FEW_VALUES: usize = 1024;

/// How many missed blocks a ground read at hand notes at the most: more than a view reads in a
/// frame, and what it leaves out it notes when it is read again.
const MOST_MISSED: usize = 4096;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The ground made of what an earlier load made since a later one took in from it, that comes out
/// otherwise by the limits: as it was told once its watch had grown so many times.
#[derive(Default)]
struct MadeSince {
    grown: usize,
    under: Arc<[Rect<Meters>]>,
}

/// The ground two grounds say otherwise, and the ground made of that.
#[derive(Clone)]
struct Differing<T> {
    /// Under the values one says otherwise than the other, as far as the ground made of their own
    /// level reaches.
    said: Vec<SaidOver>,
    /// Where the levels over `over` say otherwise with it.
    made: Vec<MadeOver>,
    /// What says otherwise of what tiles say, what one alone says of them among it.
    over: Vec<SaidOver>,
    /// The ground that comes out otherwise by the limits it is held within alone, with all that is
    /// made of it.
    beyond: Vec<Rect<Meters>>,
    /// What tells of more such ground, as the earlier of the two goes on being read.
    watching: Watching<T>,
}

impl<T> Default for Differing<T> {
    fn default() -> Differing<T> {
        Differing {
            said: Vec::new(),
            made: Vec::new(),
            over: Vec::new(),
            beyond: Vec::new(),
            watching: Watching::default(),
        }
    }
}

impl<T> Differing<T> {
    /// The ground outside which the two read the same.
    fn reach(&self) -> Vec<Rect<Meters>> {
        let made = self.made.iter().map(|over| over.reach);
        let said = self.said.iter().map(|over| over.on);
        said.chain(made)
            .chain(self.beyond.iter().copied())
            .collect()
    }
}

/// Ground under values of a level that say otherwise.
#[derive(Clone, Copy)]
struct SaidOver {
    on: Rect<Meters>,
    level: u8,
}

/// Ground read at a level to tell where it reads otherwise.
struct ToldOver {
    reach: Rect<Meters>,
    level: u8,
    /// Where in it finer levels than that say otherwise, and as far round as they may make it so.
    beside: Vec<Rect<Meters>>,
}

/// Ground that may read otherwise as it is made of levels that say otherwise.
#[derive(Clone, Copy)]
struct MadeOver {
    reach: Rect<Meters>,
    /// The coarsest of the levels that say otherwise with it.
    level: u8,
}

/// How many values of a level are looked at together, at the most, for which of them nothing says:
/// wider ground is taken for made wherever it may be.
const MOST_LOOKED_AT: usize = 128 * 128;

/// How many levels finer than what ground is made of it is read at to tell where it reads
/// otherwise, and how many of those samples each way are told of together before those that lie
/// together are joined.
const MADE_TOLD: u8 = 3;
const TOLD_CELL: u32 = 16;

/// How many samples ground is read at to tell at the most, a tile's: wider ground is read at
/// coarser ones, which tell it by wider stretches.
const MOST_TOLD: f64 = (TILE_PIXELS * TILE_PIXELS) as f64;

/// The tiles of an earlier load of a ground that read the same in a later one: none whose files
/// changed or that lie over them, nor any made from one of those.
#[derive(Clone)]
pub struct KeptGround<T: Value> {
    tainted: HashSet<TileKey>,
    /// The ground under the values that differ between the two, and under what is made of them.
    differing: Differing<T>,
    /// The ground outside which the two read the same.
    read_apart: Vec<Rect<Meters>>,
    /// The ground under the values one of the two says otherwise, those it alone says among them
    /// though both read alike there.
    said_apart: Vec<Rect<Meters>>,
    /// The ground outside which what is made of the levels above comes out the same in the two.
    drawn_apart: Vec<Rect<Meters>>,
    /// The ground made otherwise as the two end elsewhere.
    past_ends: Vec<Rect<Meters>>,
    made_since: Arc<Mutex<MadeSince>>,
    top: u8,
    from: GroundGrid<T>,
}

impl<T: Value> KeptGround<T> {
    /// Whether the tile at `key` reads the same in both: where the earlier load holds nothing of
    /// it, as though it was made from the levels above.
    pub fn keeps(&self, key: TileKey) -> bool {
        self.keeps_made(key, self.from.cache.made(key).unwrap_or(true))
    }

    /// Whether the block at `key` reads the same in both: no ground whose values differ lies
    /// under it, nor as near it as a block reads around itself.
    fn keeps_block(&self, key: BlockKey) -> bool {
        let read_apart = self.read_apart();
        if read_apart.is_empty() {
            return true;
        }
        let spacing = TileKey::spacing(key.level).0;
        let side = f64::from(BLOCK_PIXELS) * spacing;
        let around = f64::from(BLOCK_MARGIN + 1) * spacing;
        let block = Rect::new(
            Pos::new(
                GROUND_ORIGIN.x + f64::from(key.column) * side,
                GROUND_ORIGIN.y + f64::from(key.row) * side,
            ),
            Size::new(side, side),
        )
        .inflate(around, around);
        !(read_apart.iter()).any(|apart| apart.intersects(&block))
    }

    fn read_apart(&self) -> Vec<Rect<Meters>> {
        self.with_limits(&self.read_apart)
    }

    fn said_apart(&self) -> Vec<Rect<Meters>> {
        self.with_limits(&self.said_apart)
    }

    fn drawn_apart(&self) -> Vec<Rect<Meters>> {
        self.with_limits(&self.drawn_apart)
    }

    /// `apart` with the ground made of what the earlier load made since that the limits have come
    /// out otherwise: to be asked for once what it is told of is in hand.
    fn with_limits(&self, apart: &[Rect<Meters>]) -> Vec<Rect<Meters>> {
        apart.iter().chain(&*self.made_since()).copied().collect()
    }

    fn made_since(&self) -> Arc<[Rect<Meters>]> {
        let watching = &self.differing.watching;
        let grown = watching.grown();
        if grown == 0 {
            return Arc::default();
        }
        let mut since = lock(&self.made_since);
        if since.grown != grown {
            *since = MadeSince {
                grown,
                under: self.from.beyond_under(&watching.found()).into(),
            };
        }
        since.under.clone()
    }

    fn keeps_made(&self, key: TileKey, made: bool) -> bool {
        if self.tainted.contains(&key) {
            return false;
        }
        if !made {
            return true;
        }
        let on = key.whole_rect();
        let anew = (self.past_ends.iter()).chain(&self.differing.beyond);
        let since = self.made_since();
        if anew.chain(&*since).any(|anew| anew.intersects(&on)) {
            return false;
        }
        // What is made of a tile reads past the ground under it, into the tiles beside those over
        // it.
        let size = self.from.size;
        let mut read = key.whole_rect();
        (key.level + 1..=self.top).all(|above| {
            let past = MADE_REACH * TileKey::spacing(above).0;
            read = read.inflate(past, past);
            size.keys_within(above, read)
                .all(|above| !self.tainted.contains(&above))
        })
    }
}
