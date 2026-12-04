//! The values of the ground a process keeps at hand for whoever reads it a point at a time: a
//! block of a level's values as they finally read, said or made, worked out when a point of it
//! is first read. Every ground of the process keeps its blocks under one pool, in two ages: once
//! the blocks read or worked out lately come to half of what the pool may hold, every ground lets
//! go of the blocks nobody read since the time before, so however far its readers roam, their
//! blocks cost a process no more than the pool, and the blocks in use are never let go.

use bevy_platform::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};

use super::values::Value;
use crate::core::budget::{Held, Pool, Taken};
use crate::core::units::Bytes;

/// The blocks every ground of the process keeps between them.
pub static BLOCKS: Pool = Pool::new("ground blocks", Held::Memory);

pub(super) const BLOCK_SHIFT: u32 = 6;
/// Values along a block's side at every level, besides the seam samples share with the next.
pub(super) const BLOCK_PIXELS: u32 = 1 << BLOCK_SHIFT;

/// How many values past each edge a block knows the lowest and the highest of: as far as the
/// values a finer level makes inside it are made from.
pub(super) const BLOCK_MARGIN: u32 = 2;

/// One block of one level of a ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct BlockKey {
    pub(super) level: u8,
    pub(super) column: u32,
    pub(super) row: u32,
}

impl BlockKey {
    /// The block of `level` holding its value `(column, row)`, of a level `across` blocks wide
    /// and `down` high, and where in the block the value lies: past the last block, in the last.
    pub(super) fn holding<T: Value>(
        level: u8,
        (column, row): (u32, u32),
        (across, down): (u32, u32),
    ) -> (BlockKey, u32, u32) {
        let along = |at: u32, count: u32| {
            let block = (at >> BLOCK_SHIFT).min(count - 1);
            let local = (at - (block << BLOCK_SHIFT)).min(Block::<T>::SIDE - 1);
            (block, local)
        };
        let (column, x) = along(column, across);
        let (row, y) = along(row, down);
        (BlockKey { level, column, row }, x, y)
    }

    /// The first value of the level the block holds, across and down.
    pub(super) fn first(self) -> (u32, u32) {
        (self.column << BLOCK_SHIFT, self.row << BLOCK_SHIFT)
    }
}

/// A block's values row by row, with the lowest and the highest of them and of those around it.
pub(super) struct Block<T> {
    values: Values<T>,
    extremes: (T, T),
    around: (T, T),
    held: Taken,
}

enum Values<T> {
    All(T),
    Each(Box<[T]>),
}

impl<T: Value> Block<T> {
    /// Values along a block's side: one more for samples, whose blocks share their seams.
    pub(super) const SIDE: u32 = BLOCK_PIXELS + T::SAMPLED as u32;

    /// The block of the values `padded` holds: its own, row by row, within [`BLOCK_MARGIN`] more
    /// on every side.
    pub(super) fn of(padded: &[T]) -> Block<T> {
        let across = (Self::SIDE + 2 * BLOCK_MARGIN) as usize;
        let first = padded[0];
        let around = padded.iter().fold((first, first), |(low, high), &value| {
            (low.min(value), high.max(value))
        });
        let own = |y: usize| {
            let from = (y + BLOCK_MARGIN as usize) * across + BLOCK_MARGIN as usize;
            &padded[from..from + Self::SIDE as usize]
        };
        let corner = own(0)[0];
        let mut extremes = (corner, corner);
        for y in 0..Self::SIDE as usize {
            for &value in own(y) {
                extremes = (extremes.0.min(value), extremes.1.max(value));
            }
        }
        let values = if extremes.0 == extremes.1 {
            Values::All(corner)
        } else {
            Values::Each(
                (0..Self::SIDE as usize)
                    .flat_map(|y| own(y).iter().copied())
                    .collect(),
            )
        };
        let bytes = size_of::<Block<T>>()
            + match &values {
                Values::All(_) => 0,
                Values::Each(values) => values.len() * size_of::<T>(),
            };
        Block {
            values,
            extremes,
            around,
            held: BLOCKS.hold(bytes as u64),
        }
    }

    /// The bytes the block takes of memory.
    pub(super) fn bytes(&self) -> Bytes {
        self.held.bytes()
    }

    pub(super) fn at(&self, column: u32, row: u32) -> T {
        match &self.values {
            Values::All(value) => *value,
            Values::Each(values) => values[(row * Self::SIDE + column) as usize],
        }
    }

    /// The lowest and the highest of the block's values and of those within [`BLOCK_MARGIN`] of
    /// it.
    pub(super) fn extremes_around(&self) -> (T, T) {
        self.around
    }

