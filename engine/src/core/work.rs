//! Work under way: everything an app loads, readies or works out besides its frames, as whoever
//! does it tells its [`Work`]. Nothing loads unseen: off-frame work is handed to a pool only
//! through [`Work::spawn`], [`Work::refine`], [`Work::spawn_io`], [`Work::behind`],
//! [`Work::spawn_on`], [`Work::work_out_on`] or [`Work::thread`], and an asset is loaded only through [`Work::loads`],
//! each under a [`WorkKind`] counted while it lasts (clippy refuses the pools' own spawns and the
//! asset server's loads anywhere else). Work that is a state rather than a task, as what a view has
//! yet to draw, its owner reports each frame ([`Work::report`]), and only such a state says a view
//! waits on it ([`Work::report_awaited`]): a task is the same whoever it is for, a model loaded for
//! a view, for an impostor's bake or for what may come into sight, so only the view itself knows
//! what it still lacks. Whatever shows progress (a covered screen's corner, the editor's footer, a
//! probe) reads [`WorkUnderWay`] and knows no kind of work: a kind first used is listed from then
//! on. Each app counts its own, so apps side by side in one process, as tests are, keep apart.
//! What is too heavy for any frame says so by taking an [`OffFrame`].

use std::cell::Cell;
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::task::{Context, Poll, Waker, ready};

use bevy::asset::{AssetPath, AssetServer, LoadBuilder};
use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, Task, TaskPool, TaskPoolBuilder, block_on};
use futures_util::Stream;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thread_priority::{ThreadPriority, set_current_thread_priority};

/// Takes what work is under way at the end of every frame, into [`WorkUnderWay`].
pub struct WorkPlugin;

impl WorkPlugin {
    /// Adds the plugin to `app` unless it is there already. Every plugin whose systems count work
    /// calls it as it builds, so no app runs work it doesn't count.
    pub fn ensure(app: &mut App) {
        if !app.is_plugin_added::<WorkPlugin>() {
            app.add_plugins(WorkPlugin);
        }
    }
}

impl Plugin for WorkPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Work>()
            .init_resource::<WorkUnderWay>()
            .add_systems(Last, take_work_under_way);
    }

    /// The render world counts its work into the main world's tallies.
    fn finish(&self, app: &mut App) {
        let work = app.world().resource::<Work>().clone();
        if let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) {
            render.insert_resource(work);
        }
    }
}

/// A kind of work: what it is called, and when it comes among the others. Declared once as a
/// `static` by the code that does it.
pub struct WorkKind {
    /// What it is called, in English, as a log, the timeline, a probe and the editor say it: a
    /// few words such as "Compiling shaders".
    pub name: &'static str,
    pub step: WorkStep,
}

/// When a kind of work comes among the others: the order the indicators read them in, the
/// earliest under way first.
#[derive(
    Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkStep {
    /// Reaching a server and hearing back.
    Connecting,
    /// Reading files and assets.
    Loading,
    /// Making what is read ready to draw or use: shaders, models, pictures.
    Preparing,
    /// Standing what a view takes in.
    Standing,
    /// Drawing what stands for the first time.
    Drawing,
    /// Bettering what a view shows already, or standing what it may show next.
    Refining,
}

impl WorkKind {
    pub const fn new(name: &'static str, step: WorkStep) -> WorkKind {
        WorkKind { name, step }
    }
}

/// An app's work under way, counted by kind. Cloned, it counts into the same tallies, so work
/// handed on keeps counting where it began.
#[derive(Resource, Clone, Default)]
pub struct Work(Arc<Mutex<Vec<Tally>>>, Arc<Mutex<Option<HeldBack>>>);

/// Which kinds' work waits before it begins, and what ends once nothing holds it back any more.
type HeldBack = (
    Box<dyn Fn(&WorkKind) -> bool + Send>,
    async_channel::Receiver<()>,
);

/// Holds back the work handed on through a [`Work`] for as long as it lives.
pub struct WorkHold {
    held: Arc<Mutex<Option<HeldBack>>>,
    _let_go: async_channel::Sender<()>,
}

impl Drop for WorkHold {
    fn drop(&mut self) {
        *lock(&self.held) = None;
    }
}

struct Tally {
    kind: &'static WorkKind,
    running: Arc<AtomicU32>,
    begun: u64,
    reported: u32,
    awaited: bool,
}

