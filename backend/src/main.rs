use axum::{routing::get, Router};
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let app = Router::new().route("/health", get(health));

    let listener = TcpListener::bind("127.0.0.1:3000")
        .await
        .expect("failed to bind address");

    axum::serve(listener, app)
        .await
        .expect("failed to serve");
}

async fn health() -> &'static str {
    "ok"
}
