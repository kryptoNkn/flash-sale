mod common;
#[path = "api/order_queries.rs"]
mod order_queries;

use std::clone;

use axum::body::Body;
use axum::http::{Request, StatusCode, response};
use serde::de::Expected;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

use backend::{AppState, app};
use common::{clean, db_state, delete_orders_by_key, json_body, lazy_state};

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

struct Session {
    user_id: Uuid,
    token: String,
}

async fn session(state: &AppState, email: &str, role: &str) -> Session {
    let email = email.trim().to_lowercase();
    let password = "password123";

    sqlx::query(
        r#"
        DELETE FROM order_items
        WHERE order_id IN (
            SELECT orders.id
            FROM orders
            JOIN users ON users.id = orders.customer_id
            WHERE users.email = $1
        )
        "#,
    )
    .bind(&email)
    .execute(&state.pool)
    .await
    .unwrap();

    sqlx::query(
        r#"
        DELETE FROM orders
        WHERE customer_id IN (SELECT id FROM users WHERE email = $1)
        "#,
    )
    .bind(&email)
    .execute(&state.pool)
    .await
    .unwrap();

    sqlx::query("DELETE FROM users WHERE email = $1")
        .bind(&email)
        .execute(&state.pool)
        .await
        .unwrap();

    let response = app(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/register")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "username": "buyer",
                        "email": email,
                        "password": password,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);
    let user_id = json_body(response).await["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    if role != "customer" {
        sqlx::query("UPDATE users SET role = $1 WHERE email = $2")
            .bind(role)
            .bind(&email)
            .execute(&state.pool)
            .await
            .unwrap();
    }

    let response = app(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"email": email, "password": password}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let token = json_body(response).await["token"]
        .as_str()
        .unwrap()
        .to_string();
    Session { user_id, token }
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

#[ignore]
#[tokio::test]
async fn health_returns_ok_json() {
    let state = db_state().await;
    clean(&state.pool).await;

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
    let mut state = lazy_state();
    state.pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_lazy("postgres://flashsale:flashsale@127.0.0.1:1/flashsale_test")
        .unwrap();

    let response = app(state)
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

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
    clean(&state.pool).await;
    let admin = session(&state, "sale-create@example.com", "admin").await;

    let response = app(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/sales")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", admin.token))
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
    let saved =
        sqlx::query_as::<_, SavedSale>("SELECT title, starts_at, ends_at FROM sales WHERE id = $1")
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
    clean(&state.pool).await;
    let admin = session(&state, "sale-inverted@example.com", "admin").await;

    let response = app(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/sales")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", admin.token))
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
    clean(&state.pool).await;
    let admin = session(&state, "sale-blank@example.com", "admin").await;

    let response = app(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/sales")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", admin.token))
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
    clean(&state.pool).await;
    let admin = session(&state, "sale-long-title@example.com", "admin").await;

    let response = app(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/sales")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", admin.token))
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
    clean(&state.pool).await;
    let admin = session(&state, "product-admin@example.com", "admin").await;
    let seller = session(&state, "product-seller@example.com", "seller").await;

    let sale = app(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/sales")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", admin.token))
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
                .header("authorization", format!("Bearer {}", seller.token))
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
    clean(&state.pool).await;
    let seller = session(&state, "unknown-sale-seller@example.com", "seller").await;

    let response = app(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/sales/11111111-1111-1111-1111-111111111111/products")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", seller.token))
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
    clean(&state.pool).await;
    let admin = session(&state, "negative-stock-admin@example.com", "admin").await;
    let seller = session(&state, "negative-stock-seller@example.com", "seller").await;

    let sale = app(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/sales")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", admin.token))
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
                .header("authorization", format!("Bearer {}", seller.token))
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
    clean(&state.pool).await;
    let admin = session(&state, "blank-product-admin@example.com", "admin").await;
    let seller = session(&state, "blank-product-seller@example.com", "seller").await;

    let sale = app(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/sales")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", admin.token))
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
                .header("authorization", format!("Bearer {}", seller.token))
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
    clean(&state.pool).await;

    let now = chrono::Utc::now();
    let hour = chrono::Duration::hours(1);
    let second = chrono::Duration::seconds(1);

    let rows = [
        ("ровно с начала", now, now + hour * 2),
        ("еще не началась", now + hour, now + hour * 2),
        ("еще не закончилась", now - hour, now + hour),
        ("конец", now - hour * 2, now - second),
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

        sqlx::query(
            "INSERT INTO products (seller_id, sale_id, title, stock)
             VALUES ((SELECT id FROM users WHERE email = 'fixture-seller@example.test'), $1, $2, 1)",
        )
            .bind(sale_id)
            .bind(title)
            .execute(&state.pool)
            .await
            .unwrap();
    }

    let response = app(state.clone())
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/catalog")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    let titles: Vec<_> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["title"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        titles,
        vec![
            "еще не закончилась".to_string(),
            "ровно с начала".to_string()
        ]
    );
}

#[ignore]
#[tokio::test]
async fn catalog_is_empty_without_products() {
    let state = db_state().await;
    clean(&state.pool).await;

    let response = app(state.clone())
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/catalog")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 0);
}

#[ignore]
#[tokio::test]
async fn catalog_includes_sold_out_products() {
    let state = db_state().await;
    clean(&state.pool).await;

    let now = chrono::Utc::now();
    let start = now - chrono::Duration::hours(1);
    let end = now + chrono::Duration::hours(1);

    let sale_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO sales(title, starts_at, ends_at) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind("активная")
    .bind(start)
    .bind(end)
    .fetch_one(&state.pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO products (seller_id, sale_id, title, stock)
         VALUES ((SELECT id FROM users WHERE email = 'fixture-seller@example.test'), $1, $2, 0)",
    )
    .bind(sale_id)
    .bind("распродан")
    .execute(&state.pool)
    .await
    .unwrap();

    let response = app(state.clone())
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/catalog")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["title"], "распродан");
    assert_eq!(items[0]["stock"], 0);
}

#[ignore]
#[tokio::test]
async fn catalog_orders_by_start_then_created_at_then_id() {
    let state = db_state().await;
    clean(&state.pool).await;

    let now = chrono::Utc::now();
    let start = now - chrono::Duration::hours(1);
    let later_start = now - chrono::Duration::minutes(30);
    let end = now + chrono::Duration::hours(1);
    let earlier = now - chrono::Duration::minutes(20);
    let later = now - chrono::Duration::minutes(10);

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
        "INSERT INTO products (seller_id, sale_id, title, stock, created_at)
         VALUES ((SELECT id FROM users WHERE email = 'fixture-seller@example.test'), $1, $2, 1, $3)",
    )
        .bind(first_sale)
        .bind("позже создан")
        .bind(later)
        .execute(&state.pool)
        .await
        .unwrap();

    sqlx::query(
        "INSERT INTO products (seller_id, id, sale_id, title, stock, created_at)
         VALUES ((SELECT id FROM users WHERE email = 'fixture-seller@example.test'), $1, $2, $3, 1, $4)",
    )
    .bind(uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000002").unwrap())
    .bind(first_sale)
    .bind("больший id")
    .bind(earlier)
    .execute(&state.pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO products (seller_id, id, sale_id, title, stock, created_at)
         VALUES ((SELECT id FROM users WHERE email = 'fixture-seller@example.test'), $1, $2, $3, 1, $4)",
    )
    .bind(uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap())
    .bind(first_sale)
    .bind("меньший id")
    .bind(earlier)
    .execute(&state.pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO products (seller_id, sale_id, title, stock, created_at)
         VALUES ((SELECT id FROM users WHERE email = 'fixture-seller@example.test'), $1, $2, 1, $3)",
    )
        .bind(second_sale)
        .bind("вторая акция")
        .bind(earlier)
        .execute(&state.pool)
        .await
        .unwrap();

    let response = app(state.clone())
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/catalog")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    let titles: Vec<_> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["title"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        titles,
        vec![
            "меньший id".to_string(),
            "больший id".to_string(),
            "позже создан".to_string(),
            "вторая акция".to_string()
        ]
    );
}

