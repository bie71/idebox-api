use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgPool, Row};
use std::time::Duration;

use super::{
    default_permissions_for_role, extract_bearer, gen_session_token, verify_password,
    verify_session_user, SESSION_TTL_DAYS,
};
use crate::{
    error::{action_err, ActionError},
    helpers::client_ip,
    rate_limit,
    AppState,
};

const LOGIN_RATE_LIMIT_MAX: usize = 10;
const LOGIN_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(15 * 60);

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
    pub role: String,
    pub permissions: Value,
    pub expires_at: String,
}

#[derive(Serialize)]
pub struct MeResponse {
    pub authenticated: bool,
    pub username: String,
    pub role: String,
    pub permissions: Value,
    pub expires_at: String,
}

pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, (StatusCode, Json<ActionError>)> {
    let ip = client_ip(&headers);
    if !rate_limit::allow(&state.login_rate_limiter, &ip, LOGIN_RATE_LIMIT_WINDOW, LOGIN_RATE_LIMIT_MAX).await {
        crate::logs::record_log(
            &state.db,
            "auth.login.rate_limited",
            payload.username.trim(),
            &ip,
            "Terlalu banyak percobaan login (rate limited)",
        )
        .await;
        return Err(action_err(
            StatusCode::TOO_MANY_REQUESTS,
            "Terlalu banyak percobaan login. Coba lagi dalam 15 menit.",
        ));
    }

    let username = payload.username.trim().to_lowercase();
    let password = payload.password;

    if username.is_empty() || password.is_empty() {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Username dan password wajib diisi.",
        ));
    }

    let row = sqlx::query(
        "SELECT id, username, password_hash, role, permissions
         FROM admin_users
         WHERE username = $1",
    )
    .bind(&username)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memproses login."))?;

    let Some(row) = row else {
        crate::logs::record_log(
            &state.db,
            "auth.login.failed",
            &username,
            &ip,
            "Login gagal: username tidak ditemukan",
        )
        .await;
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Username atau password salah.",
        ));
    };

    let user_id: i32 = row
        .try_get("id")
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Data user tidak valid."))?;
    let stored_username: String = row.try_get("username").unwrap_or(username);
    let password_hash: String = row.try_get("password_hash").unwrap_or_default();
    let role: String = row
        .try_get("role")
        .unwrap_or_else(|_| "admin".to_string());
    let permissions: Value = if role == "admin" {
        default_permissions_for_role("admin")
    } else {
        row.try_get("permissions")
            .unwrap_or_else(|_| default_permissions_for_role(&role))
    };

    if !verify_password(&password, &password_hash) {
        crate::logs::record_log(
            &state.db,
            "auth.login.failed",
            &stored_username,
            &ip,
            "Login gagal: password salah",
        )
        .await;
        return Err(action_err(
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
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuat sesi login."))?;

    crate::logs::record_log(
        &state.db,
        "auth.login.success",
        &stored_username,
        &ip,
        &format!("Berhasil login (role: {role})"),
    )
    .await;

    Ok(Json(LoginResponse {
        ok: true,
        token,
        username: stored_username,
        role,
        permissions,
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
        "SELECT u.username, u.role, u.permissions, s.expires_at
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
    let role: String = row
        .try_get("role")
        .unwrap_or_else(|_| "admin".to_string());
    let permissions: Value = if role == "admin" {
        default_permissions_for_role("admin")
    } else {
        row.try_get("permissions")
            .unwrap_or_else(|_| default_permissions_for_role(&role))
    };
    let expires_at: DateTime<Utc> = row
        .try_get("expires_at")
        .unwrap_or_else(|_| Utc::now());

    Ok(Json(MeResponse {
        authenticated: true,
        username,
        role,
        permissions,
        expires_at: expires_at.to_rfc3339(),
    }))
}

pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> StatusCode {
    let ip = client_ip(&headers);
    if let Some(token) = extract_bearer(&headers) {
        let actor = verify_session_user(&state, &headers)
            .await
            .map(|u| u.username)
            .unwrap_or_else(|| "user".to_string());
        let _ = sqlx::query("DELETE FROM admin_sessions WHERE token = $1")
            .bind(token)
            .execute(&state.db)
            .await;
        crate::logs::record_log(&state.db, "auth.logout", &actor, &ip, "Logout").await;
    }
    StatusCode::NO_CONTENT
}

pub async fn cleanup_expired_sessions(pool: &PgPool) {
    let _ = sqlx::query("DELETE FROM admin_sessions WHERE expires_at <= NOW()")
        .execute(pool)
        .await;
}

