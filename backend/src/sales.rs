use axum::{
    extract::State,
    http::StatusCode,
    routing::post,
    Json, Router,
};

use chrono::{Utc, DateTime};
use serde::{Serialize, Deserialize};
use uuid::Uuid;

use crate::error::{parse_title, AppError};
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
    Json(body): Json<CreateSale>,
) -> Result<(StatusCode, Json<Sale>), AppError> {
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