#[ignore]
#[tokio::test]
async fn ten_buyers_cannot_oversell_the_last_item() {
    let setup = db_state().await;
    clean(&setup.pool).await;
    delete_orders_by_key(&setup.pool, "buyer-%").await;
    let customer = session(&setup, "oversell-buyers@example.com", "customer").await;

    let warehouse_id = uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000010").unwrap();
    sqlx::query(
        "INSERT INTO warehouses (id, name) VALUES ($1, 'main') ON CONFLICT (id) DO NOTHING",
    )
    .bind(warehouse_id)
    .execute(&setup.pool)
    .await
    .unwrap();

    let sale_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO sales (title, starts_at, ends_at)
        VALUES ('order sale', now() - interval '1 hour', now() + interval '1 hour')
        RETURNING id
        "#,
    )
    .fetch_one(&setup.pool)
    .await
    .unwrap();
    let product_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO products (seller_id, sale_id, title, stock)
         VALUES ((SELECT id FROM users WHERE email = 'fixture-seller@example.test'), $1, 'Наушники', 1)
         RETURNING id",
    )
    .bind(sale_id)
    .fetch_one(&setup.pool)
    .await
    .unwrap();
    let sku_id: uuid::Uuid =
        sqlx::query_scalar("INSERT INTO sku (product_id, price) VALUES ($1, 1000) RETURNING id")
            .bind(product_id)
            .fetch_one(&setup.pool)
            .await
            .unwrap();
    sqlx::query("INSERT INTO stock (sku_id, warehouse_id, available_quantity) VALUES ($1, $2, 1)")
        .bind(sku_id)
        .bind(warehouse_id)
        .execute(&setup.pool)
        .await
        .unwrap();

    let url = std::env::var("TEST_DATABASE_URL").unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(20)
        .connect(&url)
        .await
        .unwrap();
    let state = AppState {
        pool: pool.clone(),
        jwt_secret: setup.jwt_secret.clone(),
    };

    let mut handles = Vec::new();
    for buyer in 0..20 {
        let state = state.clone();
        let token = customer.token.clone();
        handles.push(tokio::spawn(async move {
            app(state)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/orders")
                        .header("content-type", "application/json")
                        .header("authorization", format!("Bearer {token}"))
                        .body(Body::from(
                            json!({
                                "idempotency_key": format!("buyer-{buyer}"),
                                "items": [{
                                    "sku_id": sku_id,
                                    "warehouse_id": warehouse_id,
                                    "quantity": 1
                                }]
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap()
                .status()
        }));
    }

    let mut created = 0;
    let mut conflict = 0;
    for handle in handles {
        match handle.await.unwrap() {
            StatusCode::CREATED => created += 1,
            StatusCode::CONFLICT => conflict += 1,
            status => panic!("unexpected status {status}"),
        }
    }
    assert_eq!((created, conflict), (1, 19));

    let left: i32 = sqlx::query_scalar(
        "SELECT available_quantity FROM stock WHERE sku_id = $1 AND warehouse_id = $2",
    )
    .bind(sku_id)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let orders: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM orders WHERE idempotency_key LIKE 'buyer-%'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(left, 0);
    assert_eq!(orders, 1);
}

#[ignore]
#[tokio::test]
async fn two_app_instances_cannot_oversell_shared_stock() {
    let setup = db_state().await;
    clean(&setup.pool).await;
    delete_orders_by_key(&setup.pool, "instance-%").await;

    let customer = session(&setup, "two-instances@example.com", "customer").await;

    let warehouse_id = uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000010").unwrap();
    sqlx::query(
        r#"
        INSERT INTO warehouses(id, name)
        VALUES ($1, 'main')
        ON CONFLICT (id) DO NOTHING
        "#,
    )
    .bind(warehouse_id)
    .execute(&setup.pool)
    .await
    .unwrap();

    let sale_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO sales (title, starts_at, ends_at)
        VALUES ('two instances', now() - interval '1 hour', now() + interval '1 hour')
        RETURNING id
        "#,
    )
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    let product_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO products (seller_id, sale_id, title, stock)
        VALUES ((SELECT id FROM users WHERE email = 'fixture-seller@example.test'), $1, 'Iphone 16 Pro', 1)
        RETURNING id
        "#,
    )
    .bind(sale_id)
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    let sku_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO sku (product_id, price)
        VALUES ($1, 100000)
        RETURNING id
        "#,
    )
    .bind(product_id)
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    sqlx::query(
        r#"
        INSERT INTO stock (sku_id, warehouse_id, available_quantity)
        VALUES ($1, $2, 1)
        "#,
    )
    .bind(sku_id)
    .bind(warehouse_id)
    .execute(&setup.pool)
    .await
    .unwrap();

    let url = std::env::var("TEST_DATABASE_URL").unwrap();
    let mut instances = Vec::new();
    for _ in 0..2 {
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .connect(&url)
            .await
            .unwrap();

        instances.push(AppState {
            pool,
            jwt_secret: setup.jwt_secret.clone(),
        });
    }

    let mut handles = Vec::new();
    for (instance, state) in instances.into_iter().enumerate() {
        for buyer in 0..10 {
            let state = state.clone();
            let token = customer.token.clone();
            handles.push(tokio::spawn(async move {
                app(state)
                    .oneshot(
                        Request::builder()
                            .method("POST")
                            .uri("/orders")
                            .header("content-type", "application/json")
                            .header("authorization", format!("Bearer {token}"))
                            .body(Body::from(
                                json!({
                                    "idempotency_key": format!("instance-{instance}-{buyer}"),
                                    "items": [{
                                        "sku_id": sku_id,
                                        "warehouse_id": warehouse_id,
                                        "quantity": 1
                                    }]
                                })
                                .to_string(),
                            ))
                            .unwrap(),
                    )
                    .await
                    .unwrap()
                    .status()
            }));
        }
    }

    let mut created = 0;
    let mut conflict = 0;
    for handle in handles {
        match handle.await.unwrap() {
            StatusCode::CREATED => created += 1,
            StatusCode::CONFLICT => conflict += 1,
            status => panic!("unexpected status {status}"),
        }
    }

    assert_eq!((created, conflict), (1, 19));

    let left: i32 = sqlx::query_scalar(
        r#"
        SELECT available_quantity
        FROM stock
        WHERE sku_id = $1 AND warehouse_id = $2
        "#,
    )
    .bind(sku_id)
    .bind(warehouse_id)
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    let orders: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)
        FROM orders
        WHERE idempotency_key LIKE 'instance-%'
        "#,
    )
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    assert_eq!(left, 0);
    assert_eq!(orders, 1);
}

