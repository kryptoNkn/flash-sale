use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng},
};
use axum::{
    Json, Router,
    extract::{FromRequestParts, State},
    http::{StatusCode, header::AUTHORIZATION, request::Parts},
    routing::post,
};
use chrono::{DateTime, Utc};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use std::sync::OnceLock;
use uuid::Uuid;

use crate::error::AppError;
use crate::state::AppState;

const TOKEN_TTL_SECS: i64 = 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Role {
    Customer,
    Seller,
    Admin,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct AuthUser {
    pub(crate) id: Uuid,
    pub(crate) role: Role,
}

impl AuthUser {
    pub(crate) fn require(self, role: Role) -> Result<Self, AppError> {
        if self.role == role {
            Ok(self)
        } else {
            Err(AppError::Forbidden)
        }
    }

    pub(crate) fn require_any(self, roles: &[Role]) -> Result<Self, AppError> {
        if roles.contains(&self.role) {
            Ok(self)
        } else {
            Err(AppError::Forbidden)
        }
    }

    pub(crate) fn require_owner(self, seller_id: Uuid) -> Result<Self, AppError> {
        match self.role {
            Role::Admin => Ok(self),
            Role::Seller if self.id == seller_id => Ok(self),
            _ => Err(AppError::Forbidden),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: String, // id юзера
    role: Role,
    exp: usize, // время истечения токена
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterRequest {
    username: String,
    email: String,
    password: String,
}

#[derive(Deserialize)]
struct LoginRequest {
    email: String,
    password: String,
}

#[derive(Serialize)]
struct LoginResponse {
    token: String,
}

#[derive(Serialize)]
struct UserResponse {
    id: Uuid,
    username: String,
    email: String,
    role: Role,
    created_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct UserRow {
    id: Uuid,
    username: String,
    email: String,
    role: String,
    created_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct LoginUser {
    id: Uuid,
    role: String,
    hash_password: String,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/register", post(register))
        .route("/login", post(login))
}

async fn register(
    State(state): State<AppState>,
    Json(body): Json<RegisterRequest>,
) -> Result<(StatusCode, Json<UserResponse>), AppError> {
    let username = normalize_username(&body.username)?;
    let email = normalize_email(&body.email)?;
    let request_span = tracing::Span::current();
    check_password(&body.password)?;

    let password = body.password;
    let hash_password =
        tokio::task::spawn_blocking(move || request_span.in_scope(|| hash_password(&password)))
            .await
            .map_err(|err| {
                tracing::error!(
                    cancelled = err.is_cancelled(),
                    panicked = err.is_panic(),
                    "password hashing task failed"
                );
                AppError::Internal
            })??;

    let inserted = sqlx::query_as::<_, UserRow>(
        r#"
        INSERT INTO users (username, email, role, hash_password)
        VALUES ($1, $2, 'customer', $3)
        RETURNING id, username, email, role, created_at
        "#,
    )
    .bind(&username)
    .bind(&email)
    .bind(&hash_password)
    .fetch_one(&state.pool)
    .await;

    match inserted {
        Ok(user) => {
            let response = UserResponse {
                id: user.id,
                username: user.username,
                email: user.email,
                role: parse_role(&user.role)?,
                created_at: user.created_at,
            };

            Ok((StatusCode::CREATED, Json(response)))
        }
        Err(err) if is_unique_violation(&err) => Err(AppError::EmailTaken),
        Err(err) => Err(err.into()),
    }
}

async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginRequest>,
) -> Result<(StatusCode, Json<LoginResponse>), AppError> {
    let email = normalize_email(&body.email)?;
    let request_span = tracing::Span::current();

    let user = sqlx::query_as::<_, LoginUser>(
        r#"
        SELECT id, role, hash_password
        FROM users
        WHERE email = $1
        "#,
    )
    .bind(&email)
    .fetch_optional(&state.pool)
    .await?;

    let password = body.password;
    let (user, password_ok) = tokio::task::spawn_blocking(move || {
        request_span.in_scope(|| {
            let password_ok = match &user {
                Some(user) => password_matches(&password, &user.hash_password),
                None => password_matches(&password, dummy_password_hash()),
            };

            (user, password_ok)
        })
    })
    .await
    .map_err(|err| {
        tracing::error!(
            cancelled = err.is_cancelled(),
            panicked = err.is_panic(),
            "password verification task failed"
        );
        AppError::Internal
    })?;

    let Some(user) = user else {
        return Err(AppError::Unauthorized);
    };

    if !password_ok {
        return Err(AppError::Unauthorized);
    }

    let role = parse_role(&user.role)?;
    let token = issue_token(user.id, role, &state.jwt_secret)?;

    Ok((StatusCode::OK, Json(LoginResponse { token })))
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .ok_or(AppError::Unauthorized)?;

        let (scheme, token) = header.split_once(' ').ok_or(AppError::Unauthorized)?;

        if !scheme.eq_ignore_ascii_case("Bearer") || token.is_empty() {
            return Err(AppError::Unauthorized);
        }

        let claims = decode_token(token, &state.jwt_secret)?;
        let id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

        Ok(AuthUser {
            id,
            role: claims.role,
        })
    }
}

fn normalize_username(username: &str) -> Result<String, AppError> {
    let username = username.trim();

    if username.is_empty() || username.chars().count() > 12 {
        return Err(AppError::BadRequest);
    }

    Ok(username.to_string())
}

fn normalize_email(email: &str) -> Result<String, AppError> {
    let email = email.trim().to_lowercase();

    let Some((name, domain)) = email.split_once('@') else {
        return Err(AppError::BadRequest);
    };

    if name.is_empty()
        || domain.is_empty()
        || email.chars().any(char::is_whitespace)
        || domain.contains('@')
        || email.chars().count() > 200
    {
        return Err(AppError::BadRequest);
    }

    Ok(email)
}

fn check_password(password: &str) -> Result<(), AppError> {
    let len = password.chars().count();

    if !(8..=128).contains(&len) {
        return Err(AppError::BadRequest);
    }

    Ok(())
}

fn hash_password(password: &str) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);

    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| {
            tracing::error!("password hashing failed");
            AppError::Internal
        })
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    match err {
        sqlx::Error::Database(db) => db.code().as_deref() == Some("23505"),
        _ => false,
    }
}

fn password_matches(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        tracing::error!("stored password hash is invalid");
        return false;
    };

    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

fn dummy_password_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();

    HASH.get_or_init(|| hash_password("dummy-password").expect("argon2 dummy hash"))
}

