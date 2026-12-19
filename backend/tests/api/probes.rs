use super::common::{JWT_SECRET, db_state, json_body};
use axum::{
    body::Body,
    http::{Request, StatusCode},
    response::Response,
};
use backend::{AppState, app};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};
use tokio::time::{Instant, pause, resume, timeout};
use tower::ServiceExt;
use tracing::instrument::WithSubscriber;

#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);
impl Write for LogBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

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

#[tokio::test]
async fn database_failures_have_safe_responses_and_logs() {
    let cases = [
        (
            "/catalog",
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "internal error"}),
            "ERROR",
            "database error",
            "kind",
        ),
        (
            "/ready",
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "status": "not_ready",
                "database": "unavailable"
            }),
            "WARN",
            "readiness probe failed",
            "reason",
        ),
    ];

    for (route, status, body, level, message, reason_field) in cases {
        let buffer = LogBuffer::default();
        let writer = buffer.clone();

        let subscriber = tracing_subscriber::fmt()
            .json()
            .without_time()
            .with_current_span(true)
            .with_span_list(false)
            .with_env_filter("backend=trace")
            .with_writer(move || writer.clone())
            .finish();

        let dispatch = tracing::Dispatch::new(subscriber);
        let state = closed_pool_state().await;

        let request = Request::builder()
            .method("GET")
            .uri(format!("{route}?access_token=query-secret"))
            .header("authorization", "Bearer auth-secret")
            .header("cookie", "session=cookie-secret")
            .header("x-request-id", "incoming-secret")
            .body(Body::empty())
            .unwrap();

        let response = timeout(Duration::from_secs(3), app(state).oneshot(request))
            .with_subscriber(dispatch)
            .await
            .expect("request exceeded test deadline")
            .unwrap();

        assert_eq!(response.status(), status);

        let request_id = response
            .headers()
            .get("x-request-id")
            .expect("response must contain request ID")
            .to_str()
            .unwrap()
            .to_owned();

        assert!(uuid::Uuid::parse_str(&request_id).is_ok());
        assert_eq!(json_body(response).await, body);

        let output = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();

        let events: Vec<Value> = output
            .lines()
            .map(|line| serde_json::from_str(line).expect("invalid JSON log"))
            .collect();

        let failure = events
            .iter()
            .find(|event| event["fields"]["message"] == message)
            .expect("database failure must be logged");

        assert_eq!(failure["level"], level);
        assert_eq!(failure["fields"][reason_field], "pool_closed");

        if route == "/catalog" {
            assert_eq!(failure["fields"]["sqlstate"], "unknown");
        }

        let completed = events
            .iter()
            .find(|event| event["fields"]["message"] == "http request completed")
            .expect("request completion must be logged");

        assert_eq!(completed["fields"]["status"], json!(status.as_u16()));

        let duration = completed["fields"]["duration_ms"]
            .as_f64()
            .expect("duration must be a number");

        assert!(duration >= 0.0);

        for event in [failure, completed] {
            assert_eq!(event["span"]["request_id"], request_id.as_str());
            assert_eq!(event["span"]["method"], "GET");
            assert_eq!(event["span"]["route"], route);
        }

        for secret in [
            "password-secret",
            "query-secret",
            "auth-secret",
            "cookie-secret",
            "incoming-secret",
            "postgres://",
        ] {
            assert!(
                !output.contains(secret),
                "sensitive value appeared in logs: {secret}"
            );
        }
    }
}
