mod catalog;
mod config;
mod error;
mod health;
mod products;
mod sales;
mod state;
mod orders;
mod sales;

use axum::Router;
pub use config::Config;
pub use state::AppState;

pub fn app(state: AppState) -> Router {
    Router::new()
        .merge(health::router())
        .merge(sales::router())
        .merge(products::router())
        .merge(catalog::router())
        .merge(orders::router)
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

    #[derive(sqlx::FromRow)]
    struct SavedSale {
        title: String,
        starts_at: chrono::DateTime<chrono::Utc>,
        ends_at: chrono::DateTime<chrono::Utc>,
    }

    #[derive(sqlx::FromRow)]
    struct SavedProduct {
        sale_id: uuid::Uuid,
        title: String,
        stock: i32,
    }

    async fn count_sales(pool: &sqlx::PgPool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM sales")
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn count_products(pool: &sqlx::PgPool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM products")
            .fetch_one(pool)
            .await
            .unwrap()
    }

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

        let response = app(state.clone())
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

        let id = uuid::Uuid::parse_str(body["id"].as_str().unwrap()).unwrap();
        let saved = sqlx::query_as::<_, SavedSale>(
            "SELECT title, starts_at, ends_at FROM sales WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .unwrap();

        assert_eq!(saved.title, "Вечерняя распродажа");
        let starts_at: chrono::DateTime<chrono::Utc> = "2026-10-03T20:00:00Z".parse().unwrap();
        let ends_at: chrono::DateTime<chrono::Utc> = "2026-10-03T22:00:00Z".parse().unwrap();
        assert_eq!(saved.starts_at, starts_at);
        assert_eq!(saved.ends_at, ends_at);
        assert_eq!(count_sales(&state.pool).await, 1);
    }

    #[ignore]
    #[tokio::test]
    async fn create_sale_rejects_inverted_window() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

        let response = app(state.clone())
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
        assert_eq!(count_sales(&state.pool).await, 0);
    }

    #[ignore]
    #[tokio::test]
    async fn create_sale_rejects_blank_title() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

        let response = app(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/sales")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "title": "   ",
                            "starts_at": "2026-10-03T20:00:00Z",
                            "ends_at": "2026-10-03T22:00:00Z"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(count_sales(&state.pool).await, 0);
    }

    #[ignore]
    #[tokio::test]
    async fn create_sale_rejects_long_title() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

        let response = app(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/sales")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "title": "а".repeat(201),
                            "starts_at": "2026-10-03T20:00:00Z",
                            "ends_at": "2026-10-03T22:00:00Z"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(count_sales(&state.pool).await, 0);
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

        let response = app(state.clone())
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

        let id = uuid::Uuid::parse_str(body["id"].as_str().unwrap()).unwrap();
        let saved = sqlx::query_as::<_, SavedProduct>(
            "SELECT sale_id, title, stock FROM products WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .unwrap();

        assert_eq!(saved.sale_id.to_string(), sale_id);
        assert_eq!(saved.title, "Наушники");
        assert_eq!(saved.stock, 10);
        assert_eq!(count_products(&state.pool).await, 1);
    }

    #[ignore]
    #[tokio::test]
    async fn create_product_unknown_sale_returns_404() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

        let response = app(state.clone())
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
        assert_eq!(count_products(&state.pool).await, 0);
    }

    #[ignore]
    #[tokio::test]
    async fn create_product_rejects_negative_stock() {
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

        let response = app(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/sales/{sale_id}/products"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "title": "Наушники", "stock": -1 }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(count_products(&state.pool).await, 0);
    }

    #[ignore]
    #[tokio::test]
    async fn create_product_rejects_blank_title() {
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

        let response = app(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/sales/{sale_id}/products"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "title": "   ", "stock": 10 }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(count_products(&state.pool).await, 0);
    }

    #[ignore]
    #[tokio::test]
    async fn catalog_uses_explicit_sale_window() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

        let as_of: chrono::DateTime<chrono::Utc> = "2026-10-03T21:00:00Z".parse().unwrap();
        let start: chrono::DateTime<chrono::Utc> = "2026-10-03T20:00:00Z".parse().unwrap();
        let end: chrono::DateTime<chrono::Utc> = "2026-10-03T22:00:00Z".parse().unwrap();
        let second = chrono::Duration::seconds(1);

        let rows = [
            ("ровно с начала", as_of, end),
            ("еще не началась", as_of + second, end),
            ("еще не закончилась", start, as_of + second),
            ("конец", start, as_of),
        ];

        for (title, starts_at, ends_at) in rows {
            let sale_id: uuid::Uuid = sqlx::query_scalar(
                "INSERT INTO sales(title, starts_at, ends_at) VALUES ($1, $2, $3) RETURNING id",
            )
            .bind(title)
            .bind(starts_at)
            .bind(ends_at)
            .fetch_one(&state.pool)
            .await
            .unwrap();

            sqlx::query("INSERT INTO products (sale_id, title, stock) VALUES ($1, $2, 1)")
                .bind(sale_id)
                .bind(title)
                .execute(&state.pool)
                .await
                .unwrap();
        }

        let items = catalog::catalog_item(&state.pool, 50, as_of).await.unwrap();
        let titles: Vec<_> = items.into_iter().map(|item| item.title).collect();
        assert_eq!(titles, vec!["еще не закончилась", "ровно с начала"]);
    }

    #[ignore]
    #[tokio::test]
    async fn catalog_is_empty_without_products() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

        let as_of: chrono::DateTime<chrono::Utc> = "2026-10-03T21:00:00Z".parse().unwrap();
        let items = catalog::catalog_item(&state.pool, 50, as_of).await.unwrap();
        assert!(items.is_empty());
    }

    #[ignore]
    #[tokio::test]
    async fn catalog_includes_sold_out_products() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

        let as_of: chrono::DateTime<chrono::Utc> = "2026-10-03T21:00:00Z".parse().unwrap();
        let start: chrono::DateTime<chrono::Utc> = "2026-10-03T20:00:00Z".parse().unwrap();
        let end: chrono::DateTime<chrono::Utc> = "2026-10-03T22:00:00Z".parse().unwrap();

        let sale_id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO sales(title, starts_at, ends_at) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind("активная")
        .bind(start)
        .bind(end)
        .fetch_one(&state.pool)
        .await
        .unwrap();

        sqlx::query("INSERT INTO products (sale_id, title, stock) VALUES ($1, $2, 0)")
            .bind(sale_id)
            .bind("распродан")
            .execute(&state.pool)
            .await
            .unwrap();

        let items = catalog::catalog_item(&state.pool, 50, as_of).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "распродан");
        assert_eq!(items[0].stock, 0);
    }

    #[ignore]
    #[tokio::test]
    async fn catalog_orders_by_start_then_created_at_then_id() {
        let state = db_state().await;
        sqlx::query("TRUNCATE TABLE products, sales")
            .execute(&state.pool)
            .await
            .expect("truncate failed");

        let as_of: chrono::DateTime<chrono::Utc> = "2026-10-03T21:00:00Z".parse().unwrap();
        let start: chrono::DateTime<chrono::Utc> = "2026-10-03T20:00:00Z".parse().unwrap();
        let later_start: chrono::DateTime<chrono::Utc> = "2026-10-03T20:30:00Z".parse().unwrap();
        let end: chrono::DateTime<chrono::Utc> = "2026-10-03T22:00:00Z".parse().unwrap();
        let earlier: chrono::DateTime<chrono::Utc> = "2026-10-03T20:00:00Z".parse().unwrap();
        let later: chrono::DateTime<chrono::Utc> = "2026-10-03T20:10:00Z".parse().unwrap();

        let first_sale: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO sales(title, starts_at, ends_at) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind("первая")
        .bind(start)
        .bind(end)
        .fetch_one(&state.pool)
        .await
        .unwrap();

        let second_sale: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO sales(title, starts_at, ends_at) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind("вторая")
        .bind(later_start)
        .bind(end)
        .fetch_one(&state.pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO products (sale_id, title, stock, created_at) VALUES ($1, $2, 1, $3)",
        )
        .bind(first_sale)
        .bind("позже создан")
        .bind(later)
        .execute(&state.pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO products (id, sale_id, title, stock, created_at)
             VALUES ($1, $2, $3, 1, $4)",
        )
        .bind(uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000002").unwrap())
        .bind(first_sale)
        .bind("больший id")
        .bind(earlier)
        .execute(&state.pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO products (id, sale_id, title, stock, created_at)
             VALUES ($1, $2, $3, 1, $4)",
        )
        .bind(uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap())
        .bind(first_sale)
        .bind("меньший id")
        .bind(earlier)
        .execute(&state.pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO products (sale_id, title, stock, created_at) VALUES ($1, $2, 1, $3)",
        )
        .bind(second_sale)
        .bind("вторая акция")
        .bind(earlier)
        .execute(&state.pool)
        .await
        .unwrap();

        let items = catalog::catalog_item(&state.pool, 50, as_of).await.unwrap();
        let titles: Vec<_> = items.into_iter().map(|item| item.title).collect();
        assert_eq!(
            titles,
            vec!["меньший id", "больший id", "позже создан", "вторая акция"]
        );
    }
}
