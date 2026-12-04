//! The tiles of the ground a process holds in memory: read from their files or made from the
//! levels above them as someone asks, and let go of again, the least lately used first, once
//! every ground of the process together holds more than [`RESIDENT_BUDGET`], so however far its
//! players and views roam, the ground costs a process no more than that, besides what is held
//! on purpose. A tile let go of and read in again unchanged is the same revision it was, so what
//! was drawn of it stays as it is.

use bevy_platform::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard, Weak};

use super::TileKey;
use super::tile::Tile;
use super::values::Value;

/// The bytes of tiles every ground of a process may keep between them, besides those held.
pub const RESIDENT_BUDGET: u64 = 512 * 1024 * 1024;

/// The tiles of one ground resident in memory, shared by the copies of the ground that say the
/// same, each with when it was last read and how many hold it.
pub(super) struct Cache<T: Value> {
    /// The tiles, filed by key over shards of their own, so the many threads reading a ground at
    /// once mostly take different locks.
    shards: Box<[Shard<T>]>,
    bytes: AtomicU64,
}

/// One shard of a cache's tiles, alone on its cache lines so locking it disturbs no other.
#[repr(align(128))]
struct Shard<T: Value> {
    tiles: RwLock<Filed<T>>,
}

struct Filed<T> {
    resident: HashMap<TileKey, Resident<T>>,
    /// Tiles the budget let go of that nothing changed since, as they were.
    let_go: HashMap<TileKey, LetGo>,
}

/// How many shards a cache files its tiles over.
const SHARDS: usize = 64;

/// How many tiles let go of each shard remembers, the most lately used: a tile it forgot is a new
/// revision when read in again.
const LET_GO_PER_SHARD: usize = 256;

struct Resident<T> {
    tile: Arc<Tile<T>>,
    used: AtomicU64,
    holds: AtomicU32,
}

#[derive(Clone, Copy)]
struct LetGo {
    revision: u64,
    made: bool,
    used: u64,
}

impl<T: Value> Cache<T> {
    pub(super) fn new() -> Arc<Cache<T>> {
        let cache = Arc::new(Cache {
            shards: (0..SHARDS)
                .map(|_| Shard {
                    tiles: RwLock::new(Filed {
                        resident: HashMap::new(),
                        let_go: HashMap::new(),
                    }),
                })
                .collect(),
            bytes: AtomicU64::new(0),
        });
        let weak: Weak<dyn Evict> = Arc::downgrade(&cache) as Weak<dyn Evict>;
        let mut registry = registry().lock().expect("the ground registry");
        registry.retain(|cache| cache.strong_count() > 0);
        registry.push(weak);
        drop(registry);
        cache
    }

    /// A cache of its own holding what this one holds, but for the tiles `keep` refuses, given
    /// each tile's key and whether it was made from the level above.
    pub(super) fn fork(&self, keep: impl Fn(TileKey, bool) -> bool) -> Arc<Cache<T>> {
        let forked = Cache::new();
        let mut bytes = 0;
        for (from, to) in self.shards.iter().zip(forked.shards.iter()) {
            let tiles = from.tiles.read().expect("a ground cache lock");
            let mut into = to.tiles.write().expect("a ground cache lock");
            into.let_go = tiles
                .let_go
                .iter()
                .filter(|(key, let_go)| keep(**key, let_go.made))
                .map(|(key, let_go)| (*key, *let_go))
                .collect();
            for (key, resident) in tiles.resident.iter() {
                if keep(*key, resident.tile.made) {
                    bytes += resident.tile.bytes();
                    into.resident.insert(
                        *key,
                        Resident {
                            tile: resident.tile.clone(),
                            used: AtomicU64::new(resident.used.load(Ordering::Relaxed)),
                            holds: AtomicU32::new(0),
                        },
                    );
                }
            }
        }
        forked.bytes.store(bytes, Ordering::Relaxed);
        TOTAL.fetch_add(bytes, Ordering::Relaxed);
        forked
    }

