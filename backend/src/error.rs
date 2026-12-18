use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use thiserror::Error;

#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
}

#[derive(Debug, Error)]
pub(crate) enum AppError {
    #[error("not found")]
    NotFound,
    #[error("internal error")]
    Internal,
    #[error("bad request")]
    BadRequest,
    #[error("sale is not active")]
    SaleNotActive,
    #[error("not enough stock")]
    NotEnoughStock,
    #[error("idempotency key reused")]
    IdempotencyKeyReused,
    #[error("unauthorized")]
    Unauthorized,
    #[error("forbidden")]
    Forbidden,
    #[error("email already registered")]
    EmailTaken,
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        let sqlstate = match &err {
            sqlx::Error::Database(db) => db.code().map(|code| code.into_owned()),
            _ => None,
        };

        if sqlstate.as_deref() == Some("23503") {
            tracing::warn!(sqlstate = "23503", "foreign key violation");

            return AppError::NotFound;
        }

        let kind = match &err {
            sqlx::Error::Database(_) => "database",
            sqlx::Error::PoolTimedOut => "pool_timeout",
            sqlx::Error::PoolClosed => "pool_closed",
            sqlx::Error::Io(_) => "io",
            _ => "sqlx",
        };

        tracing::error!(
            kind,
            sqlstate = sqlstate.as_deref().unwrap_or("unknown"),
            "database error"
        );

        AppError::Internal
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            AppError::NotFound => (StatusCode::NOT_FOUND, "not found"),
            AppError::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "internal error"),
            AppError::BadRequest => (StatusCode::BAD_REQUEST, "bad request"),
            AppError::SaleNotActive => (StatusCode::CONFLICT, "sale is not active"),
            AppError::NotEnoughStock => (StatusCode::CONFLICT, "not enough stock"),
            AppError::IdempotencyKeyReused => (StatusCode::CONFLICT, "idempotency key reused"),
            AppError::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized"),
            AppError::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            AppError::EmailTaken => (StatusCode::CONFLICT, "email already registered"),
        };

        (status, Json(ErrorBody { error: message })).into_response()
    }
}

pub(crate) fn parse_title(title: &str) -> Result<String, AppError> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(AppError::BadRequest);
    }

    Ok(title.to_string())
}

pub(crate) async fn not_found() -> AppError {
    AppError::NotFound
}
