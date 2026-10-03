mod config;
mod error;
mod health;
mod state;
mod sales;


pub use config::Config;
pub use state::AppState;

use axum::Router;

pub fn app(state: AppState) -> Router {
    Router::new()
        .merge(health::router())
        .merge(sales::router())
        .fallback(error::not_found)
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
        response::IntoResponse,
    };
    use http_body_util::BodyExt;
    use serde_json::{json, Value};
    use sqlx::postgres::PgPoolOptions;
    use tower::ServiceExt;

    use super::*;
    use crate::error::AppError;

    fn lazy_state() -> AppState {
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy("postgres://flashsale:flashsale@127.0.0.1:5434/flashsale")
            .expect("lazy pool");
        AppState { pool }
    }

    async fn db_state() -> Option<AppState> {
        dotenvy::dotenv().ok();
        let url = std::env::var("DATABASE_URL").ok()?;
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .connect(&url)
            .await
            .ok()?;
        Some(AppState { pool })
    }

    async fn json_body(response: axum::response::Response) -> Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn health_returns_ok_json() {
        let Some(state) = db_state().await else {
            eprintln!("skip health_returns_ok_json: no DATABASE_URL or DB");
            return;
        };

        let response = app(state)
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            json_body(response).await,
            json!({ "status": "ok", "database": "up" })
        );
    }

    #[tokio::test]
    async fn unknown_route_returns_json_not_found() {
        let response = app(lazy_state())
            .oneshot(
                Request::builder()
                    .uri("/no-such-route")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(json_body(response).await, json!({ "error": "not found" }));
    }

    #[tokio::test]
    async fn internal_error_does_not_leak_details() {
        let response = AppError::Internal.into_response();

        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            json_body(response).await,
            json!({ "error": "internal error" })
        );
    }
}
