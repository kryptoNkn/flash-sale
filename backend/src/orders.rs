use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::Postgres;
use uuid::Uuid;

use crate::error::AppError;
use crate::state::AppState;
use crate::{
    auth::{AuthUser, Role},
    state,
};

#[derive(Deserialize)]
struct CreateOrder {
    idempotency_key: String,
    items: Vec<OrderItemInput>,
}

#[derive(Deserialize)]
struct OrderItemInput {
    sku_id: Uuid,
    warehouse_id: Uuid,
    quantity: i32,
}

#[derive(Serialize)]
struct OrderResponse {
    id: Uuid,
    total_price: Decimal,
    created_at: DateTime<Utc>,
    items: Vec<OrderItemResponse>,
}

#[derive(Serialize, sqlx::FromRow)]
struct OrderItemResponse {
    sku_id: Uuid,
    warehouse_id: Uuid,
    quantity: i32,
    unit_price: Decimal,
    title: String,
}

#[derive(sqlx::FromRow)]
struct StoredOrder {
    id: Uuid,
    request_hash: String,
    total_price: Decimal,
    created_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct SkuForOrder {
    price: Decimal,
    title: String,
    active: bool,
}

struct PreparedItem {
    sku_id: Uuid,
    warehouse_id: Uuid,
    quantity: i32,
    unit_price: Decimal,
    title: String,
}

#[derive(Deserialize)]
struct OrdersQuery {
    limit: Option<i64>,
    before_created_at: Option<DateTime<Utc>>,
    before_id: Option<Uuid>,
}

#[derive(Serialize)]
struct OrdersCursor {
    created_at: DateTime<Utc>,
    id: Uuid,
}

#[derive(Serialize, sqlx::FromRow)]
struct OrderSummary {
    id: Uuid,
    total_price: Decimal,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct OrdersResponse {
    items: Vec<OrderSummary>,

    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<OrdersCursor>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/orders", post(create_order).get(list_orders))
        .route("/orders/{id}", get(get_order))
}

async fn create_order(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(body): Json<CreateOrder>,
) -> Result<(StatusCode, Json<OrderResponse>), AppError> {
    let customer_id = auth.require(Role::Customer)?.id;
    let idempotency_key = body.idempotency_key.trim().to_string();
    if idempotency_key.is_empty() || body.items.is_empty() {
        return Err(AppError::BadRequest);
    }

    let mut items = body.items;
    if items.iter().any(|item| item.quantity < 1) {
        return Err(AppError::BadRequest);
    }
    items.sort_by(|left, right| {
        (left.sku_id, left.warehouse_id).cmp(&(right.sku_id, right.warehouse_id))
    });
    if items.windows(2).any(|pair| {
        pair[0].sku_id == pair[1].sku_id && pair[0].warehouse_id == pair[1].warehouse_id
    }) {
        return Err(AppError::BadRequest);
    }

    let request_hash = request_hash(&items);
    let mut tx = state.pool.begin().await?;

    if let Some(existing) = find_order(&mut *tx, customer_id, &idempotency_key).await? {
        if existing.request_hash != request_hash {
            return Err(AppError::IdempotencyKeyReused);
        }
        tx.rollback().await?;
        let order = load_order(&state.pool, existing.id, customer_id).await?;
        return Ok((StatusCode::OK, Json(order)));
    }

    let prepared = match reserve_items(&mut tx, &items).await {
        Ok(items) => items,
        Err(AppError::NotEnoughStock) => {
            tx.rollback().await?;
            match find_order(&state.pool, customer_id, &idempotency_key).await? {
                Some(_) => {
                    return replay(&state.pool, customer_id, &idempotency_key, &request_hash).await;
                }
                None => return Err(AppError::NotEnoughStock),
            }
        }
        Err(err) => return Err(err),
    };

    let total_price = prepared.iter().try_fold(Decimal::ZERO, |total, item| {
        let line = item
            .unit_price
            .checked_mul(Decimal::from(item.quantity))
            .ok_or(AppError::BadRequest)?;
        total.checked_add(line).ok_or(AppError::BadRequest)
    })?;

    let inserted = sqlx::query_as::<_, StoredOrder>(
        r#"
        INSERT INTO orders (customer_id, idempotency_key, request_hash, total_price)
        VALUES ($1, $2, $3, $4)
        RETURNING id, request_hash, total_price, created_at
        "#,
    )
    .bind(customer_id)
    .bind(&idempotency_key)
    .bind(&request_hash)
    .bind(total_price)
    .fetch_one(&mut *tx)
    .await;

    let stored = match inserted {
        Ok(order) => order,
        Err(err) if is_unique_violation(&err) => {
            tx.rollback().await?;
            return replay(&state.pool, customer_id, &idempotency_key, &request_hash).await;
        }
        Err(err) => {
            tx.rollback().await?;
            return Err(err.into());
        }
    };

    for item in &prepared {
        if let Err(err) = sqlx::query(
            r#"
            INSERT INTO order_items (order_id, sku_id, warehouse_id, quantity, unit_price, title)
            VALUES ($1, $2, $3, $4, $5, $6)
            "#,
        )
        .bind(stored.id)
        .bind(item.sku_id)
        .bind(item.warehouse_id)
        .bind(item.quantity)
        .bind(item.unit_price)
        .bind(&item.title)
        .execute(&mut *tx)
        .await
        {
            tx.rollback().await?;
            return Err(err.into());
        }
    }

    let order = OrderResponse {
        id: stored.id,
        total_price: stored.total_price,
        created_at: stored.created_at,
        items: prepared
            .iter()
            .map(|item| OrderItemResponse {
                sku_id: item.sku_id,
                warehouse_id: item.warehouse_id,
                quantity: item.quantity,
                unit_price: item.unit_price,
                title: item.title.clone(),
            })
            .collect(),
    };
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(order)))
}

