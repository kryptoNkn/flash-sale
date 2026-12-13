use backend::AppState;
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::postgres::PgPoolOptions;

pub const JWT_SECRET: &str = "test-jwt-secret-at-least-32-bytes";

pub async fn db_state() -> AppState {
    dotenvy::dotenv().ok();
    let url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL is not set");
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .expect("postgres is not reachable");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("migrations failed");
    seed_fixture_seller(&pool).await;
    AppState {
        pool,
        jwt_secret: JWT_SECRET.to_string(),
    }
}

pub fn lazy_state() -> AppState {
    let url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL isn't set");
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_lazy(&url)
        .expect("lazy pool");
    AppState {
        pool,
        jwt_secret: JWT_SECRET.to_string(),
    }
}

pub async fn json_body(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

pub async fn clean(pool: &sqlx::PgPool) {
    sqlx::query("TRUNCATE TABLE products, sales CASCADE")
        .execute(pool)
        .await
        .expect("truncate failed");
}

pub async fn delete_orders_by_key(pool: &sqlx::PgPool, key: &str) {
    sqlx::query(
        r#"
        DELETE FROM order_items
        WHERE order_id IN (SELECT id FROM orders WHERE idempotency_key LIKE $1)
        "#,
    )
    .bind(key)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM orders WHERE idempotency_key LIKE $1")
        .bind(key)
        .execute(pool)
        .await
        .unwrap();
}

pub async fn seed_fixture_seller(pool: &sqlx::PgPool) {
    use argon2::{
        Argon2,
        password_hash::{PasswordHasher, SaltString, rand_core::OsRng},
    };
    use std::sync::OnceLock;

    static HASH: OnceLock<String> = OnceLock::new();

    let hash = HASH.get_or_init(|| {
        let salt = SaltString::generate(&mut OsRng);

        Argon2::default()
            .hash_password(b"fixture-password", &salt)
            .unwrap()
            .to_string()
    });

    sqlx::query(
        r#"
        INSERT INTO users (username, email, role, hash_password)
        VALUES ('fixture', 'fixture-seller@example.test', 'seller', $1)
        ON CONFLICT (email) DO NOTHING
        "#,
    )
    .bind(hash)
    .execute(pool)
    .await
    .unwrap();
}