#[ignore]
#[tokio::test]
async fn order_save_failure_restores_stock() {
    let setup = db_state().await;
    clean(&setup.pool).await;
    let customer = session(&setup, "rollback-order@example.com", "customer").await;
    let warehouse_id = uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000011").unwrap();

    sqlx::query(
        r#"
        INSERT INTO warehouses(id, name)
        VALUES ($1, 'rollback')
        ON CONFLICT (id) DO NOTHING
        "#,
    )
    .bind(warehouse_id)
    .execute(&setup.pool)
    .await
    .unwrap();

    let sale_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO sales(title, starts_at, ends_at)
        VALUES('rollback sale', now() - interval '1 hour', now() + interval '1 hour')
        RETURNING id
        "#,
    )
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    let product_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO products (seller_id, sale_id, title, stock)
        VALUES ((SELECT id FROM users WHERE email = 'fixture-seller@example.test'), $1, 'Iphone 18', 5)
        RETURNING id
        "#,
    )
    .bind(sale_id)
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    let sku_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO sku (product_id, price)
        VALUES ($1, 150000)
        RETURNING id
        "#,
    )
    .bind(product_id)
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    sqlx::query("INSERT INTO stock (sku_id, warehouse_id, available_quantity) VALUES ($1, $2, 5)")
        .bind(sku_id)
        .bind(warehouse_id)
        .execute(&setup.pool)
        .await
        .unwrap();

    // Keep a valid token but remove its user so the order insert fails its FK
    // after stock has been tentatively reserved inside the transaction.
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(customer.user_id)
        .execute(&setup.pool)
        .await
        .unwrap();

    let response = app(AppState {
        pool: setup.pool.clone(),
        jwt_secret: setup.jwt_secret.clone(),
    })
    .oneshot(
        Request::builder()
            .method("POST")
            .uri("/orders")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", customer.token))
            .body(Body::from(
                json!({
                    "idempotency_key": "rollback-order",
                    "items": [{
                        "sku_id": sku_id,
                        "warehouse_id": warehouse_id,
                        "quantity": 1
                    }]
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await
    .unwrap();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let left: i32 = sqlx::query_scalar(
        r#"
        SELECT available_quantity FROM stock
        WHERE sku_id = $1 AND warehouse_id = $2
        "#,
    )
    .bind(sku_id)
    .bind(warehouse_id)
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    let orders: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*) FROM orders
        WHERE customer_id = $1 AND idempotency_key = 'rollback-order'
        "#,
    )
    .bind(customer.user_id)
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    assert_eq!(left, 5);
    assert_eq!(orders, 0);
}

async fn seed_sku(
    pool: &sqlx::PgPool,
    starts_hours: i32,
    ends_hours: i32,
    available: i32,
) -> (uuid::Uuid, uuid::Uuid) {
    let warehouse_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO warehouses (name)
        VALUES ('order-checks')
        RETURNING id
        "#,
    )
    .fetch_one(pool)
    .await
    .unwrap();

    let sale_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO sales (title, starts_at, ends_at)
        VALUES ('order checks', now() + $1 * interval '1 hour', now() + $2 * interval '1 hour')
        RETURNING id
        "#,
    )
    .bind(starts_hours)
    .bind(ends_hours)
    .fetch_one(pool)
    .await
    .unwrap();

    let product_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO products (seller_id, sale_id, title, stock)
        VALUES (
            (SELECT id FROM users WHERE email = 'fixture-seller@example.test'),
            $1,
            'Iphone 18 Pro',
            $2
        )
        RETURNING id
        "#,
    )
    .bind(sale_id)
    .bind(available)
    .fetch_one(pool)
    .await
    .unwrap();

    let sku_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO sku (product_id, price)
        VALUES ($1, 1000)
        RETURNING id
        "#,
    )
    .bind(product_id)
    .fetch_one(pool)
    .await
    .unwrap();

    sqlx::query(
        r#"
        INSERT INTO stock (sku_id, warehouse_id, available_quantity)
        VALUES ($1, $2, $3)
        "#,
    )
    .bind(sku_id)
    .bind(warehouse_id)
    .bind(available)
    .execute(pool)
    .await
    .unwrap();

    (sku_id, warehouse_id)
}

fn order_request(
    idempotency_key: &str,
    sku_id: uuid::Uuid,
    warehouse_id: uuid::Uuid,
    quantity: i32,
    token: &str,
) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/orders")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(
            json!({
                "idempotency_key": idempotency_key,
                "items": [{
                    "sku_id": sku_id,
                    "warehouse_id": warehouse_id,
                    "quantity": quantity,
                }]
            })
            .to_string(),
        ))
        .unwrap()
}

