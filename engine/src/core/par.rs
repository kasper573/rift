//! The grain of parallel work: how finely a pass over many cheap items is cut into jobs. Too few
//! jobs leave cores idle behind the one slow item (a route to plan, a crowd to scan); too many cost
//! more to hand out than to run. A few jobs per core balances the two.

use bevy_ecs::prelude::{Resource, World};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, mpsc};

use super::work::OffFrame;

/// Starts the pool every parallel pass runs on, with a worker for every hardware thread the
/// process may use: a tick chases pointers through its worlds, and the two threads of a core
/// get more of that done than one. `RAYON_NUM_THREADS` chooses otherwise. A pool started
/// already stays.
pub fn start() {
    start_with(None);
}

/// Starts the pool every parallel pass runs on in a program that draws a view, with a worker
/// for every [`THREADS_A_WORKER_BESIDE_VIEW`] hardware threads: a pass there runs beside the
/// frames and beside the work the view waits on, and a worker for every thread crowds both off
/// their cores for as long as the pass runs. `RAYON_NUM_THREADS` chooses otherwise. A pool
/// started already stays.
pub fn start_beside_view() {
    start_with(Some(workers_beside_view()));
}

/// How many workers a pool has in a program that draws a view, as [`start_beside_view`] starts
/// it: what any pool working beside the frames of such a program keeps to.
pub fn workers_beside_view() -> usize {
    let threads = std::thread::available_parallelism().map_or(1, |threads| threads.get());
    (threads / THREADS_A_WORKER_BESIDE_VIEW).max(1)
}

/// Hands `work` to the pool passes run on.
// It is no work of its own: whoever waits for it counts it among theirs.
#[allow(clippy::disallowed_methods)]
fn hand_out(work: impl FnOnce() + Send + 'static) {
    rayon::spawn(work);
}

fn start_with(workers: Option<usize>) {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let pool = rayon::ThreadPoolBuilder::new().thread_name(|index| format!("par-{index}"));
        let pool = match workers {
            Some(workers) if std::env::var_os("RAYON_NUM_THREADS").is_none() => {
                pool.num_threads(workers)
            }
            _ => pool,
        };
        let _ = pool.build_global();
    });
}

/// Runs `work`, a pass over many items, on the pool such passes run on, for whoever awaits what
/// it comes to: a thread that awaits it goes on with other work meanwhile, where one that runs a
/// pass itself waits on the pool's workers until the pass is done.
pub async fn run<R: Send + 'static>(work: impl FnOnce() -> R + Send + 'static) -> R {
    let (done, taken) = async_channel::bounded(1);
    hand_out(move || {
        // Whoever awaited the pass may be gone by the time it is done.
        let _ = done.try_send(work());
    });
    taken
        .recv()
        .await
        .expect("a pass ends with what it came to")
}

/// What `make` makes of each of the first `count` numbers, in their order, made on this thread and
/// on whichever workers of the pool are free meanwhile. It waits for no worker to come free, only
/// for what one has begun, so a thread that holds a lock the workers wait on may share out what it
/// does under it, where `make` itself waits on nothing.
pub fn share_out<R: Send + 'static>(
    count: usize,
    make: impl Fn(usize) -> R + Send + Sync + 'static,
) -> Vec<R> {
    if count <= 1 {
        return (0..count).map(make).collect();
    }
    let (next, make) = (Arc::new(AtomicUsize::new(0)), Arc::new(make));
    let (done, taken) = mpsc::channel();
    let shares = move || {
        while let Some(share) = Some(next.fetch_add(1, Relaxed)).filter(|share| *share < count) {
            // Whoever shared this out waits for every share begun.
            let _ = done.send((share, make(share)));
        }
    };
    for _ in 0..rayon::current_num_threads().min(count - 1) {
        hand_out(shares.clone());
    }
    shares();
    let mut made: Vec<(usize, R)> = taken.iter().take(count).collect();
    made.sort_unstable_by_key(|(share, _)| *share);
    made.into_iter().map(|(_, made)| made).collect()
}

/// What `cell` holds, made here by `make` where it holds nothing yet. A pass within `make` has its
/// thread take up other work of the pool meanwhile, and where that asks for the same it would wait
/// for itself: so nobody waits for another that makes it, and of those made at once the first is kept.
pub fn made_once<T>(cell: &OnceLock<T>, make: impl FnOnce() -> T) -> &T {
    if let Some(made) = cell.get() {
        return made;
    }
    let made = make();
    cell.get_or_init(|| made)
}

