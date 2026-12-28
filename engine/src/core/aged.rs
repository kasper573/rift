//! What a process keeps at hand of things it can work out again, under a pool, in two ages: once
//! what was read or worked out lately comes to half of what the pool may hold, every cache under
//! the pool lets go of what nobody read since the time before. So however far its readers roam,
//! what they keep costs the process no more than the pool. What someone can't wait to have worked
//! out again they hold by its key, and it stays through every age for as long as they do. What is
//! held counts toward the pool first, and what nobody holds gets the rest: a pool too small for
//! what is held is exceeded by it, as its numbers tell.

use std::hash::{BuildHasher, Hash};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};

use bevy_platform::collections::HashMap;
use bevy_platform::hash::FixedHasher;

use crate::core::budget::{Pool, Taken};
use crate::core::units::Bytes;

/// The ages of everything kept under one pool: every [`Aged`] cache under it ages with the rest.
pub struct Ages {
    pool: &'static Pool,
    /// The bytes read or worked out since the caches last aged.
    lately: AtomicU64,
    /// The bytes of what is held.
    held: AtomicU64,
    caches: Mutex<Vec<Weak<dyn Aging>>>,
}

impl Ages {
    pub const fn new(pool: &'static Pool) -> Ages {
        Ages {
            pool,
            lately: AtomicU64::new(0),
            held: AtomicU64::new(0),
            caches: Mutex::new(Vec::new()),
        }
    }