async fn stock_of(pool: &sqlx::PgPool, sku_id: uuid::Uuid, warehouse_id: uuid::Uuid) -> i32 {
    sqlx::query_scalar(
        r#"
        SELECT available_quantity 
        FROM stock 
        WHERE sku_id = $1 AND warehouse_id = $2
        "#,
    )
    .bind(sku_id)
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[ignore]
#[tokio::test]
async fn order_rejects_non_positive_quantity() {
    let state = db_state().await;
    let customer = session(&state, "bad-quantity@example.com", "customer").await;
    let sku_id = uuid::Uuid::nil();
    let warehouse_id = uuid::Uuid::nil();

    for quantity in [0, -1] {
        let response = app(state.clone())
            .oneshot(order_request(
                "bad-quantity",
                sku_id,
                warehouse_id,
                quantity,
                &customer.token,
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(response).await, json!({ "error": "bad request" }));
    }
}

#[ignore]
#[tokio::test]
async fn order_rejects_missing_sku() {
    let state = db_state().await;
    clean(&state.pool).await;
    let customer = session(&state, "missing-sku@example.com", "customer").await;

    let response = app(state.clone())
        .oneshot(order_request(
            "missing-sku",
            uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000077").unwrap(),
            uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000078").unwrap(),
            1,
            &customer.token,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_body(response).await, json!({ "error": "not found" }));
}

#[ignore]
#[tokio::test]
async fn order_rejects_inactive_sale() {
    let state = db_state().await;
    clean(&state.pool).await;
    let customer = session(&state, "inactive-sale@example.com", "customer").await;
    let (sku_id, warehouse_id) = seed_sku(&state.pool, 1, 2, 5).await;

    let response = app(state.clone())
        .oneshot(order_request(
            "inactive-sale",
            sku_id,
            warehouse_id,
            1,
            &customer.token,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(response).await,
        json!({ "error": "sale is not active" })
    );
    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 5);
}

#[ignore]
#[tokio::test]
async fn order_rejects_insufficient_stock() {
    let state = db_state().await;
    clean(&state.pool).await;
    delete_orders_by_key(&state.pool, "not-enough").await;
    let customer = session(&state, "not-enough@example.com", "customer").await;
    let (sku_id, warehouse_id) = seed_sku(&state.pool, -1, 1, 1).await;
    let response = app(state.clone())
        .oneshot(order_request(
            "not-enough",
            sku_id,
            warehouse_id,
            2,
            &customer.token,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(response).await,
        json!({ "error": "not enough stock" })
    );
    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 1);

    let retry = app(state.clone())
        .oneshot(order_request(
            "not-enough",
            sku_id,
            warehouse_id,
            1,
            &customer.token,
        ))
        .await
        .unwrap();
    assert_eq!(retry.status(), StatusCode::CREATED);
    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 0);
}

#[ignore]
#[tokio::test]
async fn concurrent_orders_with_mixed_quantities_do_not_oversell() {
    let setup = db_state().await;
    clean(&setup.pool).await;
    delete_orders_by_key(&setup.pool, "mixed-%").await;
    let customer = session(&setup, "mixed-orders@example.com", "customer").await;

    let warehouse_id = uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000010").unwrap();
    sqlx::query(
        r#"
        INSERT INTO warehouses (id, name)
        VALUES ($1, 'main') 
        ON CONFLICT (id) DO NOTHING
        "#,
    )
    .bind(warehouse_id)
    .execute(&setup.pool)
    .await
    .unwrap();

    let sale_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO sales (title, starts_at, ends_at)
        VALUES ('mixed sale', now() - interval '1 hour', now() + interval '1 hour')
        RETURNING id
        "#,
    )
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    let product_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO products (seller_id, sale_id, title, stock)
         VALUES ((SELECT id FROM users WHERE email = 'fixture-seller@example.test'), $1, 'Наушники', 10)
         RETURNING id",
    )
    .bind(sale_id)
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    let sku_id: uuid::Uuid =
        sqlx::query_scalar("INSERT INTO sku (product_id, price) VALUES ($1, 1000) RETURNING id")
            .bind(product_id)
            .fetch_one(&setup.pool)
            .await
            .unwrap();

    sqlx::query("INSERT INTO stock (sku_id, warehouse_id, available_quantity) VALUES ($1, $2, 10)")
        .bind(sku_id)
        .bind(warehouse_id)
        .execute(&setup.pool)
        .await
        .unwrap();

    let url = std::env::var("TEST_DATABASE_URL").unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(20)
        .connect(&url)
        .await
        .unwrap();
    let state = AppState {
        pool: pool.clone(),
        jwt_secret: setup.jwt_secret.clone(),
    };

    let mut handlers = Vec::new();
    for buyer in 0_i32..20 {
        let state = state.clone();
        let token = customer.token.clone();
        let quantity = (buyer % 3) + 1;
        handlers.push(tokio::spawn(async move {
            let status = app(state)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/orders")
                        .header("content-type", "application/json")
                        .header("authorization", format!("Bearer {token}"))
                        .body(Body::from(
                            json!({
                                "idempotency_key": format!("mixed-{buyer}"),
                                "items": [{
                                    "sku_id": sku_id,
                                    "warehouse_id": warehouse_id,
                                    "quantity": quantity
                                }]
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap()
                .status();
            (status, quantity)
        }));
    }

    let mut created = 0;
    let mut sold = 0;
    let mut rejected = Vec::new();
    for handle in handlers {
        match handle.await.unwrap() {
            (StatusCode::CREATED, quantity) => {
                created += 1;
                sold += quantity;
            }
            (StatusCode::CONFLICT, quantity) => rejected.push(quantity),
            (status, _) => panic!("unexpected status {status}"),
        }
    }

    assert_eq!(created as usize + rejected.len(), 20);

    let left: i32 = sqlx::query_scalar(
        "SELECT available_quantity FROM stock WHERE sku_id = $1 AND warehouse_id = $2",
    )
    .bind(sku_id)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let orders: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM orders WHERE idempotency_key LIKE 'mixed-%'")
            .fetch_one(&pool)
            .await
            .unwrap();

    let sold_in_db: i64 = sqlx::query_scalar(
        r#"
        SELECT COALESCE(SUM(quantity), 0)
        FROM order_items
        WHERE order_id IN (SELECT id FROM orders WHERE idempotency_key LIKE 'mixed-%')
        "#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(sold + left, 10);
    assert_eq!(orders, i64::from(created));
    assert_eq!(sold_in_db, i64::from(sold));
    assert!(rejected.iter().all(|quantity| *quantity > left));
}

#[ignore]
#[tokio::test]
async fn same_idempotency_key_replays_order_and_rejects_other_items() {
    let state = db_state().await;
    clean(&state.pool).await;
    delete_orders_by_key(&state.pool, "same-key").await;
    let customer = session(&state, "same-key@example.com", "customer").await;

    let (sku_id, warehouse_id) = seed_sku(&state.pool, -1, 1, 5).await;

    let first = app(state.clone())
        .oneshot(order_request(
            "same-key",
            sku_id,
            warehouse_id,
            1,
            &customer.token,
        ))
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::CREATED);
    let created = json_body(first).await;

    let replay = app(state.clone())
        .oneshot(order_request(
            "same-key",
            sku_id,
            warehouse_id,
            1,
            &customer.token,
        ))
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(json_body(replay).await, created);
    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 4);

    let other = app(state.clone())
        .oneshot(order_request(
            "same-key",
            sku_id,
            warehouse_id,
            2,
            &customer.token,
        ))
        .await
        .unwrap();
    assert_eq!(other.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(other).await,
        json!({ "error": "idempotency key reused" })
    );
    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 4);
}

#[ignore]
#[tokio::test]
async fn concurrent_retries_of_the_same_key_create_one_order() {
    let setup = db_state().await;
    clean(&setup.pool).await;
    delete_orders_by_key(&setup.pool, "same-key-race").await;
    let customer = session(&setup, "same-key-race@example.com", "customer").await;

    let (sku_id, warehouse_id) = seed_sku(&setup.pool, -1, 1, 1).await;
    let url = std::env::var("TEST_DATABASE_URL").unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&url)
        .await
        .unwrap();

    let state = AppState {
        pool: pool.clone(),
        jwt_secret: setup.jwt_secret.clone(),
    };

    let mut handles = Vec::new();
    for _ in 0..8 {
        let state = state.clone();
        let request = order_request("same-key-race", sku_id, warehouse_id, 1, &customer.token);

        handles.push(tokio::spawn(async move {
            let response = app(state).oneshot(request).await.unwrap();
            (response.status(), json_body(response).await)
        }));
    }

    let mut created = 0;
    let mut created_body = None;
    let mut replays = Vec::new();

    for handle in handles {
        let (status, body) = handle.await.unwrap();

        match status {
            StatusCode::CREATED => {
                created += 1;
                created_body = Some(body);
            }
            StatusCode::OK => replays.push(body),
            status => panic!("unexpected status {status}: {body}"),
        }
    }

    let created_body = created_body.unwrap();
    assert_eq!(created, 1);
    assert_eq!(replays.len(), 7);
    assert!(replays.iter().all(|body| body == &created_body));
    assert_eq!(stock_of(&pool, sku_id, warehouse_id).await, 0);

    let orders: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*) 
        FROM orders
        WHERE idempotency_key = 'same-key-race'
        "#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(orders, 1);
}