/// Runs `work`, and every parallel pass within it, on a worker for every hardware thread, on a
/// pool of its own for as long as it runs: what a program that draws a view loads before it has
/// a view to draw, where the passes' own pool keeps to the few workers that run beside frames.
/// On the passes' pool where that has as many workers already, or `RAYON_NUM_THREADS` chose its
/// size.
pub fn on_every_thread<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    let threads = std::thread::available_parallelism().map_or(1, |threads| threads.get());
    if rayon::current_num_threads() >= threads || std::env::var_os("RAYON_NUM_THREADS").is_some() {
        return work();
    }
    let pool = rayon::ThreadPoolBuilder::new()
        .thread_name(|index| format!("load-{index}"))
        .num_threads(threads)
        .build();
    match pool {
        Ok(pool) => pool.install(work),
        Err(_) => work(),
    }
}

/// Begins `work`, and every parallel pass within it, on a pool of its own beside the one the
/// tick runs on, and hands back what it will have done: work as long as a tick or longer, such
/// as holding ground, so the tick's passes never queue behind its jobs and the tick never waits
/// for it. That pool has a worker for every [`TICK_WORKERS_A_WORKER_BESIDE`] of the tick's: a
/// job there is long and reads a great deal of ground, and with more workers at it at once,
/// whatever else the machine runs that can't wait (the frames of a client played on the same
/// machine) is held up for as long as the job runs.
pub fn begin_beside<R: Send + 'static>(
    work: impl FnOnce(&OffFrame) -> R + Send + 'static,
) -> BesideJob<R> {
    let (done, taken) = mpsc::sync_channel(1);
    Beside::get().begin(Box::new(move || {
        // Whoever began the job may be gone by the time it is done, its world with it.
        let _ = done.send(work(&OffFrame(())));
    }));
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

/// The fewest items a job of a pass over `len` items takes, in a tick of `world`: a few jobs for
/// each worker of its [`PoolShare`], or of the whole pool when it has none.
pub fn grain(world: &World, len: usize) -> usize {
    let workers = world
        .get_resource::<PoolShare>()
        .map_or_else(rayon::current_num_threads, |share| share.workers);
    len.div_ceil(JOBS_PER_THREAD * workers).max(1)
}

/// The workers of the pool a world's tick may count on: its part of them when other worlds
/// tick beside it. Those worlds keep the other workers busy, so cutting the world's passes
/// for the whole pool only hands out jobs that no idle worker is waiting for.
#[derive(Resource, Clone, Copy, Debug)]
pub struct PoolShare {
    workers: usize,
}

impl PoolShare {
    /// A world's part of the pool when `worlds` tick at once.
    pub fn among(worlds: usize) -> PoolShare {
        PoolShare {
            workers: rayon::current_num_threads().div_ceil(worlds.max(1)),
        }
    }
}

const THREADS_A_WORKER_BESIDE_VIEW: usize = 8;
const TICK_WORKERS_A_WORKER_BESIDE: usize = 8;
const JOBS_PER_THREAD: usize = 2;
const FEW: usize = 32;

/// The pool beside the tick, and the jobs begun on it waiting their turn. They wait in a queue
/// of their own rather than in the pool's: a worker waiting on a parallel pass takes whatever
/// the pool has queued onto its own stack, and a whole job taken so runs on top of the one it
/// interrupted, which with many begun at once piles them as deep as there are jobs. Here a
/// worker can only take a pass's pieces, or one of the few runners, each working the queue
/// through until it is empty.
struct Beside {
    pool: rayon::ThreadPool,
    queued: Mutex<Queued>,
}

#[derive(Default)]
struct Queued {
    jobs: VecDeque<Box<dyn FnOnce() + Send>>,
    runners: usize,
}

impl Beside {
    fn get() -> &'static Beside {
        static BESIDE: LazyLock<Beside> = LazyLock::new(|| Beside {
            pool: rayon::ThreadPoolBuilder::new()
                .thread_name(|index| format!("beside-{index}"))
                .num_threads(rayon::current_num_threads().div_ceil(TICK_WORKERS_A_WORKER_BESIDE))
                .build()
                .expect("the pool beside the tick"),
            queued: Mutex::new(Queued::default()),
        });
        &BESIDE
    }

    // A runner is no work of its own: it runs the jobs others begin, beside a server's tick,
    // which no view waits on.
    #[allow(clippy::disallowed_methods)]
    fn begin(&'static self, job: Box<dyn FnOnce() + Send>) {
        let mut queued = self.queued.lock().expect("the queue beside the tick");
        queued.jobs.push_back(job);
        if queued.runners < self.pool.current_num_threads() {
            queued.runners += 1;
            self.pool.spawn(move || self.run());
        }
    }

    /// Works the queue through until it is empty.
    fn run(&self) {
        loop {
            let job = {
                let mut queued = self.queued.lock().expect("the queue beside the tick");
                match queued.jobs.pop_front() {
                    Some(job) => job,
                    None => {
                        queued.runners -= 1;
                        return;
                    }
                }
            };
            job();
        }
    }
}
