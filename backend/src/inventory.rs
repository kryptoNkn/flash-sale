use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{patch, post},
};
use rust_decimal::Decimal;
use serde::Deserialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::{AuthUser, Role};
use crate::error::{AppError, parse_title};
use crate::state::AppState;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateProduct {
    title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateSku {
    price: Decimal,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdjustStock {
    delta: i32,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/products/{id}", patch(update_product))
        .route("/sku/{id}", patch(update_sku))
        .route(
            "/sku/{sku_id}/stock/{warehouse_id}/adjustments",
            post(adjust_stock),
        )
}

async fn sku_owner(pool: &PgPool, sku_id: Uuid) -> Result<Uuid, AppError> {
    sqlx::query_scalar(
        r#"
        SELECT products.seller_id
        FROM sku
        JOIN products ON products.id = sku.product_id
        WHERE sku.id = $1",
        "#,
    )
    .bind(sku_id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)
}

async fn update_product(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateProduct>,
) -> Result<StatusCode, AppError> {
    let auth = auth.require_any(&[Role::Seller, Role::Admin])?;

    let owner: Uuid = sqlx::query_scalar("SELECT seller_id FROM products WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or(AppError::NotFound)?;

    auth.require_owner(owner)?;

    let title = parse_title(&body.title)?;

    let result = sqlx::query("UPDATE products SET title = $2 WHERE id = $1")
        .bind(id)
        .bind(title)
        .execute(&state.pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }

    Ok(StatusCode::NO_CONTENT)
}

async fn adjust_stock(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((sku_id, warehouse_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<AdjustStock>,
) -> Result<StatusCode, AppError> {
    let auth = auth.require_any(&[Role::Seller, Role::Admin])?;

    auth.require_owner(sku_owner(&state.pool, sku_id).await?)?;

    if body.delta == 0 {
        return Err(AppError::BadRequest);
    }

    let result = sqlx::query(
        "UPDATE stock
         SET available_quantity =
             (available_quantity::bigint + $3)::integer
         WHERE sku_id = $1
           AND warehouse_id = $2
           AND available_quantity::bigint + $3
               BETWEEN 0 AND 2147483647",
    )
    .bind(sku_id)
    .bind(warehouse_id)
    .bind(i64::from(body.delta))
    .execute(&state.pool)
    .await?;

    if result.rows_affected() == 1 {
        return Ok(StatusCode::NO_CONTENT);
    }

    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM stock
            WHERE sku_id = $1 AND warehouse_id = $2
         )",
    )
    .bind(sku_id)
    .bind(warehouse_id)
    .fetch_one(&state.pool)
    .await?;

    if !exists {
        return Err(AppError::NotFound);
    }

    if body.delta < 0 {
        Err(AppError::NotEnoughStock)
    } else {
        Err(AppError::BadRequest)
    }
}

async fn update_sku(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateSku>,
) -> Result<StatusCode, AppError> {
    let auth = auth.require_any(&[Role::Seller, Role::Admin])?;

    auth.require_owner(sku_owner(&state.pool, id).await?)?;

    if body.price < Decimal::ZERO {
        return Err(AppError::BadRequest);
    }

    let result = sqlx::query("UPDATE sku SET price = $2 WHERE id = $1")
        .bind(id)
        .bind(body.price)
        .execute(&state.pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }

    Ok(StatusCode::NO_CONTENT)
}
