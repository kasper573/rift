//! Work handed off the main thread and taken back. Live, a frame takes each piece once it is done
//! and never waits on one; a world stepped frame by frame for a picture takes each the frame after
//! it was handed out, so it comes out alike every time.
//!
//! The work itself is handed out through [`Work`](crate::core::work::Work), which counts it.

use bevy::app::{TaskPoolOptions, TaskPoolThreadAssignmentPolicy};
use bevy::prelude::*;
use bevy::tasks::{Task, block_on};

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