impl Work {
    /// Holds back every piece of work of the kinds that `holds` picks handed to the pools from now
    /// on, under way all the same, until what this gives is dropped: how a test has work end when it
    /// says, however fast the machine.
    pub fn hold(&self, holds: impl Fn(&WorkKind) -> bool + Send + 'static) -> WorkHold {
        let (let_go, held) = async_channel::bounded(1);
        *lock(&self.1) = Some((Box::new(holds), held));
        WorkHold {
            held: Arc::clone(&self.1),
            _let_go: let_go,
        }
    }

    /// Tells that `count` things of `kind` are under way this frame, as a state its owner sees
    /// rather than a task it handed out.
    pub fn report(&self, kind: &'static WorkKind, count: u32) {
        self.tallies(kind, |tally| tally.reported = count);
    }

    /// Tells that `count` things of `kind` a view waits on before it is shown are under way this
    /// frame: what the view itself still lacks.
    pub fn report_awaited(&self, kind: &'static WorkKind, count: u32) {
        self.tallies(kind, |tally| {
            tally.reported = count;
            tally.awaited = count > 0;
        });
    }

    /// Where the work stands once none is under way: none while any is. What came of it all is at
    /// hand by then, and two alike say that none has begun between them.
    pub fn at_rest(&self) -> Option<WorkAtRest> {
        let tallies = lock(&self.0);
        let rests = |tally: &Tally| tally.running.load(Ordering::Acquire) + tally.reported == 0;
        (tallies.iter().all(rests)).then(|| WorkAtRest {
            begun: tallies.iter().map(|tally| tally.begun).sum(),
        })
    }

    fn under_way(&self) -> WorkUnderWay {
        let tallies = lock(&self.0);
        let mut working: Vec<Working> = tallies
            .iter()
            .filter_map(|tally| {
                let count = tally.running.load(Ordering::Relaxed) + tally.reported;
                (count > 0).then_some(Working {
                    kind: tally.kind,
                    count,
                    awaited: tally.awaited,
                })
            })
            .collect();
        working.sort_by_key(|working| (working.kind.step, working.kind.name));
        WorkUnderWay(working)
    }

    /// Counts one more thing of `kind` under way for as long as the guard lives.
    pub fn begin(&self, kind: &'static WorkKind) -> WorkGuard {
        self.tallies(kind, |tally| {
            tally.begun += 1;
            tally.running.fetch_add(1, Ordering::Relaxed);
            WorkGuard(Arc::clone(&tally.running))
        })
    }

