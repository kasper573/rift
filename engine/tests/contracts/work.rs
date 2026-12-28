use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::Duration;

use bevy::app::AppExit;
use bevy::prelude::*;
use bevy::tasks::AsyncComputeTaskPool;
use bevy::tasks::futures::check_ready;
use engine::core::work::{
    OffFrame, ProbeWork, Work, WorkKind, WorkPlugin, WorkStep, WorkUnderWay, off_frame, wait_for,
};
use engine::core::{jobs, par, work};

static READING: WorkKind = WorkKind::new("Reading", WorkStep::Loading);
static STANDING: WorkKind = WorkKind::new("Standing", WorkStep::Standing);
static BETTERING: WorkKind = WorkKind::new("Bettering", WorkStep::Refining);

fn told(app: &App) -> Vec<(String, u32)> {
    let told: Vec<ProbeWork> = app.world().resource::<WorkUnderWay>().told();
    told.into_iter()
        .map(|work| (work.name, work.count))
        .collect()
}

/// Whatever shows progress sees work handed off the frame for as long as it runs and work that is
/// a state for the frame it is told in, the earliest step first, and says first what a view waits
/// on: a state told as awaited.
#[test]
fn work_is_told_as_under_way_while_it_lasts() {
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), WorkPlugin));
    let work = app.world().resource::<Work>().clone();
    let (finish, finished) = mpsc::channel::<()>();
    let reading = work.thread(&READING, move |_| {
        let _ = finished.recv();
    });
    work.report_awaited(&STANDING, 2);
    app.update();
    assert_eq!(
        told(&app),
        [("Reading".to_owned(), 1), ("Standing".to_owned(), 2)]
    );
    let under_way = app.world().resource::<WorkUnderWay>();
    assert!(under_way.awaited());
    let foremost = under_way.foremost().expect("work under way");
    assert_eq!((foremost.kind.name, foremost.count), ("Standing", 2));

    app.update();
    assert_eq!(told(&app), [("Reading".to_owned(), 1)]);
    assert!(!app.world().resource::<WorkUnderWay>().awaited());

    finish.send(()).expect("the reading waits");
    reading.join().expect("the reading ends");
    app.update();
    assert!(told(&app).is_empty());
    assert!(app.world().resource::<WorkUnderWay>().foremost().is_none());
}

/// Whoever waits on what work brings knows when nothing may bring it any more: what came of work
/// is at hand as soon as none is under way, and work that has begun and ended since tells.
#[test]
fn work_at_rest_has_brought_all_it_brings() {
    let work = Work::default();
    let mut rested = work.at_rest().expect("none has begun");
    for piece in 0..1000 {
        let mut task = work.spawn(&READING, async move { piece });
        let now = loop {
            if let Some(now) = work.at_rest() {
                break now;
            }
            thread::yield_now();
        };
        assert_eq!(check_ready(&mut task), Some(piece));
        assert_ne!(now, rested, "a piece of work came between");
        rested = now;
    }
    assert_eq!(work.at_rest(), Some(rested));
}

/// What no frame may work out is worked out by the work handed off it, on another thread than the
/// one that asked, and by whoever has no frames to hold up and waits.
#[test]
fn what_no_frame_may_work_out_is_worked_out_off_it() {
    fn heavy(_: &OffFrame) -> thread::ThreadId {
        thread::current().id()
    }

    let work = Work::default();
    let mut task = work.spawn(&STANDING, off_frame(heavy));
    while !task.is_finished() {
        thread::yield_now();
    }
    assert_ne!(check_ready(&mut task), Some(thread::current().id()));
    assert_eq!(wait_for(heavy), thread::current().id());
}

