//! Where the editor's heavy work runs: a kind of work says whether anyone waits on it, and its
//! threads follow from that, so what a view waits on never queues behind what judges the game.

use std::sync::OnceLock;
use std::thread::JoinHandle;

use engine::core::work::{OffFrame, Work, WorkKind, WorkStep, WorkTask};
use rayon::ThreadPool;

/// A kind of the editor's work that passes over so much that it runs on a pool.
pub(crate) struct PooledWork {
    kind: WorkKind,
    pool: fn() -> &'static ThreadPool,
}

impl PooledWork {
    /// Work a view or the editor's user waits on.
    pub(crate) const fn awaited(name: &'static str, step: WorkStep) -> PooledWork {
        PooledWork {
            kind: WorkKind::new(name, step),
            pool: awaited,
        }
    }

    /// Work whatever is in sight does without, however long it takes.
    pub(crate) const fn behind(name: &'static str, step: WorkStep) -> PooledWork {
        PooledWork {
            kind: WorkKind::new(name, step),
            pool: behind,
        }
    }

    pub(crate) fn work_out<T: Send + 'static>(
        &'static self,
        work: &Work,
        make: impl FnOnce(&OffFrame) -> T + Send + 'static,
    ) -> WorkTask<T> {
        work.work_out_on((self.pool)(), &self.kind, make)
    }

    pub(crate) fn spawn(&'static self, work: &Work, run: impl FnOnce() + Send + 'static) {
        work.spawn_on((self.pool)(), &self.kind, run);
    }

    /// Works out what `make` comes to for a thread of its own, which may wait on it where a pool's
    /// must not.
    pub(crate) fn thread<T: Send + 'static>(
        &'static self,
        work: &Work,
        make: impl FnOnce(&OffFrame) -> T + Send + 'static,
    ) -> JoinHandle<T> {
        work.thread(&self.kind, |off| (self.pool)().install(|| make(off)))
    }
}

/// Lets go of `value` where nothing waits: content let go of holds so much that freeing it would hold
/// up a frame.
#[allow(clippy::disallowed_methods)]
pub(crate) fn drop_in_background<T: Send + 'static>(value: T) {
    behind().spawn(move || drop(value));
}

/// At the lowest priority, and with as few workers as any pool beside a view has. A priority alone
/// doesn't keep the frames first: a thread at work slows whatever shares its core and its cache,
/// whatever their priorities, and with one on every core the frame's threads took two to three
/// times as long while the pool worked.
fn behind() -> &'static ThreadPool {
    static POOL: OnceLock<ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        pool("background")
            .start_handler(|_| {
                // A thread left at the priority it had still works, only competing with frames.
                let _ = thread_priority::set_current_thread_priority(
                    thread_priority::ThreadPriority::Min,
                );
            })
            .build()
            .expect("a background pool")
    })
}

/// At the priority of the frames: at the lowest, those frames and whatever else keeps the computer
/// busy would hold the work up for as long as they go on.
fn awaited() -> &'static ThreadPool {
    static POOL: OnceLock<ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| pool("awaited").build().expect("a pool for what is awaited"))
}

fn pool(name: &'static str) -> rayon::ThreadPoolBuilder {
    rayon::ThreadPoolBuilder::new()
        .num_threads(engine::core::par::workers_beside_view())
        .thread_name(move |index| format!("{name}-{index}"))
}
