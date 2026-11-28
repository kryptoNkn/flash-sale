mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

use backend::{AppState, app};
use common::{clean, db_state, json_body};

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
    let url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL isn't set");
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_lazy(&url)
        .expect("lazy pool");
    AppState {
        pool,
        customer_id: uuid::Uuid::nil(),
    }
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
    let response = app(lazy_state())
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
    clean(&state.pool).await;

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
    clean(&state.pool).await;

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
    clean(&state.pool).await;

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
    clean(&state.pool).await;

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
    clean(&state.pool).await;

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
    clean(&state.pool).await;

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

        sqlx::query("INSERT INTO products (sale_id, title, stock) VALUES ($1, $2, 1)")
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

    sqlx::query("INSERT INTO products (sale_id, title, stock) VALUES ($1, $2, 0)")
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

    sqlx::query("INSERT INTO products (sale_id, title, stock, created_at) VALUES ($1, $2, 1, $3)")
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

    sqlx::query("INSERT INTO products (sale_id, title, stock, created_at) VALUES ($1, $2, 1, $3)")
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
    sqlx::query(
        "DELETE FROM order_items WHERE order_id IN (SELECT id FROM orders WHERE idempotency_key LIKE 'buyer-%')",
    )
    .execute(&setup.pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM orders WHERE idempotency_key LIKE 'buyer-%'")
        .execute(&setup.pool)
        .await
        .unwrap();

    let customer_id = setup.customer_id;
    sqlx::query(
        r#"
        INSERT INTO users (id, username, email, role, hash_password)
        VALUES ($1, 'local-customer', 'local-customer@example.com', 'customer', 'dev-only')
        ON CONFLICT (id) DO NOTHING
        "#,
    )
    .bind(customer_id)
    .execute(&setup.pool)
    .await
    .unwrap();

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
        "INSERT INTO products (sale_id, title, stock) VALUES ($1, 'Наушники', 1) RETURNING id",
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
        customer_id,
    };

    let mut handles = Vec::new();
    for buyer in 0..20 {
        let state = state.clone();
        handles.push(tokio::spawn(async move {
            app(state)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/orders")
                        .header("content-type", "application/json")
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

    sqlx::query(
        r#"
        DELETE FROM order_items 
        WHERE order_id IN (SELECT id FROM orders WHERE idempotency_key LIKE 'instance-%')
        "#
    )
    .execute(&setup.pool)
    .await
    .unwrap();

    sqlx::query(
        r#"
        DELETE FROM orders WHERE idempotency_key LIKE 'instance-%'
        "#
    )
    .execute(&setup.pool)
    .await
    .unwrap();

    let customer_id = setup.customer_id;
    sqlx::query(
        r#"
        INSERT INTO users (id, username, email, role, hash_password)
        VALUES ($1, 'local-customer', 'local-customer@example.com', 'customer', 'dev-only')
        ON CONFLICT (id) DO NOTHING
        "#
    )
    .bind(customer_id)
    .execute(&setup.pool)
    .await
    .unwrap();

    let warehouse_id = uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000010").unwrap();
    sqlx::query(
        r#"
        INSERT INTO warehouses(id, name)
        VALUES ($1, 'main')
        ON CONFLICT (id) DO NOTHING
        "#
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
        "#
    )
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    let product_id: uuid::Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO products (sale_id, title, stock)
        VALUES ($1, 'Iphone 16 Pro', 1)
        RETURNING id
        "#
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
        "#
    )
    .bind(product_id)
    .fetch_one(&setup.pool)
    .await
    .unwrap();

    sqlx::query(
        r#"
        INSERT INTO stock (sku_id, warehouse_id, available_quantity)
        VALUES ($1, $2, 1)
        "#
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
            customer_id,
        });
    }

    let mut handles = Vec::new();
    for (instance, state) in instances.into_iter().enumerate() {
        for buyer in 0..10 {
            let state = state.clone();
            handles.push(tokio::spawn(async move {
                app(state)
                    .oneshot(
                        Request::builder()
                        .method("POST")
                        .uri("/orders")
                        .header("content-type", "application/json")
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

    assert_eq!((created, conflict), (1,19));

    let left: i32 = sqlx::query_scalar(
        r#"
        SELECT available_quantity
        FROM stock
        WHERE sku_id = $1 AND warehouse_id = $2
        "#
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
        "#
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

    let customer_id = uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000099").unwrap();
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
        INSERT INTO products (sale_id, title, stock)
        VALUES ($1, 'Iphone 18', 5)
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

    let response = app(AppState {
        pool: setup.pool.clone(),
        customer_id,
    })
    .oneshot(
        Request::builder()
            .method("POST")
            .uri("/orders")
            .header("content-type", "application/json")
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
    .bind(customer_id)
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
        INSERT INTO products (sale_id, title, stock)
        VALUES ($1, 'Iphone 18 Pro', $2)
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
) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/orders")
        .header("content-type", "application/json")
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
    let sku_id = uuid::Uuid::nil();
    let warehouse_id = uuid::Uuid::nil();

    for quantity in [0, -1] {
        let response = app(state.clone())
            .oneshot(order_request(
                "bad-quantity",
                sku_id,
                warehouse_id,
                quantity,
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

    let response = app(state.clone())
        .oneshot(order_request(
            "missing-sku",
            uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000077").unwrap(),
            uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000078").unwrap(),
            1,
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
    let (sku_id, warehouse_id) = seed_sku(&state.pool, 1, 2, 5).await;

    let response = app(state.clone())
        .oneshot(order_request("inactive-sale", sku_id, warehouse_id, 1))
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
    let (sku_id, warehouse_id) = seed_sku(&state.pool, -1, 1, 1).await;
    let response = app(state.clone())
        .oneshot(order_request("not-enough", sku_id, warehouse_id, 2))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(response).await,
        json!({ "error": "not enough stock" })
    );
    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 1);

    let retry = app(state.clone())
        .oneshot(order_request("not-enough", sku_id, warehouse_id, 1))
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

    sqlx::query(
        r#"
        DELETE FROM order_items
        WHERE order_id IN (
            SELECT id
            FROM orders
            WHERE idempotency_key LIKE 'mixed-%'
        )
        "#
    )
    .execute(&setup.pool)
    .await
    .unwrap();

    sqlx::query(
        r#"
        DELETE FROM orders
        WHERE idempotency_key LIKE 'mixed-%'
        "#
    )
    .execute(&setup.pool)
    .await
    .unwrap();

    let customer_id = setup.customer_id;
    sqlx::query(
        r#"
        INSERT INTO users(id, username, email, role, hash_password)
        VALUES ($1, 'local-customer', 'local-customer@example.com', 'customer', 'dev-only')
        ON CONFLICT (id) DO NOTHING
        "#
    )
    .bind(customer_id)
    .execute(&setup.pool)
    .await
    .unwrap();

    let warehouse_id = uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000010").unwrap();
    sqlx::query(
        r#"
        INSERT INTO warehouses (id, name)
        VALUES ($1, 'main') 
        ON CONFLICT (id) DO NOTHING
        "#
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
        "INSERT INTO products (sale_id, title, stock) VALUES ($1, 'Наушники', 10) RETURNING id",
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
        customer_id,
    };

    let mut handlers = Vec::new();
    for buyer in 0..20 {
        let state = state.clone();
        let quantity = (buyer % 3) + 1;
        handlers.push(tokio::spawn(async move {
            let status = app(state)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/orders")
                        .header("content-type", "application/json")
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
        "SELECT available_quantity FROM stock WHERE sku_id = $1 AND warehouse_id = $2"
    )
    .bind(sku_id)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let orders: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM orders WHERE idempotency_key LIKE 'mixed-%'")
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

    sqlx::query(
        r#"
        DELETE FROM order_items
        WHERE order_id IN (SELECT id FROM orders WHERE idempotency_key = 'same-key')
        "#
    )
    .execute(&state.pool)
    .await
    .unwrap();

    sqlx::query("DELETE FROM orders WHERE idempotency_key = 'same-key'")
        .execute(&state.pool)
        .await
        .unwrap();

    let (sku_id, warehouse_id) = seed_sku(&state.pool, -1, 1, 5).await;

    let first = app(state.clone())
        .oneshot(order_request("same-key", sku_id, warehouse_id, 1))
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::CREATED);
    let created = json_body(first).await;

    let replay = app(state.clone())
        .oneshot(order_request("same-key", sku_id, warehouse_id, 1))
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(json_body(replay).await, created);
    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 4);

    let other = app(state.clone())
        .oneshot(order_request("same-key", sku_id, warehouse_id, 2))
        .await
        .unwrap();
    assert_eq!(other.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(other).await, json!({ "error": "idempotency key reused" }));
    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 4);
}

#[ignore]
#[tokio::test]
async fn concurrent_retries_of_the_same_key_create_one_order() {
    let setup = db_state().await;
    clean(&setup.pool).await;

    sqlx::query(
        r#"
        DELETE FROM order_items
        WHERE order_id IN (
            SELECT id FROM orders
            WHERE idempotency_key = 'same-key-race'
        )
        "#
    )
    .execute(&setup.pool)
    .await
    .unwrap();

    sqlx::query(
        r#"
        DELETE FROM orders
        WHERE idempotency_key = 'same-key-race'
        "#
    )
    .execute(&setup.pool)
    .await
    .unwrap();

    sqlx::query(
        r#"
        INSERT INTO users (id, username, email, role, hash_password)
        VALUES ($1, 'local-customer', 'local-customer@example.com', 'customer', 'dev-only')
        ON CONFLICT (id) DO NOTHING
        "#
    )
    .bind(setup.customer_id)
    .execute(&setup.pool)
    .await
    .unwrap();

    let (sku_id, warehouse_id) = seed_sku(&setup.pool, -1, 1, 1).await;
    let url = std::env::var("TEST_DATABASE_URL").unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&url)
        .await
        .unwrap();

    let state = AppState {
        pool: pool.clone(),
        customer_id: setup.customer_id,
    };

    let mut handles = Vec::new();
    for _ in 0..8 {
        let state = state.clone();
        let request = order_request("same-key-race", sku_id, warehouse_id, 1);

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
        "#
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(orders, 1);
}