    /// The highest of the block's values from `low` to `high`, both included.
    pub(super) fn highest(&self, low: (u32, u32), high: (u32, u32)) -> T {
        let last = Self::SIDE - 1;
        let high = (high.0.min(last), high.1.min(last));
        let low = (low.0.min(high.0), low.1.min(high.1));
        match &self.values {
            Values::All(value) => *value,
            Values::Each(_) if low == (0, 0) && high == (last, last) => self.extremes.1,
            Values::Each(values) => {
                let mut highest = values[(low.1 * Self::SIDE + low.0) as usize];
                for row in low.1..=high.1 {
                    let from = (row * Self::SIDE + low.0) as usize;
                    for &value in &values[from..=from + (high.0 - low.0) as usize] {
                        highest = highest.max(value);
                    }
                }
                highest
            }
        }
    }
}

/// The blocks of one ground at hand, shared by the copies of the ground that say the same.
pub(super) struct Blocks<T: Value> {
    /// The blocks, filed by key over shards of their own, so the many threads reading a ground at
    /// once mostly take different locks.
    shards: Box<[Shard<T>]>,
    count: AtomicUsize,
}

/// One shard of a ground's blocks, alone on its cache lines so locking it disturbs no other.
#[repr(align(128))]
struct Shard<T> {
    kept: RwLock<Ages<T>>,
}

/// A shard's blocks: those read since the pool was last full, and those read before it.
struct Ages<T> {
    young: HashMap<BlockKey, Arc<Block<T>>>,
    old: HashMap<BlockKey, Arc<Block<T>>>,
}

const SHARDS: usize = 64;

impl<T: Value> Blocks<T> {
    pub(super) fn new() -> Arc<Blocks<T>> {
        let blocks = Arc::new(Blocks {
            shards: (0..SHARDS)
                .map(|_| Shard {
                    kept: RwLock::new(Ages {
                        young: HashMap::new(),
                        old: HashMap::new(),
                    }),
                })
                .collect(),
            count: AtomicUsize::new(0),
        });
        let weak: Weak<dyn Aging> = Arc::downgrade(&blocks) as Weak<dyn Aging>;
        let mut registry = REGISTRY.lock().expect("the ground blocks registry");
        registry.retain(|blocks| blocks.strong_count() > 0);
        registry.push(weak);
        blocks
    }

    /// Blocks of its own holding what these hold.
    pub(super) fn fork(&self) -> Arc<Blocks<T>> {
        let forked = Blocks::new();
        let mut count = 0;
        for (from, to) in self.shards.iter().zip(forked.shards.iter()) {
            let kept = from.kept.read().expect("a ground blocks lock");
            let mut into = to.kept.write().expect("a ground blocks lock");
            into.young = kept.young.clone();
            into.old = kept.old.clone();
            count += into.young.len() + into.old.len();
        }
        forked.count.store(count, Ordering::Relaxed);
        forked
    }

    /// Takes in what `from` holds that these hold nothing of.
    pub(super) fn take_in(&self, from: &Blocks<T>) {
        let mut taken = 0;
        for (from, to) in from.shards.iter().zip(self.shards.iter()) {
            let kept = from.kept.read().expect("a ground blocks lock");
            let mut into = to.kept.write().expect("a ground blocks lock");
            for (key, block) in kept.young.iter().chain(kept.old.iter()) {
                if !into.young.contains_key(key) && !into.old.contains_key(key) {
                    into.old.insert(*key, block.clone());
                    taken += 1;
                }
            }
        }
        self.count.fetch_add(taken, Ordering::Relaxed);
    }

    /// Whether the block at `key` is at hand.
    pub(super) fn contains(&self, key: BlockKey) -> bool {
        let kept = self.shard(key).kept.read().expect("a ground blocks lock");
        kept.young.contains_key(&key) || kept.old.contains_key(&key)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.count.load(Ordering::Relaxed) == 0
    }

    /// How many blocks are at hand.
    pub(super) fn len(&self) -> usize {
        self.count.load(Ordering::Relaxed)
    }

    /// The bytes the blocks at hand take of memory.
    pub(super) fn bytes(&self) -> Bytes {
        let bytes = |blocks: &HashMap<BlockKey, Arc<Block<T>>>| -> u64 {
            blocks.values().map(|block| block.bytes().0).sum()
        };
        Bytes(
            self.shards
                .iter()
                .map(|shard| {
                    let kept = shard.kept.read().expect("a ground blocks lock");
                    bytes(&kept.young) + bytes(&kept.old)
                })
                .sum(),
        )
    }

