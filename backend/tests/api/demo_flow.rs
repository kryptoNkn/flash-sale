use super::{
    AppState, Body, Request, StatusCode, Uuid, app, auth_post, auth_sale, clean, db_state,
    json_body, order_request, orders_read_request, session, stock_of,
};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn call(state: &AppState, request: Request<Body>, expected: StatusCode) -> Value {
    let label = format!("{} {}", request.method(), request.uri());
    let response = app(state.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let body = json_body(response).await;

    assert_eq!(status, expected, "{label}: {body}");
    println!("{label} -> {}: {body}", status.as_u16());

    body
}

#[ignore]
#[tokio::test]
async fn seller_catalog_purchase_history_and_replay() {
    let state = db_state().await;
    clean(&state.pool).await;

    let seller = session(&state, "demo-seller@example.test", "seller").await;
    let buyer = session(&state, "demo-buyer@example.test", "customer").await;
    let sale_id = auth_sale(&state.pool).await;

    // продавец создает товар
    let product = call(
        &state,
        auth_post(
            &format!("/sales/{sale_id}/products"),
            Some(&seller.token),
            json!({"title": "Демо-наушники", "stock": 2}),
        ),
        StatusCode::CREATED,
    )
    .await;

    assert_eq!(product["seller_id"], json!(seller.user_id));
    let product_id: Uuid = product["id"].as_str().unwrap().parse().unwrap();

    let (sku_id, warehouse_id): (Uuid, Uuid) = sqlx::query_as(
        r#"
        WITH w AS (
            INSERT INTO warehouses (name) VALUES ('demo') RETURNING id
        ), s AS (
            INSERT INTO sku (product_id, price) VALUES ($1, 1000) RETURNING id
        )
        INSERT INTO stock (sku_id, warehouse_id, available_quantity)
        SELECT s.id, w.id, 2 FROM s CROSS JOIN w
        RETURNING sku_id, warehouse_id
        "#,
    )
    .bind(product_id)
    .fetch_one(&state.pool)
    .await
    .unwrap();

    // товар появился в каталоге
    let catalog = call(
        &state,
        orders_read_request("/catalog?limit=100", None),
        StatusCode::OK,
    )
    .await;

    assert_eq!(catalog["items"].as_array().unwrap().len(), 1);
    assert_eq!(catalog["items"][0]["product_id"], product["id"]);

    // покупатель оформляет заказ
    let key = "demo-purchase";
    let created = call(
        &state,
        order_request(key, sku_id, warehouse_id, 1, &buyer.token),
        StatusCode::CREATED,
    )
    .await;

    assert_eq!(created["total_price"], json!("1000"));
    assert_eq!(created["items"][0]["title"], json!("Демо-наушники"));
    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 1);

    // заказ появился в истории покупателя
    let history = call(
        &state,
        orders_read_request("/orders", Some(&buyer.token)),
        StatusCode::OK,
    )
    .await;

    assert_eq!(history["items"].as_array().unwrap().len(), 1);
    assert_eq!(history["items"][0]["id"], created["id"]);

    let uri = format!("/orders/{}", created["id"].as_str().unwrap());
    let detail = call(
        &state,
        orders_read_request(&uri, Some(&buyer.token)),
        StatusCode::OK,
    )
    .await;

    assert_eq!(detail, created);

    let replay = call(
        &state,
        order_request(key, sku_id, warehouse_id, 1, &buyer.token),
        StatusCode::OK,
    )
    .await;

    assert_eq!(replay, created);
    assert_eq!(stock_of(&state.pool, sku_id, warehouse_id).await, 1);

    let orders: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM orders WHERE customer_id = $1 AND idempotency_key = $2",
    )
    .bind(buyer.user_id)
    .bind(key)
    .fetch_one(&state.pool)
    .await
    .unwrap();

    assert_eq!(orders, 1);
    println!("DEMO OK: orders={orders}, remaining_stock=1; replay matches original");

    state.pool.close().await;
}