//! The grain of parallel work: how finely a pass over many cheap items is cut into jobs. Too few
//! jobs leave cores idle behind the one slow item (a route to plan, a crowd to scan); too many cost
//! more to hand out than to run. A few jobs per core balances the two.

use std::sync::{LazyLock, Mutex, OnceLock, mpsc};

/// Starts the pool every parallel pass runs on, with a worker for every hardware thread the
/// process may use: a tick chases pointers through its worlds, and the two threads of a core
/// get more of that done than one. `RAYON_NUM_THREADS` chooses otherwise. A pool started
/// already stays.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = rayon::ThreadPoolBuilder::new()
            .thread_name(|index| format!("par-{index}"))
            .build_global();
    });
}

/// Begins `work`, and every parallel pass within it, on a pool of its own beside the one the
/// tick runs on, and hands back what it will have done: work as long as a tick or longer, such
/// as holding ground, so the tick's passes never queue behind its jobs and the tick never waits
/// for it. That pool has half the workers of the tick's, which leaves a tick two shares in
/// three of the cores while a job runs beside it.
pub fn begin_beside<R: Send + 'static>(work: impl FnOnce() -> R + Send + 'static) -> BesideJob<R> {
    static BESIDE: LazyLock<rayon::ThreadPool> = LazyLock::new(|| {
        rayon::ThreadPoolBuilder::new()
            .thread_name(|index| format!("beside-{index}"))
            .num_threads(rayon::current_num_threads().div_ceil(2))
            .build()
            .expect("the pool beside the tick")
    });
    let (done, taken) = mpsc::sync_channel(1);
    BESIDE.spawn(move || {
        // Whoever began the job may be gone by the time it is done, its world with it.
        let _ = done.send(work());
    });
    BesideJob(Mutex::new(taken))
}

/// Work under way on the pool beside the tick's.
pub struct BesideJob<R>(Mutex<mpsc::Receiver<R>>);

impl<R> BesideJob<R> {
    /// What the job did, once it is done: none while it is under way.
    pub fn done(&self) -> Option<R> {
        match self.0.lock().ok()?.try_recv() {
            Ok(done) => Some(done),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => panic!("a job beside the tick ends"),
        }
    }

    /// What the job did, waited for.
    pub fn wait(self) -> R {
        let taken = self
            .0
            .into_inner()
            .expect("nobody else takes a job's result");
        taken.recv().expect("a job beside the tick ends")
    }
}

/// Whether a pass over `len` items is too small to hand to the pool: handing it out would cost
/// more than the pass itself, so it runs where it's called.
pub fn few(len: usize) -> bool {
    len < FEW
}

/// The fewest items a job of a pass over `len` items takes.
pub fn grain(len: usize) -> usize {
    let jobs = JOBS_PER_THREAD * rayon::current_num_threads();
    len.div_ceil(jobs).max(1)
}

const JOBS_PER_THREAD: usize = 2;
const FEW: usize = 32;
