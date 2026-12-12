//! What a program may hold, pool by pool. Everything that keeps bytes resident, in memory or on
//! the GPU, keeps them in a [`Pool`] it declares, and tells the pool as it takes and frees them, so
//! what each holds is known at any moment to whoever asks: the probe, and whoever sizes the pools.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::units::Bytes;

/// Where a pool's bytes are held.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Held {
    Memory,
    Gpu,
}

/// A share of what a program holds, by the name of what holds it.
pub struct Pool {
    name: &'static str,
    on: Held,
    held: AtomicU64,
    /// The most it held at once since it was last asked.
    peak: AtomicU64,
    most: AtomicU64,
    listed: AtomicBool,
}

/// Bytes of a pool held for as long as this lives.
pub struct Taken {
    pool: &'static Pool,
    bytes: u64,
}

impl Taken {
    pub fn bytes(&self) -> Bytes {
        Bytes(self.bytes)
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        self.pool.free(self.bytes);
    }
}

/// A pool as it stands: what it holds, the most it held since it was last told, and the most it
/// may, none while nothing bounds it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct PoolHeld {
    pub name: String,
    pub on: Held,
    pub held: Bytes,
    pub peak: Bytes,
    pub most: Option<Bytes>,
}

/// What a program may hold, pool by pool: each of its pools with the most it may hold.
pub struct Budget(pub &'static [(&'static Pool, Bytes)]);

impl Budget {
    /// Bounds every pool of the budget by its row, from now on.
    pub fn adopt(&self) {
        for (pool, most) in self.0 {
            pool.bound(*most);
        }
    }
}

impl Pool {
    pub const fn new(name: &'static str, on: Held) -> Pool {
        Pool {
            name,
            on,
            held: AtomicU64::new(0),
            peak: AtomicU64::new(0),
            most: AtomicU64::new(0),
            listed: AtomicBool::new(false),
        }
    }

    /// Notes `bytes` more held: what it holds with them.
    pub fn take(&'static self, bytes: u64) -> Bytes {
        self.list();
        let held = self.held.fetch_add(bytes, Ordering::Relaxed) + bytes;
        self.peak.fetch_max(held, Ordering::Relaxed);
        Bytes(held)
    }

    /// Notes `bytes` more held until what it hands back is dropped.
    pub fn hold(&'static self, bytes: u64) -> Taken {
        self.take(bytes);
        Taken { pool: self, bytes }
    }

    /// Notes `bytes` held no longer.
    pub fn free(&'static self, bytes: u64) {
        let _ = self
            .held
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |held| {
                Some(held.saturating_sub(bytes))
            });
    }

    /// Notes that it holds `bytes` in all, for a holder that counts what it holds itself.
    pub fn holds(&'static self, bytes: u64) {
        self.list();
        self.held.store(bytes, Ordering::Relaxed);
        self.peak.fetch_max(bytes, Ordering::Relaxed);
    }

    /// Sets the most it may hold.
    pub fn bound(&'static self, most: Bytes) {
        self.list();
        self.most.store(most.0, Ordering::Relaxed);
    }

    pub fn held(&self) -> Bytes {
        Bytes(self.held.load(Ordering::Relaxed))
    }

    /// The most it may hold, none while nothing bounds it.
    pub fn most(&self) -> Option<Bytes> {
        Some(self.most.load(Ordering::Relaxed))
            .filter(|&most| most > 0)
            .map(Bytes)
    }

    /// Whether it holds more than it may.
    pub fn over(&self) -> bool {
        self.most().is_some_and(|most| self.held() > most)
    }

    fn list(&'static self) {
        if !self.listed.swap(true, Ordering::Relaxed) {
            POOLS.lock().expect("the pools").push(self);
        }
    }
}

/// Every pool of the program that held anything yet, as each stands, by name; each one's peak
/// counts from now on.
pub fn pools() -> Vec<PoolHeld> {
    let mut pools: Vec<PoolHeld> = POOLS
        .lock()
        .expect("the pools")
        .iter()
        .map(|pool| {
            let held = pool.held();
            PoolHeld {
                name: pool.name.to_owned(),
                on: pool.on,
                held,
                peak: Bytes(pool.peak.swap(held.0, Ordering::Relaxed).max(held.0)),
                most: pool.most(),
            }
        })
        .collect();
    pools.sort_by(|a, b| a.name.cmp(&b.name));
    pools
}

static POOLS: Mutex<Vec<&'static Pool>> = Mutex::new(Vec::new());
