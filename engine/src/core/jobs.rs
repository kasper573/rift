//! Work handed off the main thread and taken back. Live, a frame takes each piece once it is done
//! and never waits on one; a world stepped frame by frame for a picture takes each the frame after
//! it was handed out, so it comes out alike every time.
//!
//! What the view waits on (the ground it draws, the props coming into it, the square a map on
//! screen shows) goes to bevy's own threads for such work. What it can do without for now (a
//! square a map may come to show, a picture drawn to be kept) goes [`behind`] it, to threads of
//! its own, so however long a piece of that takes and however much of it there is, nothing the
//! view waits on queues after it.

use std::future::Future;
use std::sync::OnceLock;

use bevy::app::{TaskPoolOptions, TaskPoolThreadAssignmentPolicy};
use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, TaskPool, TaskPoolBuilder, block_on};
use thread_priority::{ThreadPriority, set_current_thread_priority};

use crate::core::par;

/// How a program that draws a view shares the machine's threads out. What the view waits on
/// off the frame (the scenery coming into it, the ground under it) is most of what such a
/// program works at, where bevy by itself keeps it to a quarter of the threads and four at the
/// most. It gets three in eight of them: with half, every core of a machine whose cores each
/// run two threads is busy while scenery stands, and the frames beside it run a half longer for
/// an arrival a tenth shorter. A frame's systems, which fill few, get what is left, no more
/// than `frame_workers` of them. The parallel passes of the code such a program shares with
/// every other run beside both, on a pool started here ([`par::start_beside_view`]).
pub fn view_threads(frame_workers: usize) -> TaskPoolOptions {
    par::start_beside_view();
    let shares = TaskPoolOptions::default();
    TaskPoolOptions {
        async_compute: TaskPoolThreadAssignmentPolicy {
            min_threads: 2,
            max_threads: usize::MAX,
            percent: 0.375,
            ..shares.async_compute
        },
        compute: TaskPoolThreadAssignmentPolicy {
            max_threads: frame_workers,
            ..shares.compute
        },
        ..shares
    }
}

/// Hands `work` to the threads behind the view: as many as [`behind_threads`], at the lowest
/// priority, so they take only what the frames and the view's own work leave idle.
pub fn behind<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> Task<T> {
    BEHIND
        .get_or_init(|| {
            TaskPoolBuilder::new()
                .num_threads(behind_threads())
                .thread_name("Behind the view".to_owned())
                .on_thread_spawn(|| {
                    // A thread left at the priority it had still works, only beside the frames.
                    let _ = set_current_thread_priority(ThreadPriority::Min);
                })
                .build()
        })
        .spawn(work)
}

/// How many threads work behind the view: one for every [`THREADS_A_THREAD_BEHIND`] the machine
/// has, one at the least and [`MOST_THREADS_BEHIND`] at the most.
pub fn behind_threads() -> usize {
    let threads = std::thread::available_parallelism().map_or(1, |threads| threads.get());
    (threads / THREADS_A_THREAD_BEHIND).clamp(1, MOST_THREADS_BEHIND)
}

const THREADS_A_THREAD_BEHIND: usize = 8;
const MOST_THREADS_BEHIND: usize = 4;

static BEHIND: OnceLock<TaskPool> = OnceLock::new();

/// Lets go of `value` off the main thread, so freeing what a whole game or area is made of never
/// holds up a frame.
pub fn drop_off_thread<T: Send + 'static>(value: T) {
    AsyncComputeTaskPool::get()
        .spawn(async move { drop(value) })
        .detach();
}

/// How the world takes back the work it hands off the main thread.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Handoff {
    /// Each piece once it is done, so no frame waits on one.
    #[default]
    AsDone,
    /// Every piece the frame after it was handed out, waited on if need be.
    NextFrame,
}

impl Handoff {
    /// How `world` takes back its work: as its [`Handoff`] says, as it is done by default.
    pub fn of(world: &World) -> Handoff {
        world.get_resource::<Handoff>().copied().unwrap_or_default()
    }

    /// What `task` came to, if it is to be taken now; else the task, still at work.
    pub fn take<T>(self, task: Task<T>) -> Result<T, Task<T>> {
        match self {
            Handoff::AsDone if !task.is_finished() => Err(task),
            Handoff::AsDone | Handoff::NextFrame => Ok(block_on(task)),
        }
    }
}
