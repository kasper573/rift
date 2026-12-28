use std::sync::LazyLock;

use bevy_app::App;
use engine::core::work::{NoFrames, OffFrame};

/// Steps `app` until `done`, however long the threads its tasks run on take: what a test waits
/// for is a state, so how it ends never depends on how fast the machine is. A wait that never
/// ends is a hang the test run's own limit stops.
///
/// A worker of the pool that waited here could hold up the very pass the wait is for: one it left off
/// to take this up.
pub fn until(app: &mut App, mut done: impl FnMut(&mut App) -> bool) {
    assert!(
        rayon::current_thread_index().is_none(),
        "a wait for an app's work takes a thread of its own, not one the work is done on"
    );
    loop {
        app.update();
        if done(app) {
            return;
        }
        std::thread::yield_now();
    }
}

/// What a test reads whole ground by, as it has no frames to hold up.
pub fn off() -> &'static OffFrame {
    static TEST: LazyLock<NoFrames> = LazyLock::new(NoFrames::default);
    TEST.off()
}
