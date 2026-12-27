use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use bevy::app::AppExit;
use bevy::prelude::*;
use bevy::tasks::AsyncComputeTaskPool;
use bevy::tasks::futures::check_ready;
use engine::core::jobs;
use engine::core::work::{
    OffFrame, ProbeWork, Work, WorkKind, WorkPlugin, WorkStep, WorkUnderWay, off_frame, wait_for,
};

static READING: WorkKind = WorkKind::new("Reading", WorkStep::Loading);
static STANDING: WorkKind = WorkKind::new("Standing", WorkStep::Standing);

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
    let reading = work.thread(&READING, move || {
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
