use backend::{AppState, Config, app};
use sqlx::postgres::PgPoolOptions;
use std::error::Error;
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = Config::from_env()?;

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&config.database_url)
        .await?;

    sqlx::query("SELECT 1").execute(&pool).await?;
    info!("database connection ok");

    let listener = TcpListener::bind(config.bind_addr()?).await?;
    info!(address = %listener.local_addr()?, "listening");

    axum::serve(
        listener, 
        app(AppState { 
            pool,
            customer_id: config.customer_id,
        }),
    )
    .await?;
    Ok(())
}