#[ignore]
#[tokio::test]
async fn order_customer_comes_from_the_token() {
    let state = db_state().await;
    clean(&state.pool).await;

    let customer = session(&state, "token-buyer@example.com", "customer").await;
    let seller = session(&state, "token-seller@example.com", "seller").await;
    let (sku_id, warehouse_id) = seed_sku(&state.pool, -1, 1, 5).await;

    let missing = app(state.clone())
        .oneshot(order_request("no-token", sku_id, warehouse_id, 1, ""))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);

    let forbidden = app(state.clone())
        .oneshot(order_request(
            "seller-order",
            sku_id,
            warehouse_id,
            1,
            &seller.token,
        ))
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    let created = app(state.clone())
        .oneshot(order_request(
            "token-order",
            sku_id,
            warehouse_id,
            1,
            &customer.token,
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);

    let customer_id: uuid::Uuid =
        sqlx::query_scalar("SELECT customer_id FROM orders WHERE idempotency_key = 'token-order'")
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(customer_id, customer.user_id);
}

#[ignore]
#[tokio::test]
async fn duplicate_email_is_conflict() {
    let state = db_state().await;
    let _ = session(&state, "same@example.com", "customer").await;

    let response = app(state)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/register")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "username": "other",
                        "email": "same@example.com",
                        "password": "password123",
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(response).await,
        json!({ "error": "email already registered" })
    );
}

#[ignore]
#[tokio::test]
async fn login_rejects_wrong_password() {
    let state = db_state().await;
    let _customer = session(&state, "wrong-password@example.com", "customer").await;

    let response = app(state)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "email": "wrong-password@example.com",
                        "password": "incorrect-password",
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(response).await, json!({"error": "unauthorized"}));
}

