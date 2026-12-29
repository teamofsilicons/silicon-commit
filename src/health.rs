//! The two health addresses of the API and the worker.
//!
//! * `GET /healthz`: the program runs. It asks nobody.
//! * `GET /readyz`: it can work: its own database answers and it was not asked to stop. Other
//!   services are left out on purpose, or a slow Silicon Accounts would stop every copy at once.

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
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

/// Routes `/healthz` and `/readyz` for a process that uses `pool`.
pub(crate) fn routes<S>(pool: PgPool, stopping: Stopping) -> Router<S> {
    Router::new()
        .route("/healthz", get(alive))
        .route("/readyz", get(ready))
        .with_state((pool, stopping))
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
