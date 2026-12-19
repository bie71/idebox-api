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

use crate::{
    error::{action_err, ActionError},
    helpers::client_ip,
    AppState,
};
use super::*;


#[derive(Serialize)]
pub struct GoogleAuthConfigResponse {
    pub configured: bool,
    pub client_id: Option<String>,
    pub local_enabled: bool,
}


#[derive(Deserialize)]
pub struct GoogleAuthRequest {
    pub id_token: String,
}


#[derive(Deserialize)]
pub struct LocalRegisterRequest {
    pub name: String,
    pub email: String,
    pub password: String,
}


#[derive(Deserialize)]
pub struct LocalLoginRequest {
    pub email: String,
    pub password: String,
}


#[derive(Serialize)]
pub struct GoogleAuthResponse {
    pub ok: bool,
    pub token: String,
    pub expires_at: String,
    pub user: PlaygroundUserInfo,
}


#[derive(Serialize)]
pub struct GoogleMeResponse {
    pub authenticated: bool,
    pub user: PlaygroundUserInfo,
}


pub async fn cleanup_expired_sessions(pool: &PgPool) {
    if let Err(e) = sqlx::query("DELETE FROM playground_sessions WHERE expires_at <= NOW()")
        .execute(pool)
        .await
    {
        tracing::warn!("failed cleaning expired playground_sessions: {e}");
    }
}


pub async fn verify_playground_user(
    state: &AppState,
    headers: &HeaderMap,
) -> Option<PlaygroundUserInfo> {
    let token = crate::auth::extract_bearer(headers)?;
    if !token.starts_with("pg_") {
        return None;
    }

    let row = sqlx::query(
        "SELECT u.id, u.email, u.email_visibility, u.name, u.avatar_url, u.status, u.created_at
         FROM playground_sessions s
         JOIN playground_users u ON u.id = s.user_id
         WHERE s.token = $1 AND s.expires_at > NOW()",
    )
    .bind(token)
    .fetch_optional(&state.db)
    .await
    .ok()??;

    let status: String = row.try_get("status").unwrap_or_default();
    if status != "active" {
        return None;
    }

    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    Some(PlaygroundUserInfo {
        id: row.try_get("id").unwrap_or(0),
        email: row.try_get("email").unwrap_or_default(),
        email_visibility: row
            .try_get("email_visibility")
            .unwrap_or_else(|_| "private".to_string()),
        name: row.try_get("name").unwrap_or_default(),
        avatar_url: row.try_get("avatar_url").unwrap_or_default(),
        status,
        created_at: created_at.to_rfc3339(),
    })
}


pub async fn google_auth_config(State(state): State<AppState>) -> Json<GoogleAuthConfigResponse> {
    Json(GoogleAuthConfigResponse {
        configured: state.google_oauth_client_id.is_some(),
        client_id: state.google_oauth_client_id.clone(),
        local_enabled: state.local_auth_enabled,
    })
}


fn ensure_local_auth_enabled(state: &AppState) -> Result<(), (StatusCode, Json<ActionError>)> {
    if state.local_auth_enabled {
        Ok(())
    } else {
        Err(action_err(
            StatusCode::FORBIDDEN,
            "Login lokal dinonaktifkan. Aktifkan LOCAL_AUTH_ENABLED=true hanya untuk lingkungan lokal.",
        ))
    }
}


fn normalize_local_email(raw: &str) -> Result<String, (StatusCode, Json<ActionError>)> {
    let email = raw.trim().to_lowercase();
    if email.len() < 5 || email.len() > 254 || !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
        return Err(action_err(StatusCode::BAD_REQUEST, "Email tidak valid."));
    }
    Ok(email)
}