#[ignore]
#[tokio::test]
async fn order_customer_id_cannot_be_overridden_by_request() {
    let state = db_state().await;

    let customer = session(&state, "identity-buyer@example.com", "customer").await;

    let other_customer = session(&state, "identity-other@example.com", "customer").await;

    let (sku_id, warehouse_id) = seed_sku(&state.pool, -1, 1, 5).await;

    let response = app(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/orders")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", customer.token))
                .body(Body::from(
                    json!({
                        "customer_id": other_customer.user_id,
                        "idempotency_key": "identity-from-token",
                        "items": [{
                            "sku_id": sku_id,
                            "warehouse_id": warehouse_id,
                            "quantity": 1
                        }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);

    let body = json_body(response).await;
    let order_id: Uuid = body["id"].as_str().unwrap().parse().unwrap();

    let saved_customer_id: Uuid =
        sqlx::query_scalar("SELECT customer_id FROM orders WHERE id = $1")
            .bind(order_id)
            .fetch_one(&state.pool)
            .await
            .unwrap();

    assert_eq!(saved_customer_id, customer.user_id);
}

fn auth_post(uri: &str, token: Option<&str>, body: serde_json::Value) -> Request<Body> {
    let mut request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json");

    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }

    request.body(Body::from(body.to_string())).unwrap()
}

fn auth_token(secret: &str, exp: i64) -> String {
    jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &json!({
            "sub": Uuid::nil(),
            "role": "admin",
            "exp": exp,
        }),
        &jsonwebtoken::EncodingKey::from_secret(secret.as_bytes()),
    )
    .unwrap()
}

async fn auth_sale(pool: &sqlx::PgPool) -> Uuid {
    sqlx::query_scalar(
        r#"
        INSERT INTO sales (title, starts_at, ends_at)
        VALUES (
            'auth checks',
            now() - interval '1 hour',
            now() + interval '1 hour'
        )
        RETURNING id
        "#,
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn auth_counts(pool: &sqlx::PgPool) -> (i64, i64, i64) {
    sqlx::query_as(
        r#"
        SELECT  (SELECT COUNT(*) FROM sales),
                (SELECT COUNT(*) FROM products),
                (SELECT COUNT(*) FROM orders)
        "#,
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

#[ignore]
#[tokio::test]
async fn protected_endpoints_follow_access_table() {
    let state = db_state().await;
    clean(&state.pool).await;

    let customer = session(&state, "matrix-customer@example.test", "customer").await;
    let seller = session(&state, "matrix-seller@example.test", "seller").await;
    let admin = session(&state, "matrix-admin@example.test", "admin").await;

    let sale_id = auth_sale(&state.pool).await;
    let (sku_id, warehouse_id) = seed_sku(&state.pool, -1, 1, 5).await;

    let before = auth_counts(&state.pool).await;
    let now = chrono::Utc::now();

    let routes = [
        (
            "/sales".to_string(),
            json!({
                "title": "Protected sale",
                "starts_at": now,
                "ends_at": now + chrono::Duration::hours(1)
            }),
            [
                StatusCode::FORBIDDEN,
                StatusCode::FORBIDDEN,
                StatusCode::CREATED,
            ],
        ),
        (
            format!("/sales/{sale_id}/products"),
            json!({
                "title": "Protected product",
                "stock": 5,
                "seller_id": seller.user_id
            }),
            [
                StatusCode::FORBIDDEN,
                StatusCode::CREATED,
                StatusCode::CREATED,
            ],
        ),
        (
            "/orders".to_string(),
            json!({
                "idempotency_key": "access-matrix",
                "items": [{
                    "sku_id": sku_id,
                    "warehouse_id": warehouse_id,
                    "quantity": 1
                }]
            }),
            [
                StatusCode::CREATED,
                StatusCode::FORBIDDEN,
                StatusCode::FORBIDDEN,
            ],
        ),
    ];

    let invalid_tokens = [
        None,
        Some(String::new()),
        Some("not-a-jwt".to_string()),
        Some(auth_token(
            "different-secret-at-least-32-bytes",
            now.timestamp() + 3600,
        )),
        Some(auth_token(&state.jwt_secret, now.timestamp() - 120)),
    ];

    for (uri, body, expected) in routes {
        for token in &invalid_tokens {
            let response = app(state.clone())
                .oneshot(auth_post(&uri, token.as_deref(), body.clone()))
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");

            assert_eq!(json_body(response).await, json!({"error": "unauthorized"}));
        }

        for (user, status) in [&customer, &seller, &admin].into_iter().zip(expected) {
            let response = app(state.clone())
                .oneshot(auth_post(&uri, Some(&user.token), body.clone()))
                .await
                .unwrap();

            assert_eq!(response.status(), status, "{uri}");
        }
    }

    let after = auth_counts(&state.pool).await;

    assert_eq!(after, (before.0 + 1, before.1 + 2, before.2 + 1));

    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 4);
}

#[ignore]
#[tokio::test]
async fn product_owner_follows_authenticated_role() {
    let state = db_state().await;
    clean(&state.pool).await;

    let seller = session(&state, "owner-seller@example.test", "seller").await;
    let other = session(&state, "owner-other@example.test", "seller").await;
    let customer = session(&state, "owner-customer@example.test", "customer").await;
    let admin = session(&state, "owner-admin@example.test", "admin").await;

    let sale_id = auth_sale(&state.pool).await;

    let cases = [
        (
            &seller.token,
            None,
            StatusCode::CREATED,
            Some(seller.user_id),
        ),
        (
            &seller.token,
            Some(seller.user_id),
            StatusCode::CREATED,
            Some(seller.user_id),
        ),
        (
            &seller.token,
            Some(other.user_id),
            StatusCode::FORBIDDEN,
            None,
        ),
        (&admin.token, None, StatusCode::BAD_REQUEST, None),
        (
            &admin.token,
            Some(customer.user_id),
            StatusCode::BAD_REQUEST,
            None,
        ),
        (
            &admin.token,
            Some(Uuid::nil()),
            StatusCode::BAD_REQUEST,
            None,
        ),
        (
            &admin.token,
            Some(other.user_id),
            StatusCode::CREATED,
            Some(other.user_id),
        ),
    ];

    for (token, requested_owner, status, expected_owner) in cases {
        let mut body = json!({
            "title": "Owner check",
            "stock": 1
        });

        if let Some(id) = requested_owner {
            body["seller_id"] = json!(id);
        }

        let response = app(state.clone())
            .oneshot(auth_post(
                &format!("/sales/{sale_id}/products"),
                Some(token),
                body,
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), status);

        if let Some(expected_owner) = expected_owner {
            let body = json_body(response).await;

            assert_eq!(body["seller_id"], json!(expected_owner));

            let id: Uuid = body["id"].as_str().unwrap().parse().unwrap();

            let saved_owner: Uuid =
                sqlx::query_scalar("SELECT seller_id FROM products WHERE id = $1")
                    .bind(id)
                    .fetch_one(&state.pool)
                    .await
                    .unwrap();

            assert_eq!(saved_owner, expected_owner);
        }
    }

    assert_eq!(count_products(&state.pool).await, 3);
}

#[ignore]
#[tokio::test]
async fn idempotency_keys_are_isolated_between_customers() {
    let state = db_state().await;
    clean(&state.pool).await;

    let first = session(&state, "isolated-first@example.test", "customer").await;
    let second = session(&state, "isolated-second@example.test", "customer").await;

    let (sku_id, warehouse_id) = seed_sku(&state.pool, -1, 1, 3).await;

    let mut ids = Vec::new();

    for user in [&first, &second] {
        let response = app(state.clone())
            .oneshot(order_request(
                "shared-customer-key",
                sku_id,
                warehouse_id,
                1,
                &user.token,
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::CREATED);

        let body = json_body(response).await;
        let id: Uuid = body["id"].as_str().unwrap().parse().unwrap();

        ids.push(id);

        let owner: Uuid = sqlx::query_scalar("SELECT customer_id FROM orders WHERE id = $1")
            .bind(id)
            .fetch_one(&state.pool)
            .await
            .unwrap();

        assert_eq!(owner, user.user_id);
    }

    assert_ne!(ids[0], ids[1]);

    for (user, id) in [&first, &second].into_iter().zip(ids) {
        let response = app(state.clone())
            .oneshot(order_request(
                "shared-customer-key",
                sku_id,
                warehouse_id,
                1,
                &user.token,
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        assert_eq!(json_body(response).await["id"], json!(id));
    }

    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 1);
}

#[ignore]
#[tokio::test]
async fn order_replay_is_user_scoped_and_requires_auth() {
    let state = db_state().await;
    clean(&state.pool).await;

    let customer = session(&state, "stable-user@example.test", "customer").await;

    let (sku_id, warehouse_id) = seed_sku(&state.pool, -1, 1, 2).await;

    let key = "same-user-new-token";
    let body = json!({
        "idempotency_key": key,
        "items": [{
            "sku_id": sku_id,
            "warehouse_id": warehouse_id,
            "quantity": 1
        }]
    });

    let created = app(state.clone())
        .oneshot(auth_post("/orders", Some(&customer.token), body.clone()))
        .await
        .unwrap();

    assert_eq!(created.status(), StatusCode::CREATED);
    let created_body = json_body(created).await;

    let mut local_attempt = body.clone();
    local_attempt["customer_id"] = json!(customer.user_id);

    let anonymous = app(state.clone())
        .oneshot(auth_post("/orders", None, local_attempt))
        .await
        .unwrap();

    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    let replacement_token = jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &json!({
            "sub": customer.user_id.to_string(),
            "role": "customer",
            "exp": chrono::Utc::now().timestamp() + 1800
        }),
        &jsonwebtoken::EncodingKey::from_secret(state.jwt_secret.as_bytes()),
    )
    .unwrap();

    assert_ne!(replacement_token, customer.token);

    let replayed = app(state.clone())
        .oneshot(auth_post("/orders", Some(&replacement_token), body))
        .await
        .unwrap();

    assert_eq!(replayed.status(), StatusCode::OK);
    assert_eq!(json_body(replayed).await, created_body);

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM orders
         WHERE customer_id = $1 AND idempotency_key = $2",
    )
    .bind(customer.user_id)
    .bind(key)
    .fetch_one(&state.pool)
    .await
    .unwrap();

    assert_eq!(count, 1);
    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 1);
}

fn mutation_request(
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: serde_json::Value,
) -> Request<Body> {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");

    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }

    request.body(Body::from(body.to_string())).unwrap()
}

async fn owned_resources(state: &AppState, owner: Uuid, quantity: i32) -> (Uuid, Uuid, Uuid) {
    let (sku, warehouse) = seed_sku(&state.pool, -1, 1, quantity).await;

    let product: Uuid = sqlx::query_scalar("SELECT product_id FROM sku WHERE id = $1")
        .bind(sku)
        .fetch_one(&state.pool)
        .await
        .unwrap();

    sqlx::query("UPDATE products SET seller_id = $1 WHERE id = $2")
        .bind(owner)
        .bind(product)
        .execute(&state.pool)
        .await
        .unwrap();

    (product, sku, warehouse)
}

async fn resource_snapshot(
    state: &AppState,
    sku: Uuid,
    warehouse: Uuid,
) -> (String, rust_decimal::Decimal, i32, Uuid) {
    sqlx::query_as(
        "SELECT
             p.title,
             s.price,
             st.available_quantity,
             p.seller_id
         FROM sku s
         JOIN products p ON p.id = s.product_id
         JOIN stock st ON st.sku_id = s.id
         WHERE s.id = $1
           AND st.warehouse_id = $2",
    )
    .bind(sku)
    .bind(warehouse)
    .fetch_one(&state.pool)
    .await
    .unwrap()
}

#[ignore]
#[tokio::test]
async fn resource_changes_respect_owner_and_role() {
    let state = db_state().await;
    clean(&state.pool).await;

    let a = session(&state, "access-a@example.test", "seller").await;
    let b = session(&state, "access-b@example.test", "seller").await;
    let customer = session(&state, "access-customer@example.test", "customer").await;
    let admin = session(&state, "access-admin@example.test", "admin").await;

    let (product, sku, warehouse) = owned_resources(&state, b.user_id, 5).await;

    let product_uri = format!("/products/{product}");
    let sku_uri = format!("/sku/{sku}");
    let stock_uri = format!("/sku/{sku}/stock/{warehouse}/adjustments");

    let expired = auth_token(&state.jwt_secret, chrono::Utc::now().timestamp() - 120);
    let forged = auth_token(
        "another-secret-at-least-32-characters",
        chrono::Utc::now().timestamp() + 3600,
    );

    for (method, uri, body) in [
        ("PATCH", product_uri.as_str(), json!({"title": "Changed"})),
        ("PATCH", sku_uri.as_str(), json!({"price": "250"})),
        ("POST", stock_uri.as_str(), json!({"delta": 2})),
    ] {
        for (token, expected) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some("invalid"), StatusCode::UNAUTHORIZED),
            (Some(expired.as_str()), StatusCode::UNAUTHORIZED),
            (Some(forged.as_str()), StatusCode::UNAUTHORIZED),
            (Some(customer.token.as_str()), StatusCode::FORBIDDEN),
            (Some(a.token.as_str()), StatusCode::FORBIDDEN),
            (Some(b.token.as_str()), StatusCode::NO_CONTENT),
            (Some(admin.token.as_str()), StatusCode::NO_CONTENT),
        ] {
            let before = resource_snapshot(&state, sku, warehouse).await;

            let response = app(state.clone())
                .oneshot(mutation_request(method, uri, token, body.clone()))
                .await
                .unwrap();

            assert_eq!(response.status(), expected, "{method} {uri}");

            if !expected.is_success() {
                assert_eq!(resource_snapshot(&state, sku, warehouse).await, before);
            }
        }
    }

    assert_eq!(
        resource_snapshot(&state, sku, warehouse).await,
        (
            "Changed".to_string(),
            rust_decimal::Decimal::from(250),
            9,
            b.user_id
        ),
    );

    let missing_product = format!("/products/{}", Uuid::nil());
    let missing_sku = format!("/sku/{}", Uuid::nil());
    let missing_stock = format!("/sku/{sku}/stock/{}/adjustments", Uuid::nil());

    let invalid_cases = [
        (
            "PATCH",
            product_uri.as_str(),
            json!({"title": " "}),
            StatusCode::BAD_REQUEST,
        ),
        (
            "PATCH",
            product_uri.as_str(),
            json!({
                "title": "Hacked",
                "seller_id": a.user_id
            }),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            "PATCH",
            sku_uri.as_str(),
            json!({"price": "-1"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            "PATCH",
            sku_uri.as_str(),
            json!({"price": "1", "product_id": product}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            "POST",
            stock_uri.as_str(),
            json!({"delta": 0}),
            StatusCode::BAD_REQUEST,
        ),
        (
            "POST",
            stock_uri.as_str(),
            json!({"delta": -10}),
            StatusCode::CONFLICT,
        ),
        (
            "POST",
            stock_uri.as_str(),
            json!({"delta": i32::MAX}),
            StatusCode::BAD_REQUEST,
        ),
        (
            "PATCH",
            missing_product.as_str(),
            json!({"title": "Missing"}),
            StatusCode::NOT_FOUND,
        ),
        (
            "PATCH",
            missing_sku.as_str(),
            json!({"price": "1"}),
            StatusCode::NOT_FOUND,
        ),
        (
            "POST",
            missing_stock.as_str(),
            json!({"delta": 1}),
            StatusCode::NOT_FOUND,
        ),
    ];

    for (method, uri, body, expected) in invalid_cases {
        let before = resource_snapshot(&state, sku, warehouse).await;

        let response = app(state.clone())
            .oneshot(mutation_request(method, uri, Some(&b.token), body))
            .await
            .unwrap();

        assert_eq!(response.status(), expected, "{method} {uri}");

        assert_eq!(resource_snapshot(&state, sku, warehouse).await, before);
    }

    let response = app(state.clone())
        .oneshot(mutation_request(
            "POST",
            &stock_uri,
            Some(&b.token),
            json!({"delta": -9}),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(stock_of(&state.pool, sku, warehouse).await, 0);
}

#[ignore]
#[tokio::test]
async fn purchases_and_stock_adjustments_preserve_balance() {
    let state = db_state().await;
    clean(&state.pool).await;

    let seller = session(&state, "balance-seller@example.test", "seller").await;
    let buyer = session(&state, "balance-buyer@example.test", "customer").await;

    let (_, sku, warehouse) = owned_resources(&state, seller.user_id, 1).await;

    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();

    let state = AppState {
        pool,
        jwt_secret: state.jwt_secret,
    };

    let mut adjustments = Vec::new();
    let mut orders = Vec::new();

    for n in 0..10 {
        let cloned = state.clone();
        let token = seller.token.clone();

        adjustments.push(tokio::spawn(async move {
            let response = app(cloned)
                .oneshot(mutation_request(
                    "POST",
                    &format!("/sku/{sku}/stock/{warehouse}/adjustments"),
                    Some(&token),
                    json!({"delta": 1}),
                ))
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::NO_CONTENT);
        }));

        let cloned = state.clone();
        let token = buyer.token.clone();

        orders.push(tokio::spawn(async move {
            let response = app(cloned)
                .oneshot(order_request(
                    &format!("balance-{n}"),
                    sku,
                    warehouse,
                    1,
                    &token,
                ))
                .await
                .unwrap();

            (response.status(), json_body(response).await)
        }));
    }

    for handle in adjustments {
        handle.await.unwrap();
    }

    let mut purchased = 0;

    for handle in orders {
        let (status, body) = handle.await.unwrap();

        match status {
            StatusCode::CREATED => purchased += 1,
            StatusCode::CONFLICT => {
                assert_eq!(body, json!({"error": "not enough stock"}));
            }
            _ => panic!("unexpected status {status}: {body}"),
        }
    }

    assert_eq!(stock_of(&state.pool, sku, warehouse).await, 11 - purchased);

    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM orders WHERE customer_id = $1")
        .bind(buyer.user_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();

    assert_eq!(count, i64::from(purchased));
}

fn orders_read_request(uri: &str, token: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().method("GET").uri(uri);

    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }

    request.body(Body::empty()).unwrap()
}

#[ignore]
#[tokio::test]
async fn orders_read_detail_is_scoped_to_customer() {
    let state = db_state().await;

    let owner = session(&state, "read-owner@example.test", "customer").await;
    let other = session(&state, "read-other@example.test", "customer").await;

    let (sku_id, warehouse_id) = seed_sku(&state.pool, -1, 1, 5).await;

    let response = app(state.clone())
        .oneshot(order_request(
            "read-detail",
            sku_id,
            warehouse_id,
            1,
            &owner.token,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);

    let created = json_body(response).await;
    let order_id: Uuid = created["id"].as_str().unwrap().parse().unwrap();
    let uri = format!("/orders/{order_id}");

    sqlx::query("UPDATE sku SET price = 2000 WHERE id = $1")
        .bind(sku_id)
        .execute(&state.pool)
        .await
        .unwrap();

    let response = app(state.clone())
        .oneshot(orders_read_request(&uri, Some(&owner.token)))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await, created);

    let missing_uri = format!("/orders/{}", Uuid::nil());

    for (uri, token) in [
        (uri.as_str(), other.token.as_str()),
        (missing_uri.as_str(), owner.token.as_str()),
    ] {
        let response = app(state.clone())
            .oneshot(orders_read_request(uri, Some(token)))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(json_body(response).await, json!({"error": "not found"}));
    }

    let response = app(state)
        .oneshot(orders_read_request(
            "/orders/not-a-uuid",
            Some(&owner.token),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[ignore]
#[tokio::test]
async fn orders_read_requires_customer_role() {
    let state = db_state().await;

    let seller = session(&state, "read-seller@example.test", "seller").await;
    let admin = session(&state, "read-admin@example.test", "admin").await;

    let expired = auth_token(&state.jwt_secret, chrono::Utc::now().timestamp() - 120);

    let forged = auth_token(
        "another-secret-at-least-32-characters",
        chrono::Utc::now().timestamp() + 3600,
    );

    let cases = [
        (None, StatusCode::UNAUTHORIZED),
        (Some("invalid"), StatusCode::UNAUTHORIZED),
        (Some(expired.as_str()), StatusCode::UNAUTHORIZED),
        (Some(forged.as_str()), StatusCode::UNAUTHORIZED),
        (Some(seller.token.as_str()), StatusCode::FORBIDDEN),
        (Some(admin.token.as_str()), StatusCode::FORBIDDEN),
    ];

    for uri in ["/orders", "/orders/00000000-0000-0000-0000-000000000000"] {
        for &(token, expected) in &cases {
            let response = app(state.clone())
                .oneshot(orders_read_request(uri, token))
                .await
                .unwrap();

            assert_eq!(response.status(), expected, "{uri}");

            let error = if expected == StatusCode::UNAUTHORIZED {
                "unauthorized"
            } else {
                "forbidden"
            };

            assert_eq!(json_body(response).await, json!({"error": error}));
        }
    }
}

#[ignore]
#[tokio::test]
async fn orders_read_list_is_scoped_sorted_and_limited() {
    let state = db_state().await;

    let owner = session(&state, "read-list-owner@example.test", "customer").await;
    let other = session(&state, "read-list-other@example.test", "customer").await;

    let response = app(state.clone())
        .oneshot(orders_read_request("/orders", Some(&owner.token)))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await, json!({"items": []}));

    let mut expected = Vec::new();

    for n in 1_u128..=106 {
        let id = Uuid::from_u128(10_000 + n);

        sqlx::query(
            r#"
            INSERT INTO orders (
                id, customer_id, idempotency_key,
                request_hash, total_price, created_at
            )
            VALUES (
                $1, $2, $3, 'fixture', 1000,
                CASE WHEN $4
                    THEN TIMESTAMPTZ '2026-01-01 00:00:00+00'
                    ELSE TIMESTAMPTZ '2026-01-02 00:00:00+00'
                END
            )
            "#,
        )
        .bind(id)
        .bind(owner.user_id)
        .bind(format!("read-list-{n}"))
        .bind(n == 106)
        .execute(&state.pool)
        .await
        .unwrap();

        if n <= 105 {
            expected.push(id);
        }
    }

    expected.reverse();

    sqlx::query(
        r#"
        INSERT INTO orders (
            customer_id, idempotency_key,
            request_hash, total_price, created_at
        )
        VALUES (
            $1, 'foreign-order', 'fixture', 9999,
            TIMESTAMPTZ '2026-01-03 00:00:00+00'
        )
        "#,
    )
    .bind(other.user_id)
    .execute(&state.pool)
    .await
    .unwrap();

    for (uri, count) in [
        ("/orders", 50),
        ("/orders?limit=1", 1),
        ("/orders?limit=2", 2),
        ("/orders?limit=100", 100),
        ("/orders?limit=999", 100),
    ] {
        let response = app(state.clone())
            .oneshot(orders_read_request(uri, Some(&owner.token)))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK, "{uri}");

        let body = json_body(response).await;
        let items = body["items"].as_array().unwrap();

        let ids: Vec<Uuid> = items
            .iter()
            .map(|item| item["id"].as_str().unwrap().parse().unwrap())
            .collect();

        assert_eq!(ids.as_slice(), &expected[..count], "{uri}");
    }

    for uri in [
        "/orders?limit=0",
        "/orders?limit=-1",
        "/orders?limit=abc",
        "/orders?limit=",
        "/orders?limit=9223372036854775808",
    ] {
        let response = app(state.clone())
            .oneshot(orders_read_request(uri, Some(&owner.token)))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri}");
    }
}

#[ignore]
#[tokio::test]
async fn order_history_preserves_purchase_snapshot() {
    let state = db_state().await;

    let customer = session(&state, "history-snapshot@example.test", "customer").await;

    let (sku_id, warehouse_id) = seed_sku(&state.pool, -1, 1, 2).await;
    let key = "history-snapshot";

    let response = app(state.clone())
        .oneshot(order_request(key, sku_id, warehouse_id, 2, &customer.token))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);

    let created = json_body(response).await;
    let order_id: Uuid = created["id"].as_str().unwrap().parse().unwrap();

    assert_eq!(created["total_price"], json!("2000"));
    assert_eq!(
        created["items"],
        json!([{
            "sku_id": sku_id,
            "warehouse_id": warehouse_id,
            "quantity": 2,
            "unit_price": "1000",
            "title": "Iphone 18 Pro"
        }])
    );

    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 0);

    for query in [
        r#"
        UPDATE sku
        SET price = 9000
        WHERE id = $1
        "#,
        r#"
        UPDATE products
        SET title = 'New catalog title'
        WHERE id = (
            SELECT product_id
            FROM sku
            WHERE id = $1
        )
        "#,
        r#"
        UPDATE sales
        SET starts_at = now() - interval '2 hours',
            ends_at = now() - interval '1 hour'
        WHERE id = (
            SELECT products.sale_id
            FROM sku
            JOIN products ON products.id = sku.product_id
            WHERE sku.id = $1
        )
        "#,
    ] {
        let result = sqlx::query(query)
            .bind(sku_id)
            .execute(&state.pool)
            .await
            .unwrap();

        assert_eq!(result.rows_affected(), 1);
    }

    let response = app(state.clone())
        .oneshot(orders_read_request(
            &format!("/orders/{order_id}"),
            Some(&customer.token),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await, created);

    let response = app(state.clone())
        .oneshot(order_request(key, sku_id, warehouse_id, 2, &customer.token))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await, created);

    let response = app(state.clone())
        .oneshot(orders_read_request(
            "/orders?limit=1",
            Some(&customer.token),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_body(response).await,
        json!({
            "items": [{
                "id": order_id,
                "total_price": created["total_price"],
                "created_at": created["created_at"]
            }]
        })
    );

    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 0);

    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM orders WHERE customer_id = $1")
        .bind(customer.user_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();

    assert_eq!(count, 1);
}
