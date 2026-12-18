use backend::{AppState, Config, app};
use sqlx::postgres::PgPoolOptions;
use std::error::Error;
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::{EnvFilter, filter::filter_fn, prelude::*};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    dotenvy::dotenv().ok();
    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    tracing_subscriber::registry()
        .with(env_filter)
        .with(filter_fn(|metadata| {
            let target = metadata.target();

            target == "backend" || target.starts_with("backend::")
        }))
        .with(
            tracing_subscriber::fmt::layer()
                .json()
                .with_current_span(true)
                .with_span_list(false),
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
            jwt_secret: config.jwt_secret,
        }),
    )
    .await?;
    Ok(())
}