async fn create_playground_session(
    state: &AppState,
    user_id: i32,
) -> Result<(String, DateTime<Utc>), (StatusCode, Json<ActionError>)> {
    let token = gen_session_token();
    let now = Utc::now();
    let expires_at = now + ChronoDuration::days(SESSION_TTL_DAYS);

    sqlx::query(
        "INSERT INTO playground_sessions (token, user_id, expires_at, created_at)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(&token)
    .bind(user_id)
    .bind(expires_at)
    .bind(now)
    .execute(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuat sesi login."))?;

    Ok((token, expires_at))
}


fn user_info_from_row(
    row: &sqlx::postgres::PgRow,
    fallback_email: &str,
    fallback_name: &str,
    fallback_created_at: DateTime<Utc>,
) -> PlaygroundUserInfo {
    let created_at: DateTime<Utc> = row
        .try_get("created_at")
        .unwrap_or(fallback_created_at);
    PlaygroundUserInfo {
        id: row.try_get("id").unwrap_or(0),
        email: row.try_get("email").unwrap_or_else(|_| fallback_email.to_string()),
        email_visibility: row
            .try_get("email_visibility")
            .unwrap_or_else(|_| "private".to_string()),
        name: row.try_get("name").unwrap_or_else(|_| fallback_name.to_string()),
        avatar_url: row.try_get("avatar_url").unwrap_or_default(),
        status: row
            .try_get("status")
            .unwrap_or_else(|_| "active".to_string()),
        created_at: created_at.to_rfc3339(),
    }
}


pub async fn local_register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LocalRegisterRequest>,
) -> Result<Json<GoogleAuthResponse>, (StatusCode, Json<ActionError>)> {
    ensure_local_auth_enabled(&state)?;
    let ip = client_ip(&headers);
    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("local-register:ip:{ip}"),
        Duration::from_secs(900),
        10,
        None,
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let email = normalize_local_email(&payload.email)?;
    let name = normalize_display_name(&payload.name)
        .map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;
    let password = payload.password.as_str();
    if password.chars().count() < 6 || password.chars().count() > 128 {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Password harus 6 sampai 128 karakter.",
        ));
    }

    let password_hash = crate::auth::hash_password(password)
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memproses password."))?;

    let local_sub = format!("local:{email}");
    let row = sqlx::query(
        "INSERT INTO playground_users (google_sub, email, name, password_hash, last_login_at)
         VALUES ($1, $2, $3, $4, NOW())
         ON CONFLICT DO NOTHING
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(&local_sub)
    .bind(&email)
    .bind(&name)
    .bind(&password_hash)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("local register failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal mendaftarkan akun lokal.")
    })?;

    let Some(row) = row else {
        return Err(action_err(
            StatusCode::CONFLICT,
            "Email sudah terdaftar. Silakan gunakan email lain atau login.",
        ));
    };

    let user_id: i32 = row.try_get("id").unwrap_or(0);
    let (token, expires_at) = create_playground_session(&state, user_id).await?;
    let user = user_info_from_row(&row, &email, &name, Utc::now());

    crate::logs::record_log(
        &state.db,
        "playground.auth.register",
        &user.email,
        &ip,
        "Registrasi akun Playground lokal",
    )
    .await;

    Ok(Json(GoogleAuthResponse {
        ok: true,
        token,
        expires_at: expires_at.to_rfc3339(),
        user,
    }))
}


pub async fn local_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LocalLoginRequest>,
) -> Result<Json<GoogleAuthResponse>, (StatusCode, Json<ActionError>)> {
    ensure_local_auth_enabled(&state)?;
    let ip = client_ip(&headers);
    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("local-login:ip:{ip}"),
        Duration::from_secs(900),
        25,
        None,
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let email = normalize_local_email(&payload.email)?;
    let row = sqlx::query(
        "SELECT id, email, email_visibility, name, avatar_url, status, created_at, password_hash
         FROM playground_users
         WHERE email = $1",
    )
    .bind(&email)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memverifikasi akun."))?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Email atau password salah."));
    };
    let password_hash: String = row.try_get("password_hash").unwrap_or_default();
    if password_hash.is_empty() {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Akun ini tidak memiliki password lokal. Gunakan login Google.",
        ));
    }

    if !crate::auth::verify_password(&payload.password, &password_hash) {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Email atau password salah."));
    }

    let status: String = row.try_get("status").unwrap_or_else(|_| "active".to_string());
    if status != "active" {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Akun Anda telah dinonaktifkan oleh administrator.",
        ));
    }

    let user_id: i32 = row.try_get("id").unwrap_or(0);
    let _ = sqlx::query("UPDATE playground_users SET last_login_at = NOW() WHERE id = $1")
        .bind(user_id)
        .execute(&state.db)
        .await;
    let (token, expires_at) = create_playground_session(&state, user_id).await?;
    let user = user_info_from_row(&row, &email, "Local User", Utc::now());

    crate::logs::record_log(
        &state.db,
        "playground.auth.login",
        &user.email,
        &ip,
        "Login Playground lokal",
    )
    .await;

    Ok(Json(GoogleAuthResponse {
        ok: true,
        token,
        expires_at: expires_at.to_rfc3339(),
        user,
    }))
}


