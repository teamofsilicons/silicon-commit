//! Request-local correlation context.

use std::future::Future;

struct Context {
    request_id: String,
    reads: bool,
}

tokio::task_local! {
    static REQUEST: Context;
}

/// Runs a request future under its validated correlation identifier. `reads` says that it is a
/// `GET`, which changes nothing.
pub async fn scope<T>(request_id: String, reads: bool, future: impl Future<Output = T>) -> T {
    REQUEST.scope(Context { request_id, reads }, future).await
}

/// Returns the current request identifier, when inside an HTTP request.
#[must_use]
pub fn current_request_id() -> Option<String> {
    REQUEST.try_with(|context| context.request_id.clone()).ok()
}

/// Whether the current request only reads. False outside an HTTP request.
#[must_use]
pub fn reads() -> bool {
    REQUEST.try_with(|context| context.reads).unwrap_or(false)
}
