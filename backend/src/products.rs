use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::{AuthUser, Role};
use crate::error::{AppError, parse_title};
use crate::state::AppState;

#[derive(Deserialize)]
struct CreateProduct {
    title: String,
    stock: i32,
    seller_id: Option<Uuid>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Product {
    id: Uuid,
    sale_id: Uuid,
    seller_id: Uuid,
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
    let auth = auth.require_any(&[Role::Seller, Role::Admin])?;

    let seller_id = if auth.role == Role::Seller {
        if body.seller_id.is_some_and(|id| id != auth.id) {
            return Err(AppError::Forbidden);
        }

        auth.id
    } else {
        body.seller_id.ok_or(AppError::BadRequest)?
    };

    if body.stock < 0 {
        return Err(AppError::BadRequest);
    }

    let title = parse_title(&body.title)?;

    let product = sqlx::query_as::<_, Product>(
        r#"
        INSERT INTO products (sale_id, seller_id, title, stock)
        SELECT $1, users.id, $3, $4
        FROM users
        WHERE users.id = $2
            AND users.role = 'seller'
        RETURNING id, sale_id, seller_id, title, stock, created_at        "#,
    )
    .bind(sale_id)
    .bind(seller_id)
    .bind(&title)
    .bind(body.stock)
    .fetch_optional(&state.pool)
    .await?
    .ok_or(AppError::BadRequest)?;

    Ok((StatusCode::CREATED, Json(product)))
}
