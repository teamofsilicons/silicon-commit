//! The health addresses of the API and the worker.
//!
//! * `GET /health` and `GET /healthz`: the program runs. It asks nobody.
//! * `GET /readyz`: it can work: its own database answers and it was not asked to stop. Other
//!   services are left out on purpose, or a slow Silicon Accounts would stop every copy at once.

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse as _, Response},
    routing::get,
};
use serde::Serialize;
use sqlx::PgPool;

use crate::{infrastructure::postgres, shutdown::Stopping};

#[derive(Debug, Serialize)]
struct Health {
    status: &'static str,
}

/// Routes `/health`, `/healthz` and `/readyz` for a process that uses `pool`.
pub(crate) fn routes<S>(pool: PgPool, stopping: Stopping) -> Router<S> {
    Router::new()
        .route("/health", get(alive))
        .route("/healthz", get(compatible_liveness))
        .route("/readyz", get(ready))
        .with_state((pool, stopping))
}

async fn alive() -> &'static str {
    "ok"
}

// Installed clients through 0.7 send this header and require a JSON response.
async fn compatible_liveness(headers: HeaderMap) -> Response {
    if headers.contains_key("x-commit-supported-versions") {
        Json(Health { status: "ok" }).into_response()
    } else {
        alive().await.into_response()
    }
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
