use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bevy::app::{PluginGroupBuilder, PluginsState};
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::render::renderer::{RenderDevice, RenderQueue, initialize_renderer};
use bevy::render::settings::{Backends, RenderCreation, RenderResources, WgpuSettings};
use bevy::window::ExitCondition;

/// A device of the run's own, to one contract at a time and held for the whole contract: two
/// apps drawing on one device side by side stall each other's frames for good, so contracts on
/// devices of their own run side by side and the rest wait for one to come free.
pub fn exclusive() -> Gpu {
    let pool = &*POOL;
    let mut free = pool.free.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if let Some(device) = free.pop() {
            return Gpu { device };
        }
        free = pool
            .returned
            .wait(free)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

/// A device of the run's own, as [`exclusive`] gives one, once every device is free, holding the
/// rest besides: for a contract that changes what every app of the process draws with, such as
/// the program's derived store, so no other contract draws until it ends.
pub fn alone() -> Alone {
    let pool = &*POOL;
    let mut free = pool.free.lock().unwrap_or_else(PoisonError::into_inner);
    while free.len() < DEVICES {
        free = pool
            .returned
            .wait(free)
            .unwrap_or_else(PoisonError::into_inner);
    }
    let mut devices = free.drain(..).map(|device| Gpu { device });
    let gpu = devices.next().expect("a device");
    Alone {
        gpu,
        _rest: devices.collect(),
    }
}

/// A contract's turn on every device: one to draw on, and the rest held.
pub struct Alone {
    pub gpu: Gpu,
    _rest: Vec<Gpu>,
}

/// A contract's turn on a device.
pub struct Gpu {
    device: usize,
}

impl Gpu {
    /// What an app of the contract draws with, off screen.
    pub fn plugins(&self) -> PluginGroupBuilder {
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .disable::<bevy::winit::WinitPlugin>()
            .disable::<bevy::log::LogPlugin>()
            .set(RenderPlugin {
                render_creation: RenderCreation::Manual(Box::new(self.resources())),
                ..default()
            })
    }

    /// The device, for a contract driving the GPU without an app.
    pub fn device(&self) -> (RenderDevice, RenderQueue) {
        let RenderResources(device, queue, ..) = self.resources();
        (device, queue)
    }

    fn resources(&self) -> RenderResources {
        POOL.devices[self.device].clone()
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        POOL.free
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(self.device);
        POOL.returned.notify_all();
    }
}

/// Has an app whose plugins are all added ready for its first frame.
pub fn make_ready(app: &mut App) {
    while app.plugins_state() != PluginsState::Ready {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
}

/// The bytes of `image` as the app shows it next.
pub fn read_back(app: &mut App, image: Handle<Image>) -> Vec<u8> {
    let read: Arc<Mutex<Option<Vec<u8>>>> = Arc::default();
    let taken = read.clone();
    let asked = app
        .world_mut()
        .spawn(Readback::texture(image))
        .observe(move |read: On<ReadbackComplete>| {
            *taken.lock().unwrap_or_else(PoisonError::into_inner) = Some(read.data.clone());
        })
        .id();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        app.update();
        let bytes = read.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(bytes) = bytes {
            app.world_mut().despawn(asked);
            return bytes;
        }
        assert!(Instant::now() < deadline, "the picture is read back");
    }
}

/// How many contracts draw at once. Each device is made before the first contract draws and
/// holds memory of its own on the GPU, so the pool is kept to what drawing side by side gains.
const DEVICES: usize = 2;

struct Pool {
    devices: Vec<RenderResources>,
    free: Mutex<Vec<usize>>,
    returned: Condvar,
}

/// Every device made at once before any contract draws, and never dropped: the Vulkan loader
/// crashes naming an object on one thread while a device is made or dropped on another.
static POOL: LazyLock<Pool> = LazyLock::new(|| {
    let settings = WgpuSettings::default();
    let backends = settings.backends.unwrap_or(Backends::all());
    Pool {
        devices: (0..DEVICES)
            .map(|_| bevy::tasks::block_on(initialize_renderer(backends, None, &settings)))
            .collect(),
        free: Mutex::new((0..DEVICES).collect()),
        returned: Condvar::new(),
    }
});
