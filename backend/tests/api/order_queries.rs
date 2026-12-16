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
