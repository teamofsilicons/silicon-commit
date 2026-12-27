//! The two health addresses of the API and the worker.
//!
//! * `GET /healthz`: the program runs. It asks nobody.
//! * `GET /readyz`: it can work: its own database answers and it was not asked to stop. Other
//!   services are left out on purpose, or a slow Silicon Accounts would stop every copy at once.

use std::{
    collections::BTreeMap,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    sync::{Mutex, OnceLock},
    time::Instant,
};

use axum::{
    Json, Router,
    extract::{MatchedPath, Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse as _, Response},
    routing::get,
};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;

use crate::{infrastructure::postgres, shutdown::Stopping};

#[derive(Debug, Serialize)]
struct Health {
    status: &'static str,
}

/// Routes `/healthz` and `/readyz` for a process that uses `pool`.
pub(crate) fn routes<S>(pool: PgPool, stopping: Stopping) -> Router<S> {
    Router::new()
        .route("/health", get(metrics_health))
        .route("/healthz", get(alive))
        .route("/readyz", get(ready))
        .with_state((pool, stopping))
}

struct Metrics {
    started: Instant,
    requests_total: AtomicU64,
    requests_by_endpoint: Mutex<BTreeMap<String, u64>>,
}

static METRICS: OnceLock<Metrics> = OnceLock::new();

fn metrics() -> &'static Metrics {
    METRICS.get_or_init(|| Metrics {
        started: Instant::now(),
        requests_total: AtomicU64::new(0),
        requests_by_endpoint: Mutex::new(BTreeMap::new()),
    })
}

/// Counts completed product API requests while keeping probe traffic out of the totals.
pub(crate) async fn count(request: Request, next: Next) -> Response {
    let path = request.uri().path().to_owned();
    let method = request.method().to_string();
    let endpoint = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_owned())
        .unwrap_or_else(|| path.clone());
    let response = next.run(request).await;
    if !matches!(path.as_str(), "/health" | "/healthz" | "/readyz") {
        let current = metrics();
        current.requests_total.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut counts) = current.requests_by_endpoint.lock() {
            *counts.entry(format!("{method} {endpoint}")).or_default() += 1;
        }
    }
    response
}

fn proc_bytes(file: &str, key: &str) -> Option<u64> {
    std::fs::read_to_string(file)
        .ok()?
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim() == key)
                .then(|| value.split_whitespace().next()?.parse::<u64>().ok())
                .flatten()
        })
        .map(|value| value * 1024)
}

fn storage() -> (Option<u64>, Option<u64>) {
    let Ok(output) = Command::new("df").args(["-kP", "/"]).output() else {
        return (None, None);
    };
    let Some(line) = String::from_utf8_lossy(&output.stdout)
        .lines()
        .nth(1)
        .map(str::to_owned)
    else {
        return (None, None);
    };
    let fields: Vec<_> = line.split_whitespace().collect();
    if fields.len() < 3 {
        return (None, None);
    }
    (
        fields[2].parse::<u64>().ok().map(|value| value * 1024),
        fields[1].parse::<u64>().ok().map(|value| value * 1024),
    )
}

async fn metrics_health() -> Json<Value> {
    let current = metrics();
    let memory_used = proc_bytes("/proc/self/status", "VmRSS");
    let memory_total = proc_bytes("/proc/meminfo", "MemTotal");
    let (storage_used, storage_total) = storage();
    let requests_by_endpoint = current
        .requests_by_endpoint
        .lock()
        .map(|counts| counts.clone())
        .unwrap_or_default();
    Json(serde_json::json!({
        "status": "ok",
        "service": "silicon-commit",
        "uptime_seconds": current.started.elapsed().as_secs(),
        "memory": {"used_bytes": memory_used, "total_bytes": memory_total},
        "storage": {"used_bytes": storage_used, "total_bytes": storage_total},
        "requests_total": current.requests_total.load(Ordering::Relaxed),
        "requests_by_endpoint": requests_by_endpoint,
        "process": {"pid": std::process::id()},
    }))
}

async fn alive() -> Json<Health> {
    Json(Health { status: "ok" })
}

async fn ready(State((pool, stopping)): State<(PgPool, Stopping)>) -> Response {
    if !stopping.is_set() && postgres::ready(&pool).await {
        Json(Health { status: "ready" }).into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(Health {
                status: "not_ready",
            }),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn metrics_health_has_stable_shape() {
        let Json(value) = metrics_health().await;
        assert_eq!(value["service"], "silicon-commit");
        assert!(value["requests_by_endpoint"].is_object());
        assert!(value["process"]["pid"].is_number());
    }
}
