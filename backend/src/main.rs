use backend::{AppState, Config, app};
use sqlx::postgres::PgPoolOptions;
use std::{error::Error, future::IntoFuture, io, time::Duration};
use tokio::{net::TcpListener, runtime::Builder, sync::oneshot, time::timeout};
use tracing::{error, info};
use tracing_subscriber::{EnvFilter, filter::filter_fn, prelude::*};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
const RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

fn main() -> Result<(), Box<dyn Error>> {
    let runtime = Builder::new_multi_thread().enable_all().build()?;

    let result = runtime.block_on(run());
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
    result
}

async fn run() -> Result<(), Box<dyn Error>> {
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

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let server = axum::serve(
        listener,
        app(AppState {
            pool: pool.clone(),
            jwt_secret: config.jwt_secret,
        }),
    )
    .with_graceful_shutdown(async move {
        let _ = shutdown_rx.await;
    })
    .into_future();

    tokio::pin!(server);

    let signal = tokio::select! {
        result = &mut server => {
            result?;
            return Ok(());
        }
        signal = shutdown_signal() => signal?,
    };

    info!(
        signal,
        timeout_secs = SHUTDOWN_TIMEOUT.as_secs(),
        "shutdown started"
    );

    let _ = shutdown_tx.send(());

    let drain = async {
        server.await?;
        pool.close().await;

        Ok::<(), io::Error>(())
    };

    match timeout(SHUTDOWN_TIMEOUT, drain).await {
        Ok(result) => {
            result?;
            info!("graceful shutdown completed");
            Ok(())
        }
        Err(_) => {
            error!(
                timeout_secs = SHUTDOWN_TIMEOUT.as_secs(),
                "graceful shutdown timed out"
            );

            Err(io::Error::new(io::ErrorKind::TimedOut, "graceful shutdown timed out").into())
        }
    }
}

#[cfg(unix)]
async fn shutdown_signal() -> io::Result<&'static str> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = signal(SignalKind::terminate())?;

    tokio::select! {
        result = tokio::signal::ctrl_c() => {
            result?;
            Ok("SIGINT")
        }
        received = terminate.recv() => {
            received.ok_or_else(|| {
                io::Error::other("SIGTERM stream closed")
            })?;

            Ok("SIGTERM")
        }
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() -> io::Result<&'static str> {
    tokio::signal::ctrl_c().await?;
    Ok("Ctrl+C")
}