pub async fn google_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<GoogleAuthRequest>,
) -> Result<Json<GoogleAuthResponse>, (StatusCode, Json<ActionError>)> {
    let Some(expected_client_id) = state.google_oauth_client_id.as_deref() else {
        return Err(action_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google Sign-In belum dikonfigurasi di server (GOOGLE_OAUTH_CLIENT_ID).",
        ));
    };

    let ip = client_ip(&headers);
    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("glogin:ip:{ip}"),
        Duration::from_secs(900),
        25,
        None,
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let id_token = payload.id_token.trim();
    if id_token.is_empty() || id_token.len() > 8192 {
        return Err(action_err(StatusCode::BAD_REQUEST, "Google ID token tidak valid."));
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init error"))?;

    let resp = client
        .get("https://oauth2.googleapis.com/tokeninfo")
        .query(&[("id_token", id_token)])
        .send()
        .await
        .map_err(|e| {
            tracing::error!("google tokeninfo request failed: {e}");
            action_err(
                StatusCode::BAD_GATEWAY,
                "Gagal memverifikasi token dengan Google.",
            )
        })?;

    if !resp.status().is_success() {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Token Google tidak valid atau sudah kedaluwarsa.",
        ));
    }

    let info: Value = resp
        .json()
        .await
        .map_err(|_| action_err(StatusCode::BAD_GATEWAY, "Respon Google tidak valid."))?;

    let aud = info.get("aud").and_then(Value::as_str).unwrap_or("");
    if aud != expected_client_id {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Client ID Google token tidak cocok.",
        ));
    }

    let iss = info.get("iss").and_then(Value::as_str).unwrap_or("");
    if !matches!(iss, "accounts.google.com" | "https://accounts.google.com") {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Issuer Google token tidak valid."));
    }

    let email_verified = match info.get("email_verified") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
        _ => false,
    };
    if !email_verified {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Email akun Google harus sudah terverifikasi.",
        ));
    }

    let sub = info
        .get("sub")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| action_err(StatusCode::UNAUTHORIZED, "Google sub tidak ditemukan."))?;

    let email = info
        .get("email")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_lowercase())
        .filter(|s| s.contains('@') && s.len() <= 254)
        .ok_or_else(|| action_err(StatusCode::UNAUTHORIZED, "Email Google tidak valid."))?;

    let raw_name = info
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_else(|| email.split('@').next().unwrap_or("User"));
    let name = sanitize_plain_text(raw_name, 80, true)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Google User".to_string());

    let avatar_url = info
        .get("picture")
        .and_then(Value::as_str)
        .map(sanitize_avatar_url)
        .unwrap_or_default();

    let row = sqlx::query(
        "INSERT INTO playground_users (google_sub, email, name, avatar_url, last_login_at)
         VALUES ($1, $2, $3, $4, NOW())
         ON CONFLICT (google_sub) DO UPDATE
         SET email = EXCLUDED.email,
             name = CASE
               WHEN playground_users.custom_name THEN playground_users.name
               ELSE EXCLUDED.name
             END,
             avatar_url = CASE
               WHEN playground_users.custom_avatar THEN playground_users.avatar_url
               WHEN EXCLUDED.avatar_url <> '' THEN EXCLUDED.avatar_url
               ELSE playground_users.avatar_url
             END,
             last_login_at = NOW()
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(sub)
    .bind(&email)
    .bind(&name)
    .bind(&avatar_url)
    .fetch_one(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("upsert playground_user failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan profil pengguna.")
    })?;

    let user_id: i32 = row.try_get("id").unwrap_or(0);
    let status: String = row.try_get("status").unwrap_or_else(|_| "active".to_string());
    if status != "active" {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Akun Anda telah dinonaktifkan oleh administrator.",
        ));
    }

    let token = gen_session_token();
    let now = Utc::now();
    let expires_at = now + ChronoDuration::days(SESSION_TTL_DAYS);

    sqlx::query(
        "INSERT INTO playground_sessions (token, user_id, expires_at, created_at)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(&token)
    .bind(user_id)
    .bind(expires_at)
    .bind(now)
    .execute(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuat sesi login."))?;

    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or(now);
    let user = PlaygroundUserInfo {
        id: user_id,
        email: row.try_get("email").unwrap_or(email),
        email_visibility: row
            .try_get("email_visibility")
            .unwrap_or_else(|_| "private".to_string()),
        name: row.try_get("name").unwrap_or(name),
        avatar_url: row.try_get("avatar_url").unwrap_or(avatar_url),
        status,
        created_at: created_at.to_rfc3339(),
    };

    crate::logs::record_log(
        &state.db,
        "playground.auth.login",
        &user.email,
        &ip,
        "Login Playground via Google",
    )
    .await;

    Ok(Json(GoogleAuthResponse {
        ok: true,
        token,
        expires_at: expires_at.to_rfc3339(),
        user,
    }))
}


pub async fn google_me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<GoogleMeResponse>, StatusCode> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    Ok(Json(GoogleMeResponse {
        authenticated: true,
        user,
    }))
}


pub async fn google_logout(State(state): State<AppState>, headers: HeaderMap) -> StatusCode {
    if let Some(token) = crate::auth::extract_bearer(&headers) {
        if token.starts_with("pg_") {
            let _ = sqlx::query("DELETE FROM playground_sessions WHERE token = $1")
                .bind(token)
                .execute(&state.db)
                .await;
        }
    }
    StatusCode::NO_CONTENT
}