    /// Takes in what `from` holds that this one holds nothing of, but for the tiles `keep`
    /// refuses, given each tile's key and whether it was made from the level above.
    pub(super) fn take_in(&self, from: &Cache<T>, keep: impl Fn(TileKey, bool) -> bool) {
        let mut bytes = 0;
        for (from, to) in from.shards.iter().zip(self.shards.iter()) {
            let tiles = from.tiles.read().expect("a ground cache lock");
            let mut into = to.tiles.write().expect("a ground cache lock");
            let into = &mut *into;
            for (key, let_go) in &tiles.let_go {
                if !into.resident.contains_key(key)
                    && !into.let_go.contains_key(key)
                    && keep(*key, let_go.made)
                {
                    into.let_go.insert(*key, *let_go);
                }
            }
            for (key, resident) in &tiles.resident {
                if into.resident.contains_key(key) || !keep(*key, resident.tile.made) {
                    continue;
                }
                into.let_go.remove(key);
                bytes += resident.tile.bytes();
                into.resident.insert(
                    *key,
                    Resident {
                        tile: resident.tile.clone(),
                        used: AtomicU64::new(resident.used.load(Ordering::Relaxed)),
                        holds: AtomicU32::new(0),
                    },
                );
            }
        }
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
        if TOTAL.fetch_add(bytes, Ordering::Relaxed) + bytes > RESIDENT_BUDGET {
            settle_budget();
        }
    }

    /// The tile at `key`, while it is resident.
    pub(super) fn get(&self, key: TileKey) -> Option<Arc<Tile<T>>> {
        let tiles = self.read(key);
        let resident = tiles.resident.get(&key)?;
        resident.touch();
        Some(resident.tile.clone())
    }

    /// Reads `read` of the tile at `key` while it is resident, without taking hold of it.
    pub(super) fn with<R>(&self, key: TileKey, read: impl FnOnce(&Tile<T>) -> R) -> Option<R> {
        let tiles = self.read(key);
        let resident = tiles.resident.get(&key)?;
        resident.touch();
        Some(read(&resident.tile))
    }

    /// Whether the tile at `key` was made from the level above, as it is resident or was when let
    /// go of: none where the cache holds nothing of it.
    pub(super) fn made(&self, key: TileKey) -> Option<bool> {
        let tiles = self.read(key);
        match tiles.resident.get(&key) {
            Some(resident) => Some(resident.tile.made),
            None => tiles.let_go.get(&key).map(|let_go| let_go.made),
        }
    }

    pub(super) fn contains(&self, key: TileKey) -> bool {
        self.read(key).resident.contains_key(&key)
    }

    /// The revision of the tile at `key`, resident or let go of as it was: none where it was never
    /// read, or changed since it was let go of.
    pub(super) fn revision(&self, key: TileKey) -> Option<u64> {
        let tiles = self.read(key);
        match tiles.resident.get(&key) {
            Some(resident) => Some(resident.tile.revision),
            None => tiles.let_go.get(&key).map(|let_go| let_go.revision),
        }
    }

    /// Keeps `tile` resident at `key`, in place of what was, letting go of the least lately used
    /// tiles of every ground once the process holds more than its budget.
    pub(super) fn insert(&self, key: TileKey, tile: Arc<Tile<T>>) {
        self.keep(key, tile, false);
    }

    /// Keeps `tile`, read in anew as the tile at `key` reads, resident as [`Cache::insert`] does:
    /// the revision it was when let go of, where nothing changed it since. The tile as kept.
    pub(super) fn insert_read(&self, key: TileKey, tile: Arc<Tile<T>>) -> Arc<Tile<T>> {
        self.keep(key, tile, true)
    }

    fn keep(&self, key: TileKey, mut tile: Arc<Tile<T>>, as_was: bool) -> Arc<Tile<T>> {
        tick();
        let added = tile.bytes();
        {
            let mut tiles = self.write(key);
            if let Some(let_go) = tiles.let_go.remove(&key)
                && as_was
                && let_go.revision != tile.revision
            {
                Arc::make_mut(&mut tile).revision = let_go.revision;
            }
            let holds = match tiles.resident.remove(&key) {
                Some(old) => {
                    self.bytes.fetch_sub(old.tile.bytes(), Ordering::Relaxed);
                    TOTAL.fetch_sub(old.tile.bytes(), Ordering::Relaxed);
                    old.holds.load(Ordering::Relaxed)
                }
                None => 0,
            };
            tiles.resident.insert(
                key,
                Resident {
                    tile: tile.clone(),
                    used: AtomicU64::new(now()),
                    holds: AtomicU32::new(holds),
                },
            );
        }
        self.bytes.fetch_add(added, Ordering::Relaxed);
        if TOTAL.fetch_add(added, Ordering::Relaxed) + added > RESIDENT_BUDGET {
            settle_budget();
        }
        tile
    }