    /// Hands `work` of `kind` to the threads for work the frames wait on, which a view's scenery
    /// and ground go to: the engine's own ([`start_threads`]), never a pool of bevy's, whose
    /// pipeline tasks each hold a thread of its pool while they wait on one lock.
    pub fn spawn<T: Send + 'static>(
        &self,
        kind: &'static WorkKind,
        work: impl Future<Output = T> + Send + 'static,
    ) -> WorkTask<T> {
        self.counted(waited_on(), kind, Some(GoesFirst::handed()), work)
    }

    /// Hands `work` of `kind`, which betters what a view shows already, to the threads for work
    /// the frames wait on. It begins only while nothing a view still lacks waits for a thread, and
    /// takes a few of them at most at once, so what comes to be lacking meanwhile finds the rest.
    pub fn refine<T: Send + 'static>(
        &self,
        kind: &'static WorkKind,
        work: impl Future<Output = T> + Send + 'static,
    ) -> WorkTask<T> {
        self.counted(waited_on(), kind, None, async move {
            let _turn = refining_turns().acquire().await;
            nothing_waits().await;
            work.await
        })
    }

    /// Hands `work` of `kind`, which waits mostly on files or the network, to the threads for
    /// such work.
    pub fn spawn_io<T: Send + 'static>(
        &self,
        kind: &'static WorkKind,
        work: impl Future<Output = T> + Send + 'static,
    ) -> WorkTask<T> {
        self.counted(IoTaskPool::get(), kind, None, work)
    }

    /// Hands `work` of `kind` to the thread behind the view, which runs at the lowest priority:
    /// work the view can do without for now (a square a map may come to show, a picture drawn to
    /// be kept), so however long a piece of it takes and however much of it there is, nothing the
    /// view waits on queues after it.
    pub fn behind<T: Send + 'static>(
        &self,
        kind: &'static WorkKind,
        work: impl Future<Output = T> + Send + 'static,
    ) -> WorkTask<T> {
        let pool = BEHIND.get_or_init(|| {
            TaskPoolBuilder::new()
                .num_threads(THREADS_BEHIND)
                .thread_name("Behind the view".to_owned())
                .on_thread_spawn(|| {
                    give_way();
                    ON_A_POOL.set(true);
                })
                .build()
        });
        self.counted(pool, kind, None, work)
    }

    /// Runs `work` of `kind` on a thread of its own, for work that blocks as a pool's must not: work
    /// on a pool that waits for other work ([`WorkTask::wait`]) is refused.
    #[allow(clippy::disallowed_methods)]
    pub fn thread<T: Send + 'static>(
        &self,
        kind: &'static WorkKind,
        work: impl FnOnce(&OffFrame) -> T + Send + 'static,
    ) -> std::thread::JoinHandle<T> {
        let guard = self.begin(kind);
        std::thread::spawn(move || {
            let _guard = guard;
            work(&OffFrame(()))
        })
    }

    /// Hands `work` of `kind` to `pool`, a pool of rayon's an app keeps for work of its own.
    #[allow(clippy::disallowed_methods)]
    pub fn spawn_on(
        &self,
        pool: &rayon::ThreadPool,
        kind: &'static WorkKind,
        work: impl FnOnce(&OffFrame) + Send + 'static,
    ) {
        let guard = self.begin(kind);
        let held = self.held_back(kind);
        pool.spawn(move || {
            let _guard = guard;
            if let Some(held) = held {
                let _ = held.recv_blocking();
            }
            work(&OffFrame(()));
        });
    }

    /// What `make` of `kind` comes to, worked out on `pool`, a pool of rayon's an app keeps for work of
    /// its own: its passes run there too, with no other pool's thread held up to wait for them.
    #[allow(clippy::disallowed_methods)]
    pub fn work_out_on<T: Send + 'static>(
        &self,
        pool: &rayon::ThreadPool,
        kind: &'static WorkKind,
        make: impl FnOnce(&OffFrame) -> T + Send + 'static,
    ) -> WorkTask<T> {
        let guard = self.begin(kind);
        let made = Arc::new(Mutex::new(None));
        let kept = Arc::clone(&made);
        let (ends, ended) = async_channel::bounded(1);
        let wanted = Wanted::default();
        let given_up = Arc::clone(&wanted.given_up);
        let held = self.held_back(kind);
        pool.spawn(move || {
            let _ends = ends;
            let _guard = guard;
            if let Some(held) = held {
                let _ = held.recv_blocking();
            }
            if !given_up.load(Ordering::Acquire) {
                let came_to = catch_unwind(AssertUnwindSafe(|| make(&OffFrame(()))));
                *lock(&kept) = Some(came_to);
            }
        });
        let ended = Box::pin(ended);
        WorkTask {
            handed: Handed::ToRayon { ended, wanted },
            made,
        }
    }

    /// The asset at `path`, its load counted under `kind` until it has loaded or failed.
    pub fn load<'a, A: Asset>(
        &self,
        assets: &AssetServer,
        kind: &'static WorkKind,
        path: impl Into<AssetPath<'a>>,
    ) -> Handle<A> {
        self.loads(assets, kind).load(path)
    }

    /// The asset embedded in the binary at `path`, its load counted until it has loaded or failed.
    pub fn load_embedded<A: Asset>(&self, assets: &AssetServer, path: PathBuf) -> Handle<A> {
        let path = AssetPath::from_path_buf(path).with_source("embedded");
        self.load(assets, &LOADING_BUILT_IN, path)
    }

    /// The asset server's loads, each of them counted under `kind` until it has loaded or failed.
    #[allow(clippy::disallowed_methods)]
    pub fn loads<'a>(&self, assets: &'a AssetServer, kind: &'static WorkKind) -> LoadBuilder<'a> {
        assets.load_builder().with_guard(self.begin(kind))
    }

    #[allow(clippy::disallowed_methods)]
    fn counted<T: Send + 'static>(
        &self,
        pool: &TaskPool,
        kind: &'static WorkKind,
        goes_first: Option<GoesFirst>,
        work: impl Future<Output = T> + Send + 'static,
    ) -> WorkTask<T> {
        let guard = self.begin(kind);
        let made = Arc::new(Mutex::new(None));
        let kept = Arc::clone(&made);
        let held = self.held_back(kind);
        let task = pool.spawn(async move {
            let _guard = guard;
            drop(goes_first);
            if let Some(held) = held {
                let _ = held.recv().await;
            }
            let came_to = work.await;
            *lock(&kept) = Some(Ok(came_to));
        });
        WorkTask {
            handed: Handed::ToBevy(task),
            made,
        }
    }

    /// What ends once work of `kind` begun now is held back no more: none where nothing holds it.
    fn held_back(&self, kind: &WorkKind) -> Option<async_channel::Receiver<()>> {
        let held = lock(&self.1);
        let held = held.as_ref().filter(|(holds, _)| holds(kind));
        held.map(|(_, let_go)| let_go.clone())
    }

    fn tallies<R>(&self, kind: &'static WorkKind, on: impl FnOnce(&mut Tally) -> R) -> R {
        let mut tallies = lock(&self.0);
        let at = match tallies
            .iter()
            .position(|tally| std::ptr::eq(tally.kind, kind))
        {
            Some(at) => at,
            None => {
                tallies.push(Tally {
                    kind,
                    running: Arc::default(),
                    begun: 0,
                    reported: 0,
                    awaited: false,
                });
                tallies.len() - 1
            }
        };
        on(&mut tallies[at])
    }
}

