//! What a process keeps at hand of things it can work out again, under a pool, in two ages: once
//! what was read or worked out lately comes to half of what the pool may hold, every cache under
//! the pool lets go of what nobody read since the time before. So however far its readers roam,
//! what they keep costs the process no more than the pool, and what is in use is never let go.

use std::hash::{BuildHasher, Hash};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};

use bevy_platform::collections::HashMap;
use bevy_platform::hash::FixedHasher;

use crate::core::budget::Pool;
use crate::core::units::Bytes;

/// The ages of everything kept under one pool: every [`Aged`] cache under it ages with the rest.
pub struct Ages {
    pool: &'static Pool,
    /// The bytes read or worked out since the caches last aged.
    lately: AtomicU64,
    caches: Mutex<Vec<Weak<dyn Aging>>>,
}

impl Ages {
    pub const fn new(pool: &'static Pool) -> Ages {
        Ages {
            pool,
            lately: AtomicU64::new(0),
            caches: Mutex::new(Vec::new()),
        }
    }

    /// Notes `bytes` read or worked out, and ages every cache once those lately come to half of
    /// what the pool may hold: with the half kept from the time before, no more than it may.
    fn read(&self, bytes: Bytes) {
        let lately = self.lately.fetch_add(bytes.0, Ordering::Relaxed) + bytes.0;
        let full = |lately: u64| self.pool.most().is_some_and(|most| lately > most.0 / 2);
        if !full(lately) {
            return;
        }
        let mut caches = self.caches.lock().expect("the aged caches");
        // Readers who find it full together age it once: the first through the lock.
        if !full(self.lately.load(Ordering::Relaxed)) {
            return;
        }
        self.lately.store(0, Ordering::Relaxed);
        caches.retain(|cache| cache.strong_count() > 0);
        for cache in caches.iter().filter_map(Weak::upgrade) {
            cache.age();
        }
    }
}

/// What an [`Aged`] cache keeps: something that knows the bytes it takes of its pool.
pub trait Kept: Send + Sync + 'static {
    fn bytes(&self) -> Bytes;
}

/// Things kept at hand by key under a pool's [`Ages`].
pub struct Aged<K, V> {
    ages: &'static Ages,
    /// What is kept, filed by key over shards of their own, so the many threads reading at once
    /// mostly take different locks.
    shards: Box<[Shard<K, V>]>,
    count: AtomicUsize,
}

/// One shard of a cache, alone on its cache lines so locking it disturbs no other.
#[repr(align(128))]
struct Shard<K, V> {
    kept: RwLock<TwoAges<K, V>>,
}

/// A shard's keep: what was read since the caches last aged, and what was read before it.
struct TwoAges<K, V> {
    young: HashMap<K, Arc<V>>,
    old: HashMap<K, Arc<V>>,
}

const SHARDS: usize = 64;

