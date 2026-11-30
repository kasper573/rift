pub use std::alloc::System as ServiceAllocator;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

pub fn allocated_bytes() -> Option<u64> {
    None
}

pub async fn heap_profile() -> Response {
    (
        StatusCode::NOT_FOUND,
        "heap profiling runs only on Linux and macOS",
    )
        .into_response()
}

pub async fn cpu_profile() -> Response {
    (
        StatusCode::NOT_FOUND,
        "CPU profiling runs only on Linux and macOS",
    )
        .into_response()
}
