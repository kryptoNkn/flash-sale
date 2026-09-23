use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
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
    #[allow(dead_code)]
    Internal,
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            AppError::NotFound => (StatusCode::NOT_FOUND, "not found"),
            AppError::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "internal error"),
        };

        (status, Json(ErrorBody { error: message })).into_response()
    }
}

pub(crate) async fn not_found() -> AppError {
    AppError::NotFound
}
