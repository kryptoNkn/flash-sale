use axum::http::StatusCode;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tower::ServiceExt;
use tracing::{Event, Subscriber, instrument::WithSubscriber};
use tracing_subscriber::{
    Layer,
    filter::LevelFilter,
    layer::{Context, SubscriberExt},
};

use super::{
    AppState, app, auth_post, db_state, json_body, orders_read_request, seed_sku, session,
};

#[derive(Clone, Default)]
struct QueryCounter {
    count: Arc<AtomicUsize>,
}

impl<S: Subscriber> Layer<S> for QueryCounter {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        if event.metadata().target() == "sqlx::query" {
            self.count.fetch_add(1, Ordering::Relaxed);
        }
    }
}

async fn get_with_query_count(state: &AppState, uri: &str, token: &str) -> (Value, usize) {
    let counter = QueryCounter::default();

    let subscriber = tracing_subscriber::registry()
        .with(counter.clone())
        .with(LevelFilter::DEBUG);

    let response = app(state.clone())
        .oneshot(orders_read_request(uri, Some(token)))
        .with_subscriber(subscriber)
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK, "{uri}");

    let body = json_body(response).await;
    let count = counter.count.load(Ordering::Relaxed);

    (body, count)
}

#[ignore]
#[tokio::test]
async fn reads_have_constant_query_budget_and_correct_items() {
    let state = db_state().await;

    let customer = session(&state, "order-query-check@example.test", "customer").await;

    let mut inputs = Vec::new();
    let mut expected_items = Vec::new();

    for (title, price) in [
        ("First product", 100_i32),
        ("Second product", 200),
        ("Third product", 300),
    ] {
        let (sku_id, warehouse_id) = seed_sku(&state.pool, -1, 1, 100).await;

        let product_id: uuid::Uuid = sqlx::query_scalar(
            r#"
            UPDATE sku
            SET price = $2
            WHERE id = $1
            RETURNING product_id
            "#,
        )
        .bind(sku_id)
        .bind(Decimal::from(price))
        .fetch_one(&state.pool)
        .await
        .unwrap();

        let updated = sqlx::query("UPDATE products SET title = $2 WHERE id = $1")
            .bind(product_id)
            .bind(title)
            .execute(&state.pool)
            .await
            .unwrap();

        assert_eq!(updated.rows_affected(), 1);

        inputs.push(json!({
            "sku_id": sku_id,
            "warehouse_id": warehouse_id,
            "quantity": 1
        }));

        expected_items.push(json!({
            "sku_id": sku_id,
            "warehouse_id": warehouse_id,
            "quantity": 1,
            "unit_price": price.to_string(),
            "title": title
        }));
    }

    let mut orders: Vec<Value> = Vec::new();

    for (additional_orders, item_count, expected_total) in [(1, 1, "100"), (4, 3, "600")] {
        for _ in 0..additional_orders {
            let response = app(state.clone())
                .oneshot(auth_post(
                    "/orders",
                    Some(&customer.token),
                    json!({
                        "idempotency_key": format!(
                            "query-check-{}",
                            orders.len()
                        ),
                        "items": &inputs[..item_count]
                    }),
                ))
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::CREATED);

            let created = json_body(response).await;
            let items = created["items"].as_array().unwrap();

            assert_eq!(created["total_price"], json!(expected_total));
            assert_eq!(items.len(), item_count);

            for expected in &expected_items[..item_count] {
                assert!(
                    items.contains(expected),
                    "missing or incorrect item: {expected}"
                );
            }

            orders.push(created);
        }

        for expected in &orders {
            let id = expected["id"].as_str().unwrap();

            let (body, queries) =
                get_with_query_count(&state, &format!("/orders/{id}"), &customer.token).await;

            assert!(
                (1..=2).contains(&queries),
                "GET /orders/{id}: expected 1–2 SQL queries, got {queries}"
            );
            assert_eq!(&body, expected);
        }

        let (body, queries) =
            get_with_query_count(&state, "/orders?limit=100", &customer.token).await;

        assert_eq!(queries, 1, "order list must use one SQL query");

        let mut actual = body["items"].as_array().unwrap().clone();

        let mut expected: Vec<Value> = orders
            .iter()
            .map(|order| {
                json!({
                    "id": order["id"],
                    "total_price": order["total_price"],
                    "created_at": order["created_at"]
                })
            })
            .collect();

        actual.sort_by_key(|order| order["id"].as_str().unwrap().to_owned());
        expected.sort_by_key(|order| order["id"].as_str().unwrap().to_owned());

        assert_eq!(actual, expected);

        let (limited, queries) =
            get_with_query_count(&state, "/orders?limit=1", &customer.token).await;

        assert_eq!(queries, 1);
        assert_eq!(limited["items"].as_array().unwrap().len(), 1);
    }
}

