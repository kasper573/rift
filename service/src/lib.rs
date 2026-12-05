pub use axum_prometheus::metrics_exporter_prometheus::PrometheusHandle;
pub use profiling::ServiceAllocator;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::Request;
use axum::routing::get;
use axum::{Router, ServiceExt};
use axum_prometheus::PrometheusMetricLayerBuilder;
use axum_prometheus::metrics_exporter_prometheus::PrometheusBuilder;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tower_http::normalize_path::NormalizePath;

/// jemalloc as the binary's allocator. It hands what is freed back to the system, as the system
/// allocator does only reluctantly, so a process that loads and drops a lot keeps no more than it
/// holds; and it does so on threads of its own, so no allocation waits for it. What is freed is
/// kept for reuse a second, then handed back outright: pages only marked free would still count
/// as the process's until the system runs short.
#[macro_export]
macro_rules! allocator {
    ($allocator:ty, $init:expr, $options:literal) => {
        #[global_allocator]
        static GLOBAL_ALLOCATOR: $allocator = $init;

        // SAFETY: jemalloc reads its options from this one symbol at startup, and nothing else
        // exports it.
        #[unsafe(export_name = "malloc_conf")]
        pub static MALLOC_CONF: &[u8] = concat!(
            "background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:0",
            $options,
            "\0"
        )
        .as_bytes();
    };
}

/// [`allocator!`] for a program someone sits at, whose work is one frame loop with helpers
/// beside it. jemalloc gives a program four arenas a core, each keeping part-filled runs of its
/// own, so on a machine of many cores such a program holds a fifth more than it has allocated;
/// with eight it holds what it uses, and its frames and its loading measured no slower.
#[macro_export]
macro_rules! windowed_allocator {
    () => {
        $crate::allocator!(
            $crate::ServiceAllocator,
            $crate::ServiceAllocator,
            ",narenas:8"
        );
    };
}

/// The variable, and its value, that has a binary on [`allocator!`] hand what it frees back to the
/// system at once rather than over the seconds after: slower, but what the system sees the process
/// hold is then what it holds.
pub const FREEING_AT_ONCE: (&str, &str) = ("MALLOC_CONF", "dirty_decay_ms:0,muzzy_decay_ms:0");

/// The binary's allocator, as [`allocator!`] sets it, sampling what is allocated for heap profiles.
#[macro_export]
macro_rules! heap_profiling {
    () => {
        $crate::heap_profiling!($crate::ServiceAllocator, $crate::ServiceAllocator);
    };
    ($allocator:ty, $init:expr) => {
        $crate::allocator!(
            $allocator,
            $init,
            ",prof:true,prof_active:true,lg_prof_sample:19"
        );
    };
}

// jemalloc doesn't build for MSVC and pprof-rs samples only Linux and macOS, so elsewhere the
// services run on the system allocator, unprofiled.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    path = "unprofiled.rs"
)]
mod profiling;

/// What the allocator holds for live allocations, where it reports that.
pub fn allocated_bytes() -> Option<u64> {
    profiling::allocated_bytes()
}

pub async fn serve(name: &str, at: SocketAddr, router: Router) {
    let app = track(router, recorder());
    let listener = TcpListener::bind(at)
        .await
        .unwrap_or_else(|error| panic!("could not bind {at}: {error}"));
    println!("{name} listening on {at}");
    let stop = Arc::new(Notify::new());
    let signal = stop.clone();
    ctrlc::set_handler(move || signal.notify_one()).expect("install stop handler");
    let app = NormalizePath::trim_trailing_slash(app);
    axum::serve(listener, ServiceExt::<Request>::into_make_service(app))
        .with_graceful_shutdown(async move { stop.notified().await })
        .await
        .expect("serve");
}

pub fn recorder() -> PrometheusHandle {
    metrics_process::Collector::default().describe();
    PrometheusBuilder::new()
        .set_buckets(&[
            0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5,
        ])
        .expect("non-empty histogram buckets")
        .install_recorder()
        .expect("prometheus recorder installs")
}

pub fn track(router: Router, handle: PrometheusHandle) -> Router {
    let (layer, handle) = PrometheusMetricLayerBuilder::new()
        .with_metrics_from_fn(|| handle)
        .build_pair();
    router
        .layer(layer)
        .route(
            "/metrics",
            get(move || async move {
                metrics_process::Collector::default().collect();
                handle.render()
            }),
        )
        .route("/debug/pprof/heap", get(profiling::heap_profile))
        .route("/debug/pprof/profile", get(profiling::cpu_profile))
}

/// What a game server publishes about the game it runs, at [`GAME_INFO_ROUTE`].
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct GameInfo {
    pub name: String,
}

pub const GAME_INFO_ROUTE: &str = "/game";
