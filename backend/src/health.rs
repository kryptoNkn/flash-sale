use crate::state::AppState;
use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use serde::Serialize;
use std::time::Duration;
use tokio::time::timeout;

const READY_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

#[derive(Serialize)]
struct ReadyResponse {
    status: &'static str,
    database: &'static str,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

async fn ready(State(state): State<AppState>) -> (StatusCode, Json<ReadyResponse>) {
    let check = timeout(READY_TIMEOUT, sqlx::query("SELECT 1").execute(&state.pool)).await;

    let available = match check {
        Ok(Ok(_)) => true,
        Ok(Err(err)) => {
            let reason = match &err {
                sqlx::Error::PoolClosed => "pool_closed",
                sqlx::Error::PoolTimedOut => "pool_timeout",
                sqlx::Error::Io(_) => "io",
                sqlx::Error::Database(_) => "database",
                _ => "sqlx",
            };

            tracing::warn!(reason, "readiness probe failed");
            false
        }
        Err(_) => {
            tracing::warn!(reason = "timeout", "readiness probe failed");
            false
        }
    };

    let (status, body) = if available {
        (
            StatusCode::OK,
            ReadyResponse {
                status: "ready",
                database: "up",
            },
        )
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            ReadyResponse {
                status: "not_ready",
                database: "unavailable",
            },
        )
    };

    (status, Json(body))
}
