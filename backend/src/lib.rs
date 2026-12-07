mod catalog;
mod config;
mod error;
mod health;
mod orders;
mod products;
mod sales;
mod state;
mod auth;

use axum::Router;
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
        .fallback(error::not_found)
        .with_state(state)
}