    /// The block at `key`, while it is at hand.
    pub(super) fn get(&self, key: BlockKey) -> Option<Arc<Block<T>>> {
        let shard = self.shard(key);
        {
            let kept = shard.kept.read().expect("a ground blocks lock");
            if let Some(block) = kept.young.get(&key) {
                return Some(block.clone());
            }
            if !kept.old.contains_key(&key) {
                return None;
            }
        }
        let block = {
            let mut kept = shard.kept.write().expect("a ground blocks lock");
            let block = kept.old.remove(&key)?;
            kept.young.insert(key, block.clone());
            block
        };
        read_lately(block.bytes());
        Some(block)
    }

    /// Keeps `block` at hand at `key`, in place of what was.
    pub(super) fn insert(&self, key: BlockKey, block: Arc<Block<T>>) {
        let bytes = block.bytes();
        {
            let mut kept = self.shard(key).kept.write().expect("a ground blocks lock");
            let was = kept.old.remove(&key).is_some() | kept.young.insert(key, block).is_some();
            if !was {
                self.count.fetch_add(1, Ordering::Relaxed);
            }
        }
        read_lately(bytes);
    }

    /// Lets go of every block.
    pub(super) fn clear(&self) {
        if self.is_empty() {
            return;
        }
        for shard in &self.shards {
            let mut kept = shard.kept.write().expect("a ground blocks lock");
            kept.young = HashMap::new();
            kept.old = HashMap::new();
        }
        self.count.store(0, Ordering::Relaxed);
    }

    /// Lets go of the block at `key`.
    pub(super) fn remove(&self, key: BlockKey) {
        let mut kept = self.shard(key).kept.write().expect("a ground blocks lock");
        if kept.young.remove(&key).is_some() | kept.old.remove(&key).is_some() {
            self.count.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// Lets go of every block `drop` asks for.
    pub(super) fn remove_where(&self, drop: impl Fn(BlockKey) -> bool) {
        if self.is_empty() {
            return;
        }
        let mut dropped = 0;
        for shard in &self.shards {
            let mut kept = shard.kept.write().expect("a ground blocks lock");
            let before = kept.young.len() + kept.old.len();
            kept.young.retain(|key, _| !drop(*key));
            kept.old.retain(|key, _| !drop(*key));
            dropped += before - kept.young.len() - kept.old.len();
        }
        self.count.fetch_sub(dropped, Ordering::Relaxed);
    }

    fn shard(&self, key: BlockKey) -> &Shard<T> {
        let spread = (u64::from(key.column).wrapping_mul(0x9E37_79B9_7F4A_7C15))
            ^ (u64::from(key.row).wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
            ^ u64::from(key.level);
        &self.shards[(spread >> 32) as usize % SHARDS]
    }
}

/// What the pool asks of each ground's blocks as it ages them.
trait Aging: Send + Sync {
    /// Lets go of the blocks nobody read since it last aged, and has those read since be the
    /// next to go.
    fn age(&self);
}

impl<T: Value> Aging for Blocks<T> {
    fn age(&self) {
        let mut left = 0;
        for shard in &self.shards {
            let mut kept = shard.kept.write().expect("a ground blocks lock");
            kept.old = std::mem::take(&mut kept.young);
            left += kept.old.len();
        }
        self.count.store(left, Ordering::Relaxed);
    }
}

static REGISTRY: Mutex<Vec<Weak<dyn Aging>>> = Mutex::new(Vec::new());

/// The bytes of the blocks read or worked out since every ground's blocks last aged.
static LATELY: AtomicU64 = AtomicU64::new(0);

/// Notes `bytes` of blocks read or worked out, and ages every ground's blocks once those read
/// lately come to half of what the pool may hold: with the half kept from the time before, no
/// more than the pool may hold.
fn read_lately(bytes: Bytes) {
    let lately = LATELY.fetch_add(bytes.0, Ordering::Relaxed) + bytes.0;
    let full = |lately: u64| BLOCKS.most().is_some_and(|most| lately > most.0 / 2);
    if !full(lately) {
        return;
    }
    let mut registry = REGISTRY.lock().expect("the ground blocks registry");
    // Readers who find it full together age it once: the first through the lock.
    if !full(LATELY.load(Ordering::Relaxed)) {
        return;
    }
    LATELY.store(0, Ordering::Relaxed);
    registry.retain(|blocks| blocks.strong_count() > 0);
    for blocks in registry.iter().filter_map(Weak::upgrade) {
        blocks.age();
    }
}
