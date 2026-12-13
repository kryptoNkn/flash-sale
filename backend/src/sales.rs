use axum::{Json, Router, extract::State, http::StatusCode, routing::post};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::{AuthUser, Role};
use crate::error::{AppError, parse_title};
use crate::state::AppState;

#[derive(Deserialize)]
struct CreateSale {
    title: String,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Sale {
    id: Uuid,
    title: String,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
}

pub fn router() -> Router<AppState> {
    Router::new().route("/sales", post(create_sale))
}

async fn create_sale(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(body): Json<CreateSale>,
) -> Result<(StatusCode, Json<Sale>), AppError> {
    auth.require(Role::Admin)?;
    if body.ends_at <= body.starts_at {
        return Err(AppError::BadRequest);
    }

    let title = parse_title(&body.title)?;

    let sale = sqlx::query_as::<_, Sale>(
        r#"
        INSERT INTO sales (title, starts_at, ends_at)
        VALUES ($1, $2, $3)
        RETURNING id, title, starts_at, ends_at, created_at
        "#,
    )
    .bind(&title)
    .bind(body.starts_at)
    .bind(body.ends_at)
    .fetch_one(&state.pool)
    .await?;

    Ok((StatusCode::CREATED, Json(sale)))
}
