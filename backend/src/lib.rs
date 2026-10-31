mod config;
mod error;
mod health;
mod products;
mod sales;
mod state;

pub use config::Config;
pub use state::AppState;

use axum::Router;

pub fn app(state: AppState) -> Router {
    Router::new()
        .merge(health::router())
        .merge(sales::router())
        .merge(products::router())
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
    use serde_json::{Value, json};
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

    async fn db_state() -> AppState {
        dotenvy::dotenv().ok();
        let url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL is not set");
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .connect(&url)
            .await
            .expect("postgres is not reachable");
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("migrations failed");
        AppState { pool }
    }

    async fn json_body(response: axum::response::Response) -> Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[ignore]
    #[tokio::test]
    async fn health_returns_ok_json() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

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

    #[ignore]
    #[tokio::test]
    async fn create_sale_returns_201() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

        let response = app(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/sales")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "title": "Вечерняя распродажа",
                            "starts_at": "2026-10-03T20:00:00Z",
                            "ends_at": "2026-10-03T22:00:00Z"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::CREATED);
        let body = json_body(response).await;
        assert_eq!(body["title"], "Вечерняя распродажа");
        assert!(body["id"].is_string());
    }

    #[ignore]
    #[tokio::test]
    async fn create_sale_rejects_inverted_window() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

        let response = app(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/sales")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "title": "Сломанная акция",
                            "starts_at": "2026-10-03T22:00:00Z",
                            "ends_at": "2026-10-03T20:00:00Z"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(response).await, json!({ "error": "bad request" }));
    }

    #[ignore]
    #[tokio::test]
    async fn create_product_returns_201() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

        let sale = app(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/sales")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "title": "Вечерняя распродажа",
                            "starts_at": "2026-10-03T20:00:00Z",
                            "ends_at": "2026-10-03T22:00:00Z"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        let sale_id = json_body(sale).await["id"].as_str().unwrap().to_string();

        let response = app(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/sales/{sale_id}/products"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "title": "Наушники", "stock": 10 }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::CREATED);
        let body = json_body(response).await;
        assert_eq!(body["title"], "Наушники");
        assert_eq!(body["stock"], 10);
        assert_eq!(body["sale_id"], sale_id);
    }

    #[ignore]
    #[tokio::test]
    async fn create_product_unknown_sale_returns_404() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

        let response = app(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/sales/11111111-1111-1111-1111-111111111111/products")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "title": "Наушники", "stock": 10 }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(json_body(response).await, json!({ "error": "not found" }));
    }
}