    /// Changes the resident tile at `key` by `change`, in place where nobody else reads it: one
    /// let go of reads anew when read in again.
    pub(super) fn update(&self, key: TileKey, change: impl FnOnce(&mut Tile<T>)) {
        let mut tiles = self.write(key);
        tiles.let_go.remove(&key);
        if let Some(resident) = tiles.resident.get_mut(&key) {
            change(Arc::make_mut(&mut resident.tile));
        }
    }

    /// Lets go of the tile at `key`, held or not, as changed, where `drop` asks for it given
    /// whether it was made from the level above.
    pub(super) fn remove_if(&self, key: TileKey, drop: impl FnOnce(bool) -> bool) {
        let mut tiles = self.write(key);
        let made = match (tiles.resident.get(&key), tiles.let_go.get(&key)) {
            (Some(resident), _) => resident.tile.made,
            (None, Some(let_go)) => let_go.made,
            (None, None) => return,
        };
        if !drop(made) {
            return;
        }
        tiles.let_go.remove(&key);
        if let Some(resident) = tiles.resident.remove(&key) {
            self.bytes
                .fetch_sub(resident.tile.bytes(), Ordering::Relaxed);
            TOTAL.fetch_sub(resident.tile.bytes(), Ordering::Relaxed);
        }
    }

    /// Lets go of every tile `drop` asks for, given its key and whether it was made from the level
    /// above, held or not, as changed.
    pub(super) fn remove_where(&self, drop: impl Fn(TileKey, bool) -> bool) {
        for shard in &self.shards {
            let mut tiles = shard.tiles.write().expect("a ground cache lock");
            tiles.let_go.retain(|key, let_go| !drop(*key, let_go.made));
            tiles.resident.retain(|key, resident| {
                let keep = !drop(*key, resident.tile.made);
                if !keep {
                    self.bytes
                        .fetch_sub(resident.tile.bytes(), Ordering::Relaxed);
                    TOTAL.fetch_sub(resident.tile.bytes(), Ordering::Relaxed);
                }
                keep
            });
        }
    }

    /// How many tiles the cache holds.
    pub(super) fn len(&self) -> usize {
        self.shards
            .iter()
            .map(|shard| {
                shard
                    .tiles
                    .read()
                    .expect("a ground cache lock")
                    .resident
                    .len()
            })
            .sum()
    }

    /// Keeps the tile at `key` from being let go of until as many [`Cache::release`]s.
    pub(super) fn hold(&self, key: TileKey) -> bool {
        let tiles = self.read(key);
        tiles.resident.get(&key).is_some_and(|resident| {
            resident.holds.fetch_add(1, Ordering::Relaxed);
            true
        })
    }

    pub(super) fn release(&self, key: TileKey) {
        let tiles = self.read(key);
        if let Some(resident) = tiles.resident.get(&key) {
            let _ = resident
                .holds
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |holds| {
                    holds.checked_sub(1)
                });
        }
    }
}

impl<T: Value> Cache<T> {
    fn shard(&self, key: TileKey) -> &Shard<T> {
        let spread = (u64::from(key.column).wrapping_mul(0x9E37_79B9_7F4A_7C15))
            ^ (u64::from(key.row).wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
            ^ u64::from(key.level);
        &self.shards[(spread >> 32) as usize % SHARDS]
    }

    fn read(&self, key: TileKey) -> RwLockReadGuard<'_, Filed<T>> {
        self.shard(key).tiles.read().expect("a ground cache lock")
    }

    fn write(&self, key: TileKey) -> RwLockWriteGuard<'_, Filed<T>> {
        self.shard(key).tiles.write().expect("a ground cache lock")
    }
}

impl<T> Filed<T> {
    /// Remembers a tile let go of, forgetting the least lately used one past the shard's share.
    fn remember(&mut self, key: TileKey, let_go: LetGo) {
        if self.let_go.len() >= LET_GO_PER_SHARD
            && let Some(oldest) = self
                .let_go
                .iter()
                .min_by_key(|(_, let_go)| let_go.used)
                .map(|(key, _)| *key)
        {
            self.let_go.remove(&oldest);
        }
        self.let_go.insert(key, let_go);
    }
}

