//! What a program did since it started, and when: every stretch of work worth telling apart on its
//! way to being ready (the game read, a pipeline made, the first ground standing), each by its name,
//! when it began and how long it lasted. A program notes its start first thing, whoever does the
//! work notes it here, and whoever waits on the program reads the whole of it: the probe, and
//! `rift check` where it is asked for its timings. It keeps the first [`KEPT`] stretches, the
//! program's opening, and counts the rest.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::units::Seconds;

/// A stretch of a program's work: when it began, since the program's start, and how long it
/// lasted, nothing for a moment that only came to pass.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct Stretch {
    pub name: String,
    pub at: Seconds,
    pub lasted: Seconds,
}

/// The program's stretches so far, in the order they ended, and how many came after the last one
/// kept.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
pub struct Timeline {
    pub stretches: Vec<Stretch>,
    pub unkept: u32,
}

/// How many stretches a program keeps.
pub const KEPT: usize = 4096;

/// Notes the program's start as now, unless it is noted already: called first thing by a program,
/// so every stretch is told from when it began to run.
pub fn start() {
    began();
}

/// Notes that `name` came to pass just now.
pub fn mark(name: impl Into<String>) {
    note(name.into(), Instant::now(), Duration::ZERO);
}

/// Runs `work`, noted as the stretch `name`.
pub fn time<R>(name: impl Into<String>, work: impl FnOnce() -> R) -> R {
    let began = Instant::now();
    let worked = work();
    note(name.into(), began, began.elapsed());
    worked
}

/// Notes the stretch `name` as begun at `began` and lasting until now.
pub fn since(name: impl Into<String>, began: Instant) {
    note(name.into(), began, began.elapsed());
}

/// Notes the stretch `name` as begun at `began` and lasting `lasted`, for work timed by whoever
/// did it.
pub fn note(name: String, began: Instant, lasted: Duration) {
    let at = began.saturating_duration_since(self::began());
    let mut kept = kept().lock().expect("the timeline");
    if kept.len() == KEPT {
        UNKEPT.fetch_add(1, Ordering::Relaxed);
        return;
    }
    kept.push(Stretch {
        name,
        at: Seconds(at.as_secs_f32()),
        lasted: Seconds(lasted.as_secs_f32()),
    });
}

/// Everything noted so far.
pub fn told() -> Timeline {
    Timeline {
        stretches: kept().lock().expect("the timeline").clone(),
        unkept: UNKEPT.load(Ordering::Relaxed),
    }
}

/// How long ago the program started.
pub fn running() -> Duration {
    began().elapsed()
}

static UNKEPT: AtomicU32 = AtomicU32::new(0);

fn began() -> Instant {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    *BEGAN.get_or_init(Instant::now)
}

fn kept() -> &'static Mutex<Vec<Stretch>> {
    static STRETCHES: Mutex<Vec<Stretch>> = Mutex::new(Vec::new());
    &STRETCHES
}
