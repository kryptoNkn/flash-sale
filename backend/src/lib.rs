mod auth;
mod catalog;
mod config;
mod error;
mod health;
mod inventory;
mod orders;
mod products;
mod request_tracing;
mod sales;
mod state;

use axum::{Router, middleware};
pub use config::Config;
pub use state::AppState;

pub fn app(state: AppState) -> Router {
    Router::new()
        .merge(health::router())
        .merge(sales::router())
        .merge(products::router())
        .merge(catalog::router())
        .merge(orders::router())
        .merge(auth::router())
        .merge(inventory::router())
        .fallback(error::not_found)
        .with_state(state)
        .layer(middleware::from_fn(request_tracing::trace_request))
}