impl<T> Resident<T> {
    /// Marks it read now, writing only when that changes when it was last read, so readers on
    /// many threads don't contend for its line.
    fn touch(&self) {
        let now = now();
        if self.used.load(Ordering::Relaxed) != now {
            self.used.store(now, Ordering::Relaxed);
        }
    }
}

impl<T: Value> Drop for Cache<T> {
    fn drop(&mut self) {
        TOTAL.fetch_sub(*self.bytes.get_mut(), Ordering::Relaxed);
    }
}

/// What the budget asks of each ground's cache.
trait Evict: Send + Sync {
    /// When each tile not held was last read, with its key, and how many bytes it holds.
    fn idle(&self, into: &mut Vec<(u64, TileKey, u64)>);
    fn evict(&self, key: TileKey, before: u64);
}

impl<T: Value> Evict for Cache<T> {
    fn idle(&self, into: &mut Vec<(u64, TileKey, u64)>) {
        for shard in &self.shards {
            let tiles = shard.tiles.read().expect("a ground cache lock");
            into.extend(
                tiles
                    .resident
                    .iter()
                    .filter(|(_, resident)| resident.holds.load(Ordering::Relaxed) == 0)
                    .map(|(key, resident)| {
                        (
                            resident.used.load(Ordering::Relaxed),
                            *key,
                            resident.tile.bytes(),
                        )
                    }),
            );
        }
    }

    /// Lets go of the tile at `key` unless it is held, or was read since `before`.
    fn evict(&self, key: TileKey, before: u64) {
        let mut tiles = self.write(key);
        let idle = tiles.resident.get(&key).is_some_and(|resident| {
            resident.holds.load(Ordering::Relaxed) == 0
                && resident.used.load(Ordering::Relaxed) <= before
        });
        if idle && let Some(resident) = tiles.resident.remove(&key) {
            self.bytes
                .fetch_sub(resident.tile.bytes(), Ordering::Relaxed);
            TOTAL.fetch_sub(resident.tile.bytes(), Ordering::Relaxed);
            tiles.remember(
                key,
                LetGo {
                    revision: resident.tile.revision,
                    made: resident.tile.made,
                    used: resident.used.load(Ordering::Relaxed),
                },
            );
        }
    }
}

fn registry() -> &'static Mutex<Vec<Weak<dyn Evict>>> {
    static REGISTRY: Mutex<Vec<Weak<dyn Evict>>> = Mutex::new(Vec::new());
    &REGISTRY
}

static CLOCK: AtomicU64 = AtomicU64::new(1);
/// The bytes every cache of the process holds between them.
static TOTAL: AtomicU64 = AtomicU64::new(0);

fn now() -> u64 {
    CLOCK.load(Ordering::Relaxed)
}

fn tick() {
    CLOCK.fetch_add(1, Ordering::Relaxed);
}

/// Lets go of the least lately used tiles of every ground, those not held, until the process
/// holds a tenth less than its budget, once it holds more.
fn settle_budget() {
    let mut registry = registry().lock().expect("the ground registry");
    registry.retain(|cache| cache.strong_count() > 0);
    let caches: Vec<Arc<dyn Evict>> = registry.iter().filter_map(Weak::upgrade).collect();
    drop(registry);
    let total = TOTAL.load(Ordering::Relaxed);
    if total <= RESIDENT_BUDGET {
        return;
    }
    let mut idle: Vec<(u64, usize, TileKey, u64)> = Vec::new();
    let mut found = Vec::new();
    for (index, cache) in caches.iter().enumerate() {
        found.clear();
        cache.idle(&mut found);
        idle.extend(
            found
                .iter()
                .map(|&(used, key, bytes)| (used, index, key, bytes)),
        );
    }
    idle.sort_unstable_by_key(|&(used, ..)| used);
    let target = RESIDENT_BUDGET - RESIDENT_BUDGET / 10;
    let mut left = total;
    for (used, index, key, bytes) in idle {
        if left <= target {
            break;
        }
        caches[index].evict(key, used);
        left = left.saturating_sub(bytes);
    }
}
