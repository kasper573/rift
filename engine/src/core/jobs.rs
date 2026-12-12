//! Work handed off the main thread and taken back. Live, a frame takes each piece once it is done
//! and never waits on one; a world stepped frame by frame for a picture takes each the frame after
//! it was handed out, so it comes out alike every time.
//!
//! The work itself is handed out through [`Work`](work::Work), which counts it.

use bevy::app::{TaskPoolOptions, TaskPoolThreadAssignmentPolicy};
use bevy::ecs::schedule::{Schedules, SingleThreadedExecutor};
use bevy::prelude::*;
use bevy::tasks::{Task, block_on};

use crate::core::{par, work};

/// How a program that draws a view shares the machine's threads out. What the view waits on
/// off the frame (the scenery coming into it, the ground under it) is most of what such a
/// program works at: the engine's threads for it ([`work::start_threads`]) get three in eight of
/// them, where with half every core of a machine whose cores each run two threads is busy while
/// scenery stands, and the frames beside it run a half longer for an arrival a tenth shorter.
/// The parallel passes within a frame's systems get what is left, no more than `frame_workers`.
/// Bevy's own pool for work off the frame keeps its own share. The parallel passes of the code
/// such a program shares with every other run beside both, on a pool started here
/// ([`par::start_beside_view`]).
pub fn view_threads(frame_workers: usize) -> TaskPoolOptions {
    par::start_beside_view();
    let threads = std::thread::available_parallelism().map_or(1, |threads| threads.get());
    work::start_threads((threads * 3 / 8).max(2));
    let shares = TaskPoolOptions::default();
    TaskPoolOptions {
        compute: TaskPoolThreadAssignmentPolicy {
            max_threads: frame_workers,
            ..shares.compute
        },
        ..shares
    }
}

/// Runs every schedule of a program that draws a view, in its main world and its render world,
/// on one thread. Such a frame is a thousand systems of a few microseconds each, where handing
/// them out to workers and gathering them again costs the frame more than the workers take off
/// it: on one thread each of the frame's two threads works a tenth less. What takes long is worked
/// off the frame ([`work`]), and a system's own parallel passes still run on the pools. It sets
/// the schedules as the app's plugins leave them once they are finished, so it is added last.
pub struct FramesOnOneThread;

impl Plugin for FramesOnOneThread {
    fn build(&self, _: &mut App) {}

    // Pipelined rendering takes the render world out of the app to its own thread in its cleanup,
    // so the render world is set here, before any plugin's cleanup.
    fn finish(&self, app: &mut App) {
        if let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) {
            on_one_thread(render.world_mut());
        }
    }

    fn cleanup(&self, app: &mut App) {
        on_one_thread(app.world_mut());
    }
}

fn on_one_thread(world: &mut World) {
    for (_, schedule) in world.resource_mut::<Schedules>().iter_mut() {
        schedule.set_executor(SingleThreadedExecutor::new());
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
