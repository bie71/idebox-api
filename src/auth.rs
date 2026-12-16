use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use rand::{distributions::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

use crate::AppState;

const LOGIN_RATE_LIMIT_MAX: usize = 10;
const LOGIN_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(15 * 60);
const SESSION_TTL_DAYS: i64 = 7;

pub type LoginRateLimiter = Arc<Mutex<HashMap<String, Vec<Instant>>>>;

#[derive(Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct LoginResponse {
    pub ok: bool,
    pub token: String,
    pub username: String,
    pub expires_at: String,
}

#[derive(Serialize)]
pub struct MeResponse {
    pub authenticated: bool,
    pub username: String,
    pub expires_at: String,
}

#[derive(Serialize)]
pub struct AuthError {
    pub ok: bool,
    pub error: String,
}

fn gen_session_token() -> String {
    rand::rngs::OsRng
        .sample_iter(&Alphanumeric)
        .take(64)
        .map(char::from)
        .collect()
}

pub fn hash_password(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// Seeds the initial admin account from ADMIN_USERNAME & ADMIN_PASSWORD if not already present.
pub async fn seed_admin_user(pool: &PgPool, username: &str, password: &str) {
    let uname = username.trim().to_lowercase();
    if uname.is_empty() || password.len() < 6 {
        tracing::warn!("ADMIN_USERNAME or ADMIN_PASSWORD too short; skipping admin seed");
        return;
    }

    let existing = sqlx::query("SELECT id FROM admin_users WHERE username = $1")
        .bind(&uname)
        .fetch_optional(pool)
        .await;

    match existing {
        Ok(Some(_)) => {
            tracing::info!("admin user '{uname}' already exists in PostgreSQL");
        }
        Ok(None) => match hash_password(password) {
            Ok(hash) => {
                if let Err(e) = sqlx::query(
                    "INSERT INTO admin_users (username, password_hash) VALUES ($1, $2)",
                )
                .bind(&uname)
                .bind(&hash)
                .execute(pool)
                .await
                {
                    tracing::error!("failed to seed admin user '{uname}': {e}");
                } else {
                    tracing::info!("seeded admin user '{uname}' in PostgreSQL");
                }
            }
            Err(e) => tracing::error!("failed to hash admin password: {e}"),
        },
        Err(e) => tracing::error!("failed checking admin_users table: {e}"),
    }
}

fn extract_client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

async fn check_login_rate_limit(limiter: &LoginRateLimiter, ip: &str) -> bool {
    let mut map = limiter.lock().await;
    let now = Instant::now();

    if map.len() > 2000 {
        map.retain(|_, ts| {
            ts.retain(|t| now.duration_since(*t) < LOGIN_RATE_LIMIT_WINDOW);
            !ts.is_empty()
        });
    }

    let entry = map.entry(ip.to_string()).or_default();
    entry.retain(|t| now.duration_since(*t) < LOGIN_RATE_LIMIT_WINDOW);
    if entry.len() >= LOGIN_RATE_LIMIT_MAX {
        return false;
    }
    entry.push(now);
    true
}

pub fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Validates either a PostgreSQL admin_sessions Bearer token or the static ADMIN_TOKEN fallback.
pub async fn verify_admin_request(state: &AppState, headers: &HeaderMap) -> Option<String> {
    let token = extract_bearer(headers)?;

    if let Some(static_tok) = state.admin_token.as_deref() {
        if !static_tok.is_empty() && token == static_tok {
            return Some("admin-token".to_string());
        }
    }

    let row = sqlx::query(
        "SELECT u.username
         FROM admin_sessions s
         JOIN admin_users u ON u.id = s.user_id
         WHERE s.token = $1 AND s.expires_at > NOW()",
    )
    .bind(token)
    .fetch_optional(&state.db)
    .await
    .ok()??;

    row.try_get("username").ok()
}

pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, (StatusCode, Json<AuthError>)> {
    let ip = extract_client_ip(&headers);
    if !check_login_rate_limit(&state.login_rate_limiter, &ip).await {
        crate::logs::record_log(
            &state.db,
            "auth.login.rate_limited",
            payload.username.trim(),
            &ip,
            "Terlalu banyak percobaan login (rate limited)",
        )
        .await;
        return Err(err(
            StatusCode::TOO_MANY_REQUESTS,
            "Terlalu banyak percobaan login. Coba lagi dalam 15 menit.",
        ));
    }

    let username = payload.username.trim().to_lowercase();
    let password = payload.password;

    if username.is_empty() || password.is_empty() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Username dan password wajib diisi.",
        ));
    }

    let row = sqlx::query(
        "SELECT id, username, password_hash FROM admin_users WHERE username = $1",
    )
    .bind(&username)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memproses login."))?;

    let Some(row) = row else {
        crate::logs::record_log(
            &state.db,
            "auth.login.failed",
            &username,
            &ip,
            "Login gagal: username tidak ditemukan",
        )
        .await;
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "Username atau password salah.",
        ));
    };

    let user_id: i32 = row
        .try_get("id")
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Data user tidak valid."))?;
    let stored_username: String = row.try_get("username").unwrap_or(username);
    let password_hash: String = row.try_get("password_hash").unwrap_or_default();

    if !verify_password(&password, &password_hash) {
        crate::logs::record_log(
            &state.db,
            "auth.login.failed",
            &stored_username,
            &ip,
            "Login gagal: password salah",
        )
        .await;
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "Username atau password salah.",
        ));
    }

    let token = gen_session_token();
    let now = Utc::now();
    let expires_at = now + ChronoDuration::days(SESSION_TTL_DAYS);

    sqlx::query(
        "INSERT INTO admin_sessions (token, user_id, expires_at, created_at)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(&token)
    .bind(user_id)
    .bind(expires_at)
    .bind(now)
    .execute(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuat sesi login."))?;

    crate::logs::record_log(
        &state.db,
        "auth.login.success",
        &stored_username,
        &ip,
        "Admin berhasil login",
    )
    .await;

    Ok(Json(LoginResponse {
        ok: true,
        token,
        username: stored_username,
        expires_at: expires_at.to_rfc3339(),
    }))
}

pub async fn me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<MeResponse>, StatusCode> {
    let Some(token) = extract_bearer(&headers) else {
        return Err(StatusCode::UNAUTHORIZED);
    };

    let row = sqlx::query(
        "SELECT u.username, s.expires_at
         FROM admin_sessions s
         JOIN admin_users u ON u.id = s.user_id
         WHERE s.token = $1 AND s.expires_at > NOW()",
    )
    .bind(token)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(row) = row else {
        return Err(StatusCode::UNAUTHORIZED);
    };

    let username: String = row.try_get("username").unwrap_or_default();
    let expires_at: DateTime<Utc> = row
        .try_get("expires_at")
        .unwrap_or_else(|_| Utc::now());

    Ok(Json(MeResponse {
        authenticated: true,
        username,
        expires_at: expires_at.to_rfc3339(),
    }))
}

pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> StatusCode {
    let ip = extract_client_ip(&headers);
    if let Some(token) = extract_bearer(&headers) {
        let actor = verify_admin_request(&state, &headers)
            .await
            .unwrap_or_else(|| "admin".to_string());
        let _ = sqlx::query("DELETE FROM admin_sessions WHERE token = $1")
            .bind(token)
            .execute(&state.db)
            .await;
        crate::logs::record_log(&state.db, "auth.logout", &actor, &ip, "Admin logout").await;
    }
    StatusCode::NO_CONTENT
}

pub async fn cleanup_expired_sessions(pool: &PgPool) {
    let _ = sqlx::query("DELETE FROM admin_sessions WHERE expires_at <= NOW()")
        .execute(pool)
        .await;
}

fn err(status: StatusCode, msg: &str) -> (StatusCode, Json<AuthError>) {
    (
        status,
        Json(AuthError {
            ok: false,
            error: msg.to_string(),
        }),
    )
}