fn orders_page_uri(limit: usize, cursor: &Value) -> String {
    format!(
        "/orders?limit={limit}&before_created_at={}&before_id={}",
        cursor["created_at"].as_str().unwrap(),
        cursor["id"].as_str().unwrap(),
    )
}

#[ignore]
#[tokio::test]
async fn orders_pagination_returns_all_own_orders_once() {
    let state = db_state().await;

    let owner = session(&state, "pagination-owner@example.test", "customer").await;

    let other = session(&state, "pagination-other@example.test", "customer").await;

    for n in 1_u128..=5 {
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
                    ELSE TIMESTAMPTZ '2026-01-02 00:00:00.123456+00'
                END
            )
            "#,
        )
        .bind(uuid::Uuid::from_u128(30_000 + n))
        .bind(owner.user_id)
        .bind(format!("pagination-{n}"))
        .bind(n == 5)
        .execute(&state.pool)
        .await
        .unwrap();
    }

    sqlx::query(
        r#"
        INSERT INTO orders (
            customer_id, idempotency_key,
            request_hash, total_price, created_at
        )
        VALUES
            (
                $1, 'pagination-foreign-new', 'fixture', 1000,
                TIMESTAMPTZ '2026-01-03 00:00:00+00'
            ),
            (
                $1, 'pagination-foreign-old', 'fixture', 1000,
                TIMESTAMPTZ '2025-12-31 00:00:00+00'
            )
        "#,
    )
    .bind(other.user_id)
    .execute(&state.pool)
    .await
    .unwrap();

    let expected: Vec<uuid::Uuid> = [4_u128, 3, 2, 1, 5]
        .into_iter()
        .map(|n| uuid::Uuid::from_u128(30_000 + n))
        .collect();

    for limit in [1_usize, 2] {
        let mut uri = format!("/orders?limit={limit}");
        let mut seen = Vec::new();
        let mut page_sizes = Vec::new();
        let mut after_last = None;

        for _ in 0..=expected.len() {
            let (body, queries) = get_with_query_count(&state, &uri, &owner.token).await;

            assert_eq!(queries, 1);

            let items = body["items"].as_array().unwrap();

            assert!(!items.is_empty());
            page_sizes.push(items.len());

            seen.extend(
                items
                    .iter()
                    .map(|item| item["id"].as_str().unwrap().parse::<uuid::Uuid>().unwrap()),
            );

            let last = items.last().unwrap();

            match body.get("next_cursor") {
                Some(cursor) => {
                    assert_eq!(cursor["id"], last["id"]);
                    assert_eq!(cursor["created_at"], last["created_at"]);

                    uri = orders_page_uri(limit, cursor);
                }
                None => {
                    after_last = Some(orders_page_uri(limit, last));
                    break;
                }
            }
        }

        let after_last = after_last.expect("pagination did not finish");

        assert_eq!(seen, expected);

        let expected_sizes = if limit == 1 {
            vec![1, 1, 1, 1, 1]
        } else {
            vec![2, 2, 1]
        };

        assert_eq!(page_sizes, expected_sizes);

        let (empty, queries) = get_with_query_count(&state, &after_last, &owner.token).await;

        assert_eq!(queries, 1);
        assert_eq!(empty, json!({"items": []}));
    }
}

#[ignore]
#[tokio::test]
async fn orders_pagination_rejects_invalid_cursor() {
    let state = db_state().await;

    let customer = session(&state, "pagination-invalid@example.test", "customer").await;

    for uri in [
        "/orders?before_id=00000000-0000-0000-0000-000000000001",
        "/orders?before_created_at=2026-01-02T00:00:00Z",
        "/orders?before_created_at=bad&before_id=00000000-0000-0000-0000-000000000001",
        "/orders?before_created_at=2026-01-02T00:00:00Z&before_id=bad",
    ] {
        let response = app(state.clone())
            .oneshot(orders_read_request(uri, Some(&customer.token)))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri}");
    }
}
