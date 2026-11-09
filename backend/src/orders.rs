use axum::{
    Json, Router,
    extract::State,
    https::StatusCode,
    routing::post,
};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::Postgres;
use uuid::Uuid;

use crate::error::AppError;
use crate::state::AppState;

#[derive(Deserialize)]
struct CreateOrder {
    idempotency_key: String,
    items: Vec<OrderItemInput>,
}

#[derive(Clone, Deserialize)]
struct OrderItemInput {
    sku_id: Uuid,
    warehouse_id: Uuid,
    quantity: i32,
}