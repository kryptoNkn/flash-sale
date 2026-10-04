use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::post,
    Json, Router,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{parse_title, AppError};
use crate::state::AppState;

#[derive(Deserialize)]
struct CreateProduct {
    title: String,
    stock: i32,
}

#[derive(Serialize, sqlx::FromRow)]
struct Product {
    id: Uuid,
    sale_id: Uuid,
    title: String,
    stock: i32,
    created_at: DateTime<Utc>,
}

pub fn router() -> Router<AppState> {
    Router::new().route("/sales/{id}/products", post(create_product))
}

async fn create_product(
    State(state): State<AppState>,
    Path(sale_id): Path<Uuid>,
    Json(body): Json<CreateProduct>,
) -> Result<(StatusCode, Json<Product>), AppError> {
    if body.stock <= 0 {
        return Err(AppError::BadRequest);
    } 

    let title = parse_title(&body.title)?;

    let sale_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sales WHERE id = $1)")
        .bind(sale_id)
        .fetch_one(&state.pool)
        .await?;

    if !sale_exists {
        return Err(AppError::NotFound);
    }

    let product = sqlx::query_as::<_, Product>(
        r#"
        INSERT INTO products (sale_id, title, stock)
        VALUES ($1, $2, $3)
        RETURNING id, sale_id, title, stock, created_at
        "#,
    )
    .bind(sale_id)
    .bind(&title)
    .bind(&body.stock)
    .fetch_one(&state.pool)
    .await?;

    Ok((StatusCode::CREATED, Json(product)))
}