impl<K, V> Aged<K, V>
where
    K: Copy + Eq + Hash + Send + Sync + 'static,
    V: Kept,
{
    pub fn new(ages: &'static Ages) -> Arc<Aged<K, V>> {
        let cache = Arc::new(Aged {
            ages,
            shards: (0..SHARDS)
                .map(|_| Shard {
                    kept: RwLock::new(TwoAges {
                        young: HashMap::new(),
                        old: HashMap::new(),
                    }),
                })
                .collect(),
            count: AtomicUsize::new(0),
        });
        let weak: Weak<dyn Aging> = Arc::downgrade(&cache) as Weak<dyn Aging>;
        let mut caches = ages.caches.lock().expect("the aged caches");
        caches.retain(|cache| cache.strong_count() > 0);
        caches.push(weak);
        cache
    }

    /// A cache of its own keeping what this one keeps.
    pub fn fork(&self) -> Arc<Aged<K, V>> {
        let forked = Aged::new(self.ages);
        let mut count = 0;
        for (from, to) in self.shards.iter().zip(forked.shards.iter()) {
            let kept = from.kept.read().expect("an aged cache lock");
            let mut into = to.kept.write().expect("an aged cache lock");
            into.young = kept.young.clone();
            into.old = kept.old.clone();
            count += into.young.len() + into.old.len();
        }
        forked.count.store(count, Ordering::Relaxed);
        forked
    }

    /// Takes in what `from` keeps that this keeps nothing of.
    pub fn take_in(&self, from: &Aged<K, V>) {
        let mut taken = 0;
        for (from, to) in from.shards.iter().zip(self.shards.iter()) {
            let kept = from.kept.read().expect("an aged cache lock");
            let mut into = to.kept.write().expect("an aged cache lock");
            for (key, value) in kept.young.iter().chain(kept.old.iter()) {
                if !into.young.contains_key(key) && !into.old.contains_key(key) {
                    into.old.insert(*key, value.clone());
                    taken += 1;
                }
            }
        }
        self.count.fetch_add(taken, Ordering::Relaxed);
    }

    pub fn contains(&self, key: K) -> bool {
        let kept = self.shard(key).kept.read().expect("an aged cache lock");
        kept.young.contains_key(&key) || kept.old.contains_key(&key)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.count.load(Ordering::Relaxed)
    }

    /// The bytes everything kept takes of memory.
    pub fn bytes(&self) -> Bytes {
        let bytes =
            |kept: &HashMap<K, Arc<V>>| -> u64 { kept.values().map(|value| value.bytes().0).sum() };
        Bytes(
            self.shards
                .iter()
                .map(|shard| {
                    let kept = shard.kept.read().expect("an aged cache lock");
                    bytes(&kept.young) + bytes(&kept.old)
                })
                .sum(),
        )
    }

    /// What is kept at `key`, read now.
    pub fn get(&self, key: K) -> Option<Arc<V>> {
        let shard = self.shard(key);
        {
            let kept = shard.kept.read().expect("an aged cache lock");
            if let Some(value) = kept.young.get(&key) {
                return Some(value.clone());
            }
            if !kept.old.contains_key(&key) {
                return None;
            }
        }
        let value = {
            let mut kept = shard.kept.write().expect("an aged cache lock");
            let value = kept.old.remove(&key)?;
            kept.young.insert(key, value.clone());
            value
        };
        self.ages.read(value.bytes());
        Some(value)
    }

    /// Keeps `value` at `key`, in place of what was.
    pub fn insert(&self, key: K, value: Arc<V>) {
        let bytes = value.bytes();
        {
            let mut kept = self.shard(key).kept.write().expect("an aged cache lock");
            let was = kept.old.remove(&key).is_some() | kept.young.insert(key, value).is_some();
            if !was {
                self.count.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.ages.read(bytes);
    }

    /// Lets go of everything.
    pub fn clear(&self) {
        if self.is_empty() {
            return;
        }
        for shard in &self.shards {
            let mut kept = shard.kept.write().expect("an aged cache lock");
            kept.young = HashMap::new();
            kept.old = HashMap::new();
        }
        self.count.store(0, Ordering::Relaxed);
    }

    /// Lets go of what is kept at `key`.
    pub fn remove(&self, key: K) {
        let mut kept = self.shard(key).kept.write().expect("an aged cache lock");
        if kept.young.remove(&key).is_some() | kept.old.remove(&key).is_some() {
            self.count.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// Lets go of everything kept at a key `drop` asks for.
    pub fn remove_where(&self, drop: impl Fn(K) -> bool) {
        if self.is_empty() {
            return;
        }
        let mut dropped = 0;
        for shard in &self.shards {
            let mut kept = shard.kept.write().expect("an aged cache lock");
            let before = kept.young.len() + kept.old.len();
            kept.young.retain(|key, _| !drop(*key));
            kept.old.retain(|key, _| !drop(*key));
            dropped += before - kept.young.len() - kept.old.len();
        }
        self.count.fetch_sub(dropped, Ordering::Relaxed);
    }

    fn shard(&self, key: K) -> &Shard<K, V> {
        &self.shards[(FixedHasher.hash_one(key) >> 32) as usize % SHARDS]
    }
}

/// What a pool's ages ask of each cache under it.
trait Aging: Send + Sync {
    /// Lets go of what nobody read since it last aged, and has what was read since be the next
    /// to go.
    fn age(&self);
}

impl<K, V> Aging for Aged<K, V>
where
    K: Copy + Eq + Hash + Send + Sync + 'static,
    V: Kept,
{
    fn age(&self) {
        let mut left = 0;
        for shard in &self.shards {
            let mut kept = shard.kept.write().expect("an aged cache lock");
            kept.old = std::mem::take(&mut kept.young);
            left += kept.old.len();
        }
        self.count.store(left, Ordering::Relaxed);
    }
}
