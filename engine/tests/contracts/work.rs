use std::sync::mpsc;

use bevy::prelude::*;
use engine::core::work::{ProbeWork, Work, WorkKind, WorkPlugin, WorkStep, WorkUnderWay};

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
