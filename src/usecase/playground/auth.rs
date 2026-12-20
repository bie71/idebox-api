use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde_json::Value;
use std::time::Duration;

use crate::{
    constant::playground::SESSION_TTL_DAYS,
    helper::client_ip,
    model::{
        error::{action_err, ActionError},
        playground::{
            auth::{
                GoogleAuthConfigResponse, GoogleAuthRequest, GoogleAuthResponse,
                GoogleMeResponse, LocalLoginRequest, LocalRegisterRequest,
            },
            common::PlaygroundUserInfo,
        },
    },
    repository::playground::auth::{self as auth_repo, UserAuthRow},
    usecase::playground::common::{
        gen_session_token, normalize_display_name, sanitize_avatar_url, sanitize_plain_text,
        verify_playground_user,
    },
    AppState,
};

pub fn google_auth_config(state: &AppState) -> Json<GoogleAuthConfigResponse> {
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

    auth_repo::create_session(&state.db, &token, user_id, expires_at, now)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuat sesi login."))?;

    Ok((token, expires_at))
}

fn user_info_from_row(
    row: &auth_repo::UserAuthRow,
    fallback_email: &str,
    fallback_name: &str,
    fallback_created_at: DateTime<Utc>,
) -> PlaygroundUserInfo {
    let created_at = row.created_at.unwrap_or(fallback_created_at);
    PlaygroundUserInfo {
        id: row.id.unwrap_or(0),
        email: row
            .email
            .clone()
            .unwrap_or_else(|| fallback_email.to_string()),
        email_visibility: row
            .email_visibility
            .clone()
            .unwrap_or_else(|| "private".to_string()),
        name: row
            .name
            .clone()
            .unwrap_or_else(|| fallback_name.to_string()),
        avatar_url: row.avatar_url.clone().unwrap_or_default(),
        status: row
            .status
            .clone()
            .unwrap_or_else(|| "active".to_string()),
        created_at: created_at.to_rfc3339(),
    }
}

pub async fn local_register(
    state: &AppState,
    headers: &HeaderMap,
    payload: LocalRegisterRequest,
) -> Result<Json<GoogleAuthResponse>, (StatusCode, Json<ActionError>)> {
    ensure_local_auth_enabled(state)?;
    let ip = client_ip(headers);
    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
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

    let password_hash = crate::usecase::auth::hash_password(password)
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memproses password."))?;

    let local_sub = format!("local:{email}");
    let row = auth_repo::insert_local_user(&state.db, &local_sub, &email, &name, &password_hash)
        .await
        .map_err(|e| {
            tracing::error!("local register failed: {e}");
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal mendaftarkan akun lokal.",
            )
        })?;

    let Some(row) = row else {
        return Err(action_err(
            StatusCode::CONFLICT,
            "Email sudah terdaftar. Silakan gunakan email lain atau login.",
        ));
    };

    let user_id: i32 = row.id.unwrap_or(0);
    let (token, expires_at) = create_playground_session(state, user_id).await?;
    let user = user_info_from_row(&row, &email, &name, Utc::now());

    crate::service::audit::record_log(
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
    state: &AppState,
    headers: &HeaderMap,
    payload: LocalLoginRequest,
) -> Result<Json<GoogleAuthResponse>, (StatusCode, Json<ActionError>)> {
    ensure_local_auth_enabled(state)?;
    let ip = client_ip(headers);
    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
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
    let row = auth_repo::find_user_by_email_for_login(&state.db, &email)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memverifikasi akun."))?;

    let Some(row) = row else {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Email atau password salah.",
        ));
    };
    let password_hash: String = row.password_hash.clone();
    if password_hash.is_empty() {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Akun ini tidak memiliki password lokal. Gunakan login Google.",
        ));
    }

    if !crate::usecase::auth::verify_password(&payload.password, &password_hash) {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Email atau password salah.",
        ));
    }

    let status: String = row
        .status
        .clone()
        .unwrap_or_else(|| "active".to_string());
    if status != "active" {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Akun Anda telah dinonaktifkan oleh administrator.",
        ));
    }

    let user_id: i32 = row.id.unwrap_or(0);
    let _ = auth_repo::update_last_login(&state.db, user_id).await;
    let (token, expires_at) = create_playground_session(state, user_id).await?;
    let user = user_info_from_row(&UserAuthRow::from(&row), &email, "Local User", Utc::now());

    crate::service::audit::record_log(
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
    state: &AppState,
    headers: &HeaderMap,
    payload: GoogleAuthRequest,
) -> Result<Json<GoogleAuthResponse>, (StatusCode, Json<ActionError>)> {
    let Some(expected_client_id) = state.google_oauth_client_id.as_deref() else {
        return Err(action_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google Sign-In belum dikonfigurasi di server (GOOGLE_OAUTH_CLIENT_ID).",
        ));
    };

    let ip = client_ip(headers);
    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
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
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Google ID token tidak valid.",
        ));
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
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Issuer Google token tidak valid.",
        ));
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

    let row = auth_repo::upsert_google_user(&state.db, sub, &email, &name, &avatar_url)
        .await
        .map_err(|e| {
            tracing::error!("upsert playground_user failed: {e}");
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menyimpan profil pengguna.",
            )
        })?;

    let user_id: i32 = row.id.unwrap_or(0);
    let status: String = row
        .status
        .clone()
        .unwrap_or_else(|| "active".to_string());
    if status != "active" {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Akun Anda telah dinonaktifkan oleh administrator.",
        ));
    }

    let token = gen_session_token();
    let now = Utc::now();
    let expires_at = now + ChronoDuration::days(SESSION_TTL_DAYS);

    auth_repo::create_session(&state.db, &token, user_id, expires_at, now)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuat sesi login."))?;

    let created_at: DateTime<Utc> = row.created_at.unwrap_or(now);
    let user = PlaygroundUserInfo {
        id: user_id,
        email: row.email.clone().unwrap_or(email),
        email_visibility: row
            .email_visibility
            .clone()
            .unwrap_or_else(|| "private".to_string()),
        name: row.name.clone().unwrap_or(name),
        avatar_url: row.avatar_url.clone().unwrap_or(avatar_url),
        status,
        created_at: created_at.to_rfc3339(),
    };

    crate::service::audit::record_log(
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
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Json<GoogleMeResponse>, StatusCode> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    Ok(Json(GoogleMeResponse {
        authenticated: true,
        user,
    }))
}

pub async fn google_logout(state: &AppState, headers: &HeaderMap) -> StatusCode {
    if let Some(token) = crate::usecase::auth::extract_bearer(headers) {
        if token.starts_with("pg_") {
            let _ = auth_repo::delete_session_by_token(&state.db, token).await;
        }
    }
    StatusCode::NO_CONTENT
}