async fn reserve_items(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    items: &[OrderItemInput],
) -> Result<Vec<PreparedItem>, AppError> {
    let mut prepared = Vec::with_capacity(items.len());

    for item in items {
        let sku = sqlx::query_as::<_, SkuForOrder>(
            r#"
            SELECT sku.price, products.title,
                   (sales.starts_at <= now() AND now() < sales.ends_at) AS active
            FROM sku
            JOIN products ON products.id = sku.product_id
            JOIN sales ON sales.id = products.sale_id
            WHERE sku.id = $1
            "#,
        )
        .bind(item.sku_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(AppError::NotFound)?;

        if !sku.active {
            return Err(AppError::SaleNotActive);
        }

        let updated = sqlx::query(
            r#"
            UPDATE stock
            SET available_quantity = available_quantity - $3
            WHERE sku_id = $1
              AND warehouse_id = $2
              AND available_quantity >= $3
            "#,
        )
        .bind(item.sku_id)
        .bind(item.warehouse_id)
        .bind(item.quantity)
        .execute(&mut **tx)
        .await?;

        if updated.rows_affected() == 0 {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM stock WHERE sku_id = $1 AND warehouse_id = $2)",
            )
            .bind(item.sku_id)
            .bind(item.warehouse_id)
            .fetch_one(&mut **tx)
            .await?;

            return Err(if exists {
                AppError::NotEnoughStock
            } else {
                AppError::NotFound
            });
        }

        prepared.push(PreparedItem {
            sku_id: item.sku_id,
            warehouse_id: item.warehouse_id,
            quantity: item.quantity,
            unit_price: sku.price,
            title: sku.title,
        });
    }

    Ok(prepared)
}

async fn replay(
    pool: &sqlx::PgPool,
    customer_id: Uuid,
    idempotency_key: &str,
    request_hash: &str,
) -> Result<(StatusCode, Json<OrderResponse>), AppError> {
    let Some(existing) = find_order(pool, customer_id, idempotency_key).await? else {
        return Err(AppError::Internal);
    };
    if existing.request_hash != request_hash {
        return Err(AppError::IdempotencyKeyReused);
    }
    let order = load_order(pool, existing.id, customer_id).await?;
    Ok((StatusCode::OK, Json(order)))
}