/// Work on a pool never waits for other work, which may need the very thread it holds: the wait is
/// refused at once, however many threads are free. Work on a thread of its own may wait.
#[test]
fn work_on_a_pool_is_refused_a_wait_for_other_work() {
    fn refused(work: &Work) -> bool {
        let other = work.spawn(&READING, async {});
        catch_unwind(AssertUnwindSafe(|| other.wait())).is_err()
    }

    let work = Work::default();
    let handing_out = work.clone();
    let spawned = work.spawn(&STANDING, async move { refused(&handing_out) });
    assert!(spawned.wait());
    let handing_out = work.clone();
    let behind = work.behind(&STANDING, async move { refused(&handing_out) });
    assert!(behind.wait());
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build();
    let pool = pool.expect("a pool");
    let handing_out = work.clone();
    let on_rayons = work.work_out_on(&pool, &STANDING, move |_| refused(&handing_out));
    assert!(on_rayons.wait());
    let handing_out = work.clone();
    let on_its_own = work.thread(&STANDING, move |_| refused(&handing_out));
    assert!(!on_its_own.join().expect("it ends"));
}

/// What betters a view never goes ahead of what a view still lacks: handed over first, it begins
/// only once all of that has begun.
#[test]
fn what_a_view_lacks_begins_before_what_betters_it() {
    let work = Work::default();
    let (begin, begun) = mpsc::channel();
    let busy: Vec<_> = (0..work::threads())
        .map(|_| {
            let (end, ended) = mpsc::channel::<()>();
            let begin = begin.clone();
            let task = work.spawn(&STANDING, async move {
                let _ = begin.send("busy");
                let _ = ended.recv();
            });
            (end, task)
        })
        .collect();
    assert!(begun.iter().take(busy.len()).all(|name| name == "busy"));
    let tells = |name| {
        let begin = begin.clone();
        async move {
            let _ = begin.send(name);
        }
    };
    let bettering = work.refine(&BETTERING, tells("bettering"));
    let lacking = [(); 3].map(|()| work.spawn(&STANDING, tells("lacking")));
    let mut busy = busy.into_iter();
    drop(busy.next());
    let order: Vec<&str> = begun.iter().take(1 + lacking.len()).collect();
    assert_eq!(order, ["lacking", "lacking", "lacking", "bettering"]);
    drop(busy);
    bettering.wait();
}

/// What is made once is made by whoever asks for it, though a pass within the making has its thread
/// take up more work of the pool that asks for the same: nobody waits for what its own thread makes.
#[test]
fn what_is_made_once_is_made_though_its_making_takes_up_work_that_asks_for_it() {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build();
    let kept = OnceLock::new();
    let asked = || {
        *par::made_once(&kept, || {
            rayon::yield_now();
            thread::current().id()
        })
    };
    let (one, other) = (Mutex::new(None), Mutex::new(None));
    pool.expect("a pool").scope(|scope| {
        scope.spawn(|_| *one.lock().expect("held") = Some(asked()));
        scope.spawn(|_| *other.lock().expect("held") = Some(asked()));
    });
    let one = one.into_inner().expect("held");
    assert!(one.is_some());
    assert_eq!(one, other.into_inner().expect("held"));
}

/// A program ends only once the work off the frame it began is done, though the app that asked for
/// it is gone by then: what such work holds of the machine, as the graphics driver, goes with the
/// program.
#[test]
fn a_program_ends_once_the_work_it_began_is_done_though_its_app_is_gone() {
    /// Goes with the app, which the work begun hears of.
    #[derive(Resource)]
    struct Asking(#[expect(dead_code, reason = "heard as it is dropped")] Mutex<mpsc::Sender<()>>);

    let done = Arc::new(AtomicBool::new(false));
    let ended = done.clone();
    let mut app = App::new();
    app.add_plugins(TaskPoolPlugin::default());
    app.set_runner(move |mut app| {
        let (asking, asked) = mpsc::channel::<()>();
        let (begin, begun) = mpsc::channel::<()>();
        app.insert_resource(Asking(Mutex::new(asking)));
        #[expect(
            clippy::disallowed_methods,
            reason = "bevy hands out the making of a pipeline so, uncounted"
        )]
        let making = AsyncComputeTaskPool::get().spawn(async move {
            let _ = begin.send(());
            let _ = asked.recv();
            thread::sleep(Duration::from_millis(100));
            ended.store(true, Ordering::Release);
        });
        begun.recv().expect("the work begins");
        drop(making);
        drop(app);
        AppExit::Success
    });

    assert_eq!(jobs::run(&mut app), AppExit::Success);
    assert!(done.load(Ordering::Acquire), "its work went on after it");
}