/// Held only while something is worked out off the frame, so whatever takes one is never worked out
/// on a frame: a view has none to give. [`off_frame`], [`Work::thread`], [`Work::work_out_on`],
/// [`wait_for`], [`NoFrames`] and [`begin_beside`](super::par::begin_beside) alone make one. Whoever
/// holds one works out here what it needs, rather than hand it out and wait for it.
pub struct OffFrame(pub(super) ());

/// Kept by a world that has no frames to hold up, as a server's is, so what it plays may work out
/// what it lacks on the spot where a world that draws frames makes do.
#[derive(Resource)]
pub struct NoFrames(OffFrame);

/// To go on working out while what the world plays changes the world.
impl Clone for NoFrames {
    fn clone(&self) -> NoFrames {
        NoFrames::default()
    }
}

impl NoFrames {
    pub fn off(&self) -> &OffFrame {
        &self.0
    }
}

impl Default for NoFrames {
    fn default() -> NoFrames {
        NoFrames(OffFrame(()))
    }
}

/// What `make` comes to, for a pool to work out: `work.spawn(&KIND, off_frame(|off| ..))`, or any
/// other of the ways [`Work`] hands a future off the frame.
pub async fn off_frame<T>(make: impl FnOnce(&OffFrame) -> T) -> T {
    make(&OffFrame(()))
}

/// What `make` comes to, worked out here while the caller waits: for a program with no frames to
/// hold up, as a server, a tool and a test are.
pub fn wait_for<T>(make: impl FnOnce(&OffFrame) -> T) -> T {
    make(&OffFrame(()))
}

/// An app's work with none under way, by how much of it has ever begun.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkAtRest {
    begun: u64,
}

/// Work handed to a pool and what it comes to, which is at hand before the work stops being told
/// as under way: a pool's own task may be told as unfinished a while after its work is done.
/// Dropped, the work is given up unless it is detached.
#[derive(Debug)]
pub struct WorkTask<T> {
    handed: Handed,
    /// What it came to, or the panic it ended in.
    made: Arc<Mutex<Option<std::thread::Result<T>>>>,
}

/// Whose pool works at it.
#[derive(Debug)]
enum Handed {
    ToBevy(Task<()>),
    ToRayon {
        /// Closed once the work has ended.
        ended: Pin<Box<async_channel::Receiver<()>>>,
        wanted: Wanted,
    },
}

/// Has work that hasn't begun given up once this is dropped, unless it is detached.
#[derive(Debug, Default)]
struct Wanted {
    given_up: Arc<AtomicBool>,
    detached: bool,
}

impl Drop for Wanted {
    fn drop(&mut self) {
        self.given_up.store(!self.detached, Ordering::Release);
    }
}

