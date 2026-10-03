use axum::{
    routing::get,
    Json,
    Router
};
use uuid::Uuid;
use serde::Serialize;
use chrono::{DateTime, Utc};

use crate::error::AppError;
use crate::state::AppState;

#[derive(sqlx::FromRow)]
struct SaleRow {
    id: Uuid,
    title: String,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
}