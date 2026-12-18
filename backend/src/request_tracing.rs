use axum::{
    extract::{MatchedPath, Request},
    http::HeaderValue,
    middleware::Next,
    response::Response,
};
use std::time::Instant;
use tracing::Instrument;
use uuid::Uuid;

const REQUEST_ID_HEADER: &str = "x-request-id";

pub(crate) async fn trace_request(mut request: Request, next: Next) -> Response {
    let started = Instant::now();

    let request_id = Uuid::new_v4().to_string();
    let method = request.method().clone();

    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(MatchedPath::as_str)
        .unwrap_or("<unmatched>")
        .to_owned();

    let request_id_header =
        HeaderValue::from_str(&request_id).expect("generated UUID is a valid HTTP header");

    request
        .headers_mut()
        .insert(REQUEST_ID_HEADER, request_id_header.clone());

    let span = tracing::info_span!(
        "http_request",
        request_id = %request_id,
        method = %method,
        route = %route,
    );

    async move {
        let mut response = next.run(request).await;

        response
            .headers_mut()
            .insert(REQUEST_ID_HEADER, request_id_header);

        tracing::info!(
            status = response.status().as_u16(),
            duration_ms = started.elapsed().as_secs_f64() * 1000.0,
            "http request completed",
        );

        response
    }
    .instrument(span)
    .await
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashSet,
        io::{self, Write},
        sync::{Arc, Mutex},
    };

    use axum::{
        Json, Router,
        body::Body,
        http::{Request, StatusCode},
        middleware,
        routing::{get, post},
    };
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;
    use tracing::instrument::WithSubscriber;

    use super::trace_request;
    use crate::error::AppError;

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

    async fn purchase(Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
        assert_eq!(body["password"], json!("body-secret"));

        tokio::task::yield_now().await;
        tracing::info!("handler reached");

        (
            StatusCode::CREATED,
            Json(json!({"token": "response-secret"})),
        )
    }

    async fn database_error() -> AppError {
        tokio::task::yield_now().await;

        sqlx::Error::Protocol("database-secret".to_string()).into()
    }

    #[tokio::test]
    async fn logs_metadata_without_sensitive_data() {
        let buffer = LogBuffer::default();
        let writer = buffer.clone();

        let subscriber = tracing_subscriber::fmt()
            .json()
            .without_time()
            .with_current_span(true)
            .with_span_list(false)
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();

        let dispatch = tracing::Dispatch::new(subscriber);

        let router = Router::new()
            .route("/orders/{id}", post(purchase))
            .route("/db-error", get(database_error))
            .layer(middleware::from_fn(trace_request));

        let purchase_request = Request::builder()
            .method("POST")
            .uri("/orders/path-secret?token=query-secret")
            .header("content-type", "application/json")
            .header("authorization", "Bearer authorization-secret")
            .header("cookie", "session=cookie-secret")
            .header("idempotency-key", "idempotency-secret")
            .header("x-request-id", "incoming-secret")
            .body(Body::from(
                json!({
                    "password": "body-secret",
                    "email": "email-secret@example.test"
                })
                .to_string(),
            ))
            .unwrap();

        let cases = [
            (
                purchase_request,
                "POST",
                "/orders/{id}",
                StatusCode::CREATED,
            ),
            (
                Request::builder()
                    .uri("/missing-secret")
                    .body(Body::empty())
                    .unwrap(),
                "GET",
                "<unmatched>",
                StatusCode::NOT_FOUND,
            ),
            (
                Request::builder()
                    .uri("/db-error")
                    .body(Body::empty())
                    .unwrap(),
                "GET",
                "/db-error",
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
        ];

        let mut handles = Vec::new();

        for (request, method, route, status) in cases {
            let router = router.clone();
            let dispatch = dispatch.clone();

            handles.push(tokio::spawn(async move {
                let response = router
                    .oneshot(request)
                    .with_subscriber(dispatch)
                    .await
                    .unwrap();

                assert_eq!(response.status(), status);

                let request_id = response.headers()["x-request-id"]
                    .to_str()
                    .unwrap()
                    .to_owned();

                uuid::Uuid::parse_str(&request_id).unwrap();
                assert_ne!(request_id, "incoming-secret");

                if status == StatusCode::CREATED {
                    let bytes = response.into_body().collect().await.unwrap().to_bytes();

                    let body: Value = serde_json::from_slice(&bytes).unwrap();

                    assert_eq!(body["token"], json!("response-secret"));
                }

                (request_id, method, route, status)
            }));
        }

        let mut expected = Vec::new();

        for handle in handles {
            expected.push(handle.await.unwrap());
        }

        let output = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();

        let events: Vec<Value> = output
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();

        let completed: Vec<&Value> = events
            .iter()
            .filter(|event| event["fields"]["message"] == "http request completed")
            .collect();

        assert_eq!(completed.len(), 3);

        let mut ids = HashSet::new();

        for (request_id, method, route, status) in expected {
            assert!(ids.insert(request_id.clone()));

            let event = completed
                .iter()
                .find(|event| event["span"]["request_id"].as_str() == Some(request_id.as_str()))
                .expect("completion event for request");

            assert_eq!(event["span"]["method"], json!(method));
            assert_eq!(event["span"]["route"], json!(route));
            assert_eq!(event["fields"]["status"], json!(status.as_u16()));

            let duration = event["fields"]["duration_ms"]
                .as_f64()
                .expect("numeric duration_ms");

            assert!(duration >= 0.0);
        }

        for secret in [
            "path-secret",
            "query-secret",
            "authorization-secret",
            "cookie-secret",
            "idempotency-secret",
            "incoming-secret",
            "body-secret",
            "email-secret",
            "response-secret",
            "database-secret",
            "missing-secret",
        ] {
            assert!(
                !output.contains(secret),
                "sensitive value appeared in logs: {secret}"
            );
        }
    }
}