impl<T> WorkTask<T> {
    pub fn is_finished(&self) -> bool {
        let ended = match &self.handed {
            Handed::ToBevy(task) => task.is_finished(),
            Handed::ToRayon { ended, .. } => ended.is_closed(),
        };
        ended || lock(&self.made).is_some()
    }

    /// What it comes to, waited for on this thread. Work on a pool that waits for other work may hold
    /// the last thread that work can run on, which then is never done, so it is refused whether or not
    /// a thread is free this time.
    pub fn wait(self) -> T {
        assert!(
            !on_a_pool(),
            "work on a pool waits for other work: it works that out itself, by its `OffFrame`"
        );
        block_on(self)
    }

    /// Lets the work go on with nobody to take what it comes to.
    pub fn detach(self) {
        match self.handed {
            Handed::ToBevy(task) => task.detach(),
            Handed::ToRayon { mut wanted, .. } => wanted.detached = true,
        }
    }
}

impl<T> Future for WorkTask<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        if lock(&self.made).is_none() {
            match &mut self.handed {
                Handed::ToBevy(task) => ready!(Pin::new(task).poll(cx)),
                Handed::ToRayon { ended, .. } => {
                    ready!(ended.as_mut().poll_next(cx));
                }
            }
        }
        let made = lock(&self.made).take().expect("a task is taken once");
        Poll::Ready(made.unwrap_or_else(|panic| resume_unwind(panic)))
    }
}

/// One thing under way, counted against its kind until it is dropped.
pub struct WorkGuard(Arc<AtomicU32>);

impl Drop for WorkGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// Every kind with work under way as the last frame ended, the earliest step first.
#[derive(Resource, Default, Clone)]
pub struct WorkUnderWay(pub Vec<Working>);

/// A kind of work under way, how much of it, and whether a view waits on it.
#[derive(Clone, Copy)]
pub struct Working {
    pub kind: &'static WorkKind,
    pub count: u32,
    pub awaited: bool,
}

impl WorkUnderWay {
    /// Whether a view waits on any of the work under way.
    pub fn awaited(&self) -> bool {
        self.0.iter().any(|working| working.awaited)
    }

    /// What most wants saying of the work under way: the first a view waits on, else the first.
    pub fn foremost(&self) -> Option<Working> {
        let holding = self.0.iter().find(|working| working.awaited);
        holding.or(self.0.first()).copied()
    }

    /// The work under way as a probe tells it.
    pub fn told(&self) -> Vec<ProbeWork> {
        self.0
            .iter()
            .map(|working| ProbeWork {
                name: working.kind.name.to_owned(),
                step: working.kind.step,
                awaited: working.awaited,
                count: working.count,
            })
            .collect()
    }
}

/// A kind of work under way as a probe tells it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct ProbeWork {
    pub name: String,
    pub step: WorkStep,
    /// Whether a view waits on it before it is shown.
    pub awaited: bool,
    pub count: u32,
}

/// How many threads work behind the view. The frames pay for work nobody waits for whatever its
/// priority: a core kept busy slows the others, and what it allocates and frees stalls them.
/// Four such threads took a twelfth of a still view's frame rate and made a seventh of its
/// frames late, where one takes next to nothing.
pub const THREADS_BEHIND: usize = 1;

/// Runs `serve` on a thread of its own for as long as it serves (a socket listened on, a log
/// written as it comes): no work under way, which would never end.
#[allow(clippy::disallowed_methods)]
pub fn service<T: Send + 'static>(
    serve: impl FnOnce() -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    std::thread::spawn(serve)
}

/// Has the thread this runs on give way to every other, for work nothing waits on.
pub fn give_way() {
    // A thread left at the priority it had still works, only beside the frames.
    let _ = set_current_thread_priority(ThreadPriority::Min);
}

/// Lets go of `value` off the main thread, so freeing what a whole game or area is made of never
/// holds up a frame: no work anything waits on.
#[allow(clippy::disallowed_methods)]
pub fn drop_off_thread<T: Send + 'static>(value: T) {
    waited_on().spawn(async move { drop(value) }).detach();
}

/// Starts the threads [`Work::spawn`] hands work to, `threads` of them, unless they have started
/// already. A program that doesn't start them has a quarter of the hardware threads, between one
/// and four, as bevy gives its own pool for such work.
pub fn start_threads(threads: usize) {
    WAITED_ON.get_or_init(|| work_pool(threads));
}

