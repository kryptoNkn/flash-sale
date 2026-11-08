use axum::{
    Json, Router,
    extract::{Query, State},
    routing::get,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::AppError;
use crate::state::AppState;

#[derive(Deserialize)]
struct CatalogQuery {
    limit: Option<i64>,
}

#[derive(Serialize, sqlx::FromRow)]
pub(crate) struct CatalogItem {
    pub(crate) sale_id: Uuid,
    pub(crate) sale_title: String,
    pub(crate) starts_at: DateTime<Utc>,
    pub(crate) ends_at: DateTime<Utc>,
    pub(crate) product_id: Uuid,
    pub(crate) title: String,
    pub(crate) stock: i32,
}

#[derive(Serialize)]
struct CatalogResponse {
    items: Vec<CatalogItem>,
}

pub fn router() -> Router<AppState> {
    Router::new().route("/catalog", get(catalog))
}

fn catalog_limit(limit: Option<i64>) -> Result<i64, AppError> {
    match limit {
        None => Ok(50),
        Some(value) if value > 100 => Ok(100),
        Some(value) if value >= 1 => Ok(value),
        Some(_) => Err(AppError::BadRequest),
    }
}

async fn catalog(
    State(state): State<AppState>,
    Query(query): Query<CatalogQuery>,
) -> Result<Json<CatalogResponse>, AppError> {
    let limit = catalog_limit(query.limit)?;
    let items = catalog_item(&state.pool, limit, Utc::now()).await?;
    Ok(Json(CatalogResponse { items }))
}

pub(crate) async fn catalog_item(
    pool: &sqlx::PgPool,
    limit: i64,
    as_of: DateTime<Utc>,
) -> Result<Vec<CatalogItem>, AppError> {
    let items = sqlx::query_as::<_, CatalogItem>(
        r#"
        SELECT 
            sales.id AS sale_id,
            sales.title AS sale_title,
            sales.starts_at,
            sales.ends_at,
            products.id AS product_id,
            products.title,
            products.stock
        FROM products
        JOIN sales ON sales.id = products.sale_id
        WHERE sales.starts_at <= $2 AND $2 < sales.ends_at
        ORDER BY sales.starts_at, products.created_at, products.id
        LIMIT $1
        "#,
    )
    .bind(limit)
    .bind(as_of)
    .fetch_all(pool)
    .await?;
    Ok(items)
}