async fn find_order<'e, E>(
    executor: E,
    customer_id: Uuid,
    idempotency_key: &str,
) -> Result<Option<StoredOrder>, AppError>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    let order = sqlx::query_as::<_, StoredOrder>(
        r#"
        SELECT id, request_hash, total_price, created_at
        FROM orders
        WHERE customer_id = $1 AND idempotency_key = $2
        "#,
    )
    .bind(customer_id)
    .bind(idempotency_key)
    .fetch_optional(executor)
    .await?;

    Ok(order)
}

async fn load_order(
    pool: &sqlx::PgPool,
    order_id: Uuid,
    customer_id: Uuid,
) -> Result<OrderResponse, AppError> {
    let order = sqlx::query_as::<_, StoredOrder>(
        r#"
        SELECT id, request_hash, total_price, created_at
        FROM orders
        WHERE id = $1 AND customer_id = $2
        "#,
    )
    .bind(order_id)
    .bind(customer_id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;

    let items = sqlx::query_as::<_, OrderItemResponse>(
        r#"
        SELECT sku_id, warehouse_id, quantity, unit_price, title
        FROM order_items
        WHERE order_id = $1
        ORDER BY sku_id, warehouse_id
        "#,
    )
    .bind(order_id)
    .fetch_all(pool)
    .await?;

    Ok(OrderResponse {
        id: order.id,
        total_price: order.total_price,
        created_at: order.created_at,
        items,
    })
}

fn request_hash(items: &[OrderItemInput]) -> String {
    items
        .iter()
        .map(|item| format!("{}:{}:{}", item.sku_id, item.warehouse_id, item.quantity))
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    match err {
        sqlx::Error::Database(db) => db.code().as_deref() == Some("23505"),
        _ => false,
    }
}

fn orders_limit(limit: Option<i64>) -> Result<i64, AppError> {
    let limit = limit.unwrap_or(50);

    if limit < 1 {
        return Err(AppError::BadRequest);
    }

    Ok(limit.min(100))
}

async fn get_order(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(order_id): Path<Uuid>,
) -> Result<Json<OrderResponse>, AppError> {
    let customer_id = auth.require(Role::Customer)?.id;
    let order = load_order(&state.pool, order_id, customer_id).await?;
    Ok(Json(order))
}

async fn list_orders(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<OrdersQuery>,
) -> Result<Json<OrdersResponse>, AppError> {
    let customer_id = auth.require(Role::Customer)?.id;
    let limit = orders_limit(query.limit)?;
    let page_size = limit as usize;

    let cursor = match (query.before_created_at, query.before_id) {
        (None, None) => None,
        (Some(created_at), Some(id)) => Some(OrdersCursor { created_at, id }),
        _ => return Err(AppError::BadRequest),
    };

    let request = match cursor {
        None => sqlx::query_as::<_, OrderSummary>(
            r#"
            SELECT id, total_price, created_at
            FROM orders
            WHERE customer_id = $1
            ORDER BY created_at DESC, id DESC
            LIMIT $2
            "#,
        )
        .bind(customer_id)
        .bind(limit + 1),

        Some(cursor) => sqlx::query_as::<_, OrderSummary>(
            r#"
            SELECT id, total_price, created_at
            FROM orders
            WHERE customer_id = $1
                AND (created_at, id) < ($2, $3)
            ORDER BY created_at DESC, id DESC
            LIMIT $4
            "#,
        )
        .bind(customer_id)
        .bind(cursor.created_at)
        .bind(cursor.id)
        .bind(limit + 1),
    };

    let mut items = request.fetch_all(&state.pool).await?;
    let has_more = items.len() > page_size;
    items.truncate(page_size);

    let next_cursor = if has_more {
        items.last().map(|order| OrdersCursor {
            created_at: order.created_at,
            id: order.id,
        })
    } else {
        None
    };

    Ok(Json(OrdersResponse { items, next_cursor }))
}