    /// Notes `bytes` read or worked out, and ages every cache once those lately come to half of
    /// what the pool has for what nobody holds: with the half kept from the time before, no more
    /// than it has.
    fn read(&self, bytes: Bytes) {
        let lately = self.lately.fetch_add(bytes.0, Ordering::Relaxed) + bytes.0;
        let full = |lately: u64| self.unheld().is_some_and(|unheld| lately > unheld / 2);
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

impl Ages {
    /// The bytes the pool has for what nobody holds: what the held leaves of it, and a share of
    /// it at the least, so a pool too small for what is held still keeps what it is asked for
    /// from one read to the next, rather than working it out at every one.
    fn unheld(&self) -> Option<u64> {
        let most = self.pool.most()?.0;
        let held = self.held.load(Ordering::Relaxed);
        Some(most.saturating_sub(held).max(most / LEAST_UNHELD))
    }

    /// Notes `bytes` as held by the pool until what this hands back is dropped.
    pub fn take(&self, bytes: Bytes) -> Taken {
        self.pool.hold(bytes.0)
    }

    fn hold(&self, bytes: Bytes) {
        self.held.fetch_add(bytes.0, Ordering::Relaxed);
    }

    fn let_go(&self, bytes: Bytes) {
        let _ = self
            .held
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |held| {
                Some(held.saturating_sub(bytes.0))
            });
    }
}

/// The share of a pool that what nobody holds always has: one in this many.
const LEAST_UNHELD: u64 = 4;

/// A hold on what [`Aged`] caches keep at some of their keys, let go when it is dropped.
#[derive(Default)]
pub struct AgedHold(Vec<Box<dyn Send + Sync>>);

impl AgedHold {
    /// This hold and `other` as one.
    pub fn and(mut self, other: AgedHold) -> AgedHold {
        self.0.extend(other.0);
        self
    }
}

/// The keys of one cache a hold is on.
struct HeldKeys<K, V>
where
    K: Copy + Eq + Hash + Send + Sync + 'static,
    V: Kept,
{
    cache: Arc<Aged<K, V>>,
    keys: Box<[K]>,
}

impl<K, V> Drop for HeldKeys<K, V>
where
    K: Copy + Eq + Hash + Send + Sync + 'static,
    V: Kept,
{
    fn drop(&mut self) {
        for &key in &self.keys {
            self.cache.let_go(key);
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

/// A shard's keep: what was read since the caches last aged, what was read before it, and what
/// is held, whenever it was read.
struct TwoAges<K, V> {
    young: HashMap<K, Arc<V>>,
    old: HashMap<K, Arc<V>>,
    /// Every key someone holds, with how many do and what is kept at it, if anything is yet.
    held: HashMap<K, (u32, Option<Arc<V>>)>,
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
                        held: HashMap::new(),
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

    /// A cache of its own keeping what this one keeps at the keys `keep` says.
    pub fn fork(&self, keep: impl Fn(K) -> bool) -> Arc<Aged<K, V>> {
        let forked = Aged::new(self.ages);
        let mut count = 0;
        for (from, to) in self.shards.iter().zip(forked.shards.iter()) {
            let kept = from.kept.read().expect("an aged cache lock");
            let mut into = to.kept.write().expect("an aged cache lock");
            let kept_of = |aged: &HashMap<K, Arc<V>>| -> HashMap<K, Arc<V>> {
                let kept = aged.iter().filter(|(key, _)| keep(**key));
                kept.map(|(key, value)| (*key, value.clone())).collect()
            };
            into.young = kept_of(&kept.young);
            into.old = kept_of(&kept.old);
            let held = kept
                .held
                .iter()
                .filter(|(key, _)| keep(**key))
                .filter_map(|(key, (_, value))| Some((*key, value.clone()?)));
            into.old.extend(held);
            count += into.young.len() + into.old.len();
        }
        forked.count.store(count, Ordering::Relaxed);
        forked
    }

    /// Takes in what `from` keeps, at the keys `keep` says, that this keeps nothing of.
    pub fn take_in(&self, from: &Aged<K, V>, keep: impl Fn(K) -> bool) {
        let mut taken = 0;
        for (from, to) in from.shards.iter().zip(self.shards.iter()) {
            let kept = from.kept.read().expect("an aged cache lock");
            let mut into = to.kept.write().expect("an aged cache lock");
            let held = kept
                .held
                .iter()
                .filter_map(|(key, (_, value))| Some((key, value.as_ref()?)));
            for (key, value) in kept.young.iter().chain(kept.old.iter()).chain(held) {
                if into.young.contains_key(key) || into.old.contains_key(key) || !keep(*key) {
                    continue;
                }
                match into.held.get_mut(key) {
                    Some((_, Some(_))) => continue,
                    Some((_, at_hand)) => {
                        self.ages.hold(value.bytes());
                        *at_hand = Some(value.clone());
                    }
                    None => {
                        into.old.insert(*key, value.clone());
                    }
                }
                taken += 1;
            }
        }
        self.count.fetch_add(taken, Ordering::Relaxed);
    }

    /// Everything kept, in no order.
    pub fn every(&self) -> Vec<(K, Arc<V>)> {
        let mut every = Vec::with_capacity(self.len());
        for shard in &self.shards {
            let kept = shard.kept.read().expect("an aged cache lock");
            let held = kept.held.iter();
            let held = held.filter_map(|(key, (_, value))| Some((*key, value.clone()?)));
            let aging = kept.young.iter().chain(&kept.old);
            every.extend(aging.map(|(key, value)| (*key, value.clone())));
            every.extend(held);
        }
        every
    }

    pub fn contains(&self, key: K) -> bool {
        let kept = self.shard(key).kept.read().expect("an aged cache lock");
        kept.young.contains_key(&key)
            || kept.old.contains_key(&key)
            || matches!(kept.held.get(&key), Some((_, Some(_))))
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many keys someone holds.
    pub fn held(&self) -> usize {
        self.shards
            .iter()
            .map(|shard| shard.kept.read().expect("an aged cache lock").held.len())
            .sum()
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
                    let held: u64 = kept
                        .held
                        .values()
                        .filter_map(|(_, value)| Some(value.as_ref()?.bytes().0))
                        .sum();
                    bytes(&kept.young) + bytes(&kept.old) + held
                })
                .sum(),
        )
    }

    /// What is kept at `key`, read now.
    pub fn get(&self, key: K) -> Option<Arc<V>> {
        let shard = self.shard(key);
        {
            let kept = shard.kept.read().expect("an aged cache lock");
            if let Some((_, value)) = kept.held.get(&key) {
                return value.clone();
            }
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
            let was = match kept.held.get_mut(&key) {
                Some((_, at_hand)) => {
                    self.ages.hold(bytes);
                    let was = at_hand.replace(value);
                    if let Some(was) = &was {
                        self.ages.let_go(was.bytes());
                    }
                    was.is_some()
                }
                None => kept.old.remove(&key).is_some() | kept.young.insert(key, value).is_some(),
            };
            if !was {
                self.count.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.ages.read(bytes);
    }

    /// Holds what is kept at each of `keys`, now or whenever something comes to be kept there,
    /// through every age for as long as what this hands back lives: for whoever can't wait for
    /// it to be worked out again.
    pub fn hold(self: &Arc<Self>, keys: impl IntoIterator<Item = K>) -> AgedHold {
        let keys: Box<[K]> = keys.into_iter().collect();
        for &key in &keys {
            self.hold_at(key);
        }
        let cache = self.clone();
        AgedHold(vec![Box::new(HeldKeys { cache, keys })])
    }

    fn hold_at(&self, key: K) {
        let mut kept = self.shard(key).kept.write().expect("an aged cache lock");
        if let Some((holds, _)) = kept.held.get_mut(&key) {
            *holds += 1;
            return;
        }
        let at_hand = kept.young.remove(&key).or_else(|| kept.old.remove(&key));
        if let Some(value) = &at_hand {
            self.ages.hold(value.bytes());
        }
        kept.held.insert(key, (1, at_hand));
    }

    /// Lets go of one hold on `key`. With the last, what is kept there ages again with the rest.
    fn let_go(&self, key: K) {
        let mut kept = self.shard(key).kept.write().expect("an aged cache lock");
        let Some((holds, _)) = kept.held.get_mut(&key) else {
            return;
        };
        *holds -= 1;
        if *holds == 0
            && let Some((_, Some(value))) = kept.held.remove(&key)
        {
            self.ages.let_go(value.bytes());
            kept.young.insert(key, value);
        }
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
            for (_, at_hand) in kept.held.values_mut() {
                if let Some(value) = at_hand.take() {
                    self.ages.let_go(value.bytes());
                }
            }
        }
        self.count.store(0, Ordering::Relaxed);
    }

    /// Lets go of what is kept at `key`.
    pub fn remove(&self, key: K) {
        let mut kept = self.shard(key).kept.write().expect("an aged cache lock");
        let held = kept
            .held
            .get_mut(&key)
            .and_then(|(_, at_hand)| at_hand.take());
        if let Some(value) = &held {
            self.ages.let_go(value.bytes());
        }
        if held.is_some() | kept.young.remove(&key).is_some() | kept.old.remove(&key).is_some() {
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
            for (key, (_, at_hand)) in &mut kept.held {
                if drop(*key)
                    && let Some(value) = at_hand.take()
                {
                    self.ages.let_go(value.bytes());
                    dropped += 1;
                }
            }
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
            let held = kept.held.values().filter(|(_, at_hand)| at_hand.is_some());
            left += kept.old.len() + held.count();
        }
        self.count.store(left, Ordering::Relaxed);
    }
}
