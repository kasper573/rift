use std::sync::LazyLock;

use bevy_app::App;
use engine::core::work::{NoFrames, OffFrame};

/// Steps `app` until `done`, however long the threads its tasks run on take: what a test waits
/// for is a state, so how it ends never depends on how fast the machine is. A wait that never
/// ends is a hang the test run's own limit stops.
pub fn until(app: &mut App, mut done: impl FnMut(&mut App) -> bool) {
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
