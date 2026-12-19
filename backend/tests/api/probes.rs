use super::common::{JWT_SECRET, db_state, json_body};
use axum::{
    body::Body,
    http::{Request, StatusCode},
    response::Response,
};
use backend::{AppState, app};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use tokio::time::{Instant, pause, resume, timeout};
use tower::ServiceExt;

async fn closed_pool_state() -> AppState {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .min_connections(0)
        .connect_lazy("postgres://probe:password-secret@127.0.0.1:1/probe")
        .unwrap();

    pool.close().await;

    AppState {
        pool,
        jwt_secret: JWT_SECRET.to_owned(),
    }
}

async fn probe(state: AppState, uri: &str) -> Response {
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();

    timeout(Duration::from_secs(3), app(state).oneshot(request))
        .await
        .expect("probe request exceeded test deadline")
        .unwrap()
}

#[tokio::test]
async fn health_works_with_closed_pool() {
    let response = probe(closed_pool_state().await, "/health").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await, json!({"status": "ok"}));
}

#[tokio::test]
async fn ready_returns_503_with_closed_pool() {
    let response = probe(closed_pool_state().await, "/ready").await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        json_body(response).await,
        json!({
            "status": "not_ready",
            "database": "unavailable"
        })
    );
}

#[ignore]
#[tokio::test]
async fn ready_returns_200_with_database() {
    let response = probe(db_state().await, "/ready").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_body(response).await,
        json!({
            "status": "ready",
            "database": "up"
        })
    );
}

#[ignore]
#[tokio::test]
async fn ready_has_total_timeout_and_recovers() {
    let state = db_state().await;
    let connection = state.pool.acquire().await.unwrap();
    pause();
    let started = Instant::now();
    let response = probe(state.clone(), "/ready").await;
    let elapsed = started.elapsed();
    resume();

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        json_body(response).await,
        json!({
            "status": "not_ready",
            "database": "unavailable"
        })
    );
    assert!(elapsed >= Duration::from_secs(1));
    assert!(elapsed < Duration::from_secs(3));

    let health = probe(state.clone(), "/health").await;

    assert_eq!(health.status(), StatusCode::OK);
    assert_eq!(json_body(health).await, json!({"status": "ok"}));

    drop(connection);

    let recovered = probe(state, "/ready").await;

    assert_eq!(recovered.status(), StatusCode::OK);
    assert_eq!(
        json_body(recovered).await,
        json!({
            "status": "ready",
            "database": "up"
        })
    );
}