fn parse_role(value: &str) -> Result<Role, AppError> {
    match value {
        "customer" => Ok(Role::Customer),
        "seller" => Ok(Role::Seller),
        "admin" => Ok(Role::Admin),
        _ => {
            tracing::error!("users.role is outside the check constraint");
            Err(AppError::Internal)
        }
    }
}

fn issue_token(user_id: Uuid, role: Role, secret: &str) -> Result<String, AppError> {
    let exp = Utc::now().timestamp() + TOKEN_TTL_SECS;

    let claims = Claims {
        sub: user_id.to_string(),
        role,
        exp: usize::try_from(exp).map_err(|_| AppError::Internal)?,
    };

    encode(
        &Header::new(Algorithm::HS256),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|_| {
        tracing::error!("jwt encode failed");
        AppError::Internal
    })
}

fn decode_token(token: &str, secret: &str) -> Result<Claims, AppError> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.leeway = 0;
    validation.validate_exp = true;

    decode::<Claims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &validation,
    )
    .map(|data| data.claims)
    .map_err(|_| {
        tracing::debug!("jwt rejected");
        AppError::Unauthorized
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_is_trimmed_and_lowercased() {
        assert_eq!(normalize_email("  A@B.com ").unwrap(), "a@b.com");
    }

    #[test]
    fn email_without_at_is_rejected() {
        assert!(normalize_email("ab.com").is_err());
    }

    #[test]
    fn short_password_is_rejected() {
        assert!(check_password("short").is_err());
    }

    #[test]
    fn expired_token_is_rejected() {
        let secret = "test-jwt-secret-at-least-32-bytes";
        let claims = Claims {
            sub: Uuid::nil().to_string(),
            role: Role::Customer,
            exp: usize::try_from(Utc::now().timestamp() - 1).unwrap(),
        };

        let token = encode(
            &Header::new(Algorithm::HS256),
            &claims,
            &EncodingKey::from_secret(secret.as_bytes()),
        )
        .unwrap();

        assert!(matches!(
            decode_token(&token, secret),
            Err(AppError::Unauthorized)
        ));
    }
}
