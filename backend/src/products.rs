use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{AppError, parse_title};
use crate::state::AppState;
use crate::auth::{AuthUser, Role};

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
    auth: AuthUser,
    Path(sale_id): Path<Uuid>,
    Json(body): Json<CreateProduct>,
) -> Result<(StatusCode, Json<Product>), AppError> {
    auth.require_any(&[Role::Seller, Role::Admin])?;
    if body.stock < 0 {
        return Err(AppError::BadRequest);
    }

    let title = parse_title(&body.title)?;

    let product = sqlx::query_as::<_, Product>(
        r#"
        INSERT INTO products (sale_id, title, stock)
        VALUES ($1, $2, $3)
        RETURNING id, sale_id, title, stock, created_at
        "#,
    )
    .bind(sale_id)
    .bind(&title)
    .bind(body.stock)
    .fetch_one(&state.pool)
    .await?;

    Ok((StatusCode::CREATED, Json(product)))
}