/// How many threads [`Work::spawn`] hands work to.
pub fn threads() -> usize {
    waited_on().thread_num()
}

fn waited_on() -> &'static TaskPool {
    // Asking the system how many threads it has reads files, which costs a frame dearly when
    // asked on every task handed out.
    WAITED_ON.get_or_init(|| {
        let threads = std::thread::available_parallelism().map_or(1, |threads| threads.get());
        work_pool((threads / 4).clamp(1, 4))
    })
}

/// One piece of work that refining work lets go first, for as long as it waits for a thread.
struct GoesFirst;

/// How many pieces of work go first, and the refining work that waits for there to be none.
struct Waiting {
    first: u32,
    refining: Vec<Waker>,
}

static WAITING: Mutex<Waiting> = Mutex::new(Waiting {
    first: 0,
    refining: Vec::new(),
});

impl GoesFirst {
    fn handed() -> GoesFirst {
        lock(&WAITING).first += 1;
        GoesFirst
    }
}

impl Drop for GoesFirst {
    fn drop(&mut self) {
        let mut waiting = lock(&WAITING);
        waiting.first -= 1;
        if waiting.first == 0 {
            let refining = std::mem::take(&mut waiting.refining);
            drop(waiting);
            refining.into_iter().for_each(Waker::wake);
        }
    }
}

/// Ends once no work that goes before refining waits for a thread.
async fn nothing_waits() {
    poll_fn(|cx| {
        let mut waiting = lock(&WAITING);
        if waiting.first == 0 {
            return Poll::Ready(());
        }
        waiting.refining.push(cx.waker().clone());
        Poll::Pending
    })
    .await
}

fn refining_turns() -> &'static async_lock::Semaphore {
    static TURNS: OnceLock<async_lock::Semaphore> = OnceLock::new();
    TURNS.get_or_init(|| async_lock::Semaphore::new((threads() / REFINING_SHARE).max(1)))
}

/// What share of the threads for work the frames wait on refining work takes at most.
const REFINING_SHARE: usize = 4;

/// Whether this thread is one of a pool work is handed to.
fn on_a_pool() -> bool {
    ON_A_POOL.get() || rayon::current_thread_index().is_some()
}

thread_local! {
    static ON_A_POOL: Cell<bool> = const { Cell::new(false) };
}

fn work_pool(threads: usize) -> TaskPool {
    TaskPoolBuilder::new()
        .num_threads(threads.max(1))
        .thread_name("Work".to_owned())
        .on_thread_spawn(|| ON_A_POOL.set(true))
        .build()
}

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

fn take_work_under_way(work: Res<Work>, mut under_way: ResMut<WorkUnderWay>) {
    *under_way = work.under_way();
    let mut tallies = lock(&work.0);
    for tally in tallies.iter_mut() {
        tally.reported = 0;
        tally.awaited = false;
    }
}

static BEHIND: OnceLock<TaskPool> = OnceLock::new();
static WAITED_ON: OnceLock<TaskPool> = OnceLock::new();

static LOADING_BUILT_IN: WorkKind = WorkKind::new("Loading built-in assets", WorkStep::Loading);

/// Registers a shader library embedded in the binary and loads it, as bevy's
/// `load_shader_library!` does, its load counted as work under way.
#[macro_export]
macro_rules! shader_library {
    ($app:expr, $path:literal) => {{
        bevy::asset::embedded_asset!($app, $path);
        $crate::core::work::WorkPlugin::ensure($app);
        let world = $app.world();
        let handle: bevy::prelude::Handle<bevy::shader::Shader> =
            world.resource::<$crate::core::work::Work>().load_embedded(
                world.resource::<bevy::asset::AssetServer>(),
                bevy::asset::embedded_path!($path),
            );
        // A library is never let go of: shaders import it by name as long as the app runs.
        ::core::mem::forget(handle);
    }};
}

/// Loads an asset embedded in the binary, as bevy's `load_embedded_asset!` does, its load counted
/// in `work`.
#[macro_export]
macro_rules! embedded_asset_handle {
    ($work:expr, $assets:expr, $path:literal) => {
        $work.load_embedded($assets, bevy::asset::embedded_path!($path))
    };
}
