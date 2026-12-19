use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use rand::{distributions::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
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

#[derive(Clone)]
pub struct AuthUser {
    pub id: i32,
    pub username: String,
    pub role: String,
    pub permissions: Value,
}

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

#[derive(Serialize)]
pub struct AuthError {
    pub ok: bool,
    pub error: String,
}

#[derive(Serialize)]
pub struct UserItem {
    pub id: i32,
    pub username: String,
    pub role: String,
    pub permissions: Value,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct ListUsersQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct ListUsersResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub users: Vec<UserItem>,
}

#[derive(Deserialize)]
pub struct CreateUserRequest {
    pub username: String,
    pub password: String,
    #[serde(default = "default_mock_role")]
    pub role: String,
    #[serde(default)]
    pub permissions: Option<Value>,
}

#[derive(Deserialize)]
pub struct UpdateUserRequest {
    pub role: Option<String>,
    pub permissions: Option<Value>,
    pub password: Option<String>,
}

fn default_mock_role() -> String {
    "mock_user".to_string()
}

fn default_permissions_for_role(role: &str) -> Value {
    if role == "admin" {
        json!({
            "mock_read": true,
            "mock_edit": true,
            "mock_delete": true,
            "mock_restart": true,
            "mock_logs": true
        })
    } else {
        json!({
            "mock_read": true,
            "mock_edit": true,
            "mock_delete": false,
            "mock_restart": false,
            "mock_logs": true
        })
    }
}

fn normalize_role(raw: &str) -> Result<String, (StatusCode, Json<AuthError>)> {
    let r = raw.trim().to_lowercase();
    match r.as_str() {
        "admin" | "mock_user" => Ok(r),
        _ => Err(err(
            StatusCode::BAD_REQUEST,
            "Role harus 'admin' atau 'mock_user'.",
        )),
    }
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
                let perms = default_permissions_for_role("admin");
                if let Err(e) = sqlx::query(
                    "INSERT INTO admin_users (username, password_hash, role, permissions)
                     VALUES ($1, $2, 'admin', $3)",
                )
                .bind(&uname)
                .bind(&hash)
                .bind(&perms)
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

pub async fn verify_session_user(state: &AppState, headers: &HeaderMap) -> Option<AuthUser> {
    let token = extract_bearer(headers)?;

    if let Some(static_tok) = state.admin_token.as_deref() {
        if !static_tok.is_empty() && token == static_tok {
            return Some(AuthUser {
                id: 0,
                username: "admin-token".to_string(),
                role: "admin".to_string(),
                permissions: default_permissions_for_role("admin"),
            });
        }
    }

    let row = sqlx::query(
        "SELECT u.id, u.username, u.role, u.permissions
         FROM admin_sessions s
         JOIN admin_users u ON u.id = s.user_id
         WHERE s.token = $1 AND s.expires_at > NOW()",
    )
    .bind(token)
    .fetch_optional(&state.db)
    .await
    .ok()??;

    let role: String = row
        .try_get("role")
        .unwrap_or_else(|_| "admin".to_string());
    let perms: Value = row
        .try_get("permissions")
        .unwrap_or_else(|_| default_permissions_for_role(&role));

    Some(AuthUser {
        id: row.try_get("id").unwrap_or(0),
        username: row.try_get("username").unwrap_or_default(),
        role,
        permissions: perms,
    })
}

/// Validates that the caller is an authenticated user with role == 'admin'.
pub async fn verify_admin_request(state: &AppState, headers: &HeaderMap) -> Option<String> {
    let user = verify_session_user(state, headers).await?;
    if user.role == "admin" {
        Some(user.username)
    } else {
        None
    }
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
        "SELECT id, username, password_hash, role, permissions
         FROM admin_users
         WHERE username = $1",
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
    let ip = extract_client_ip(&headers);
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

pub async fn list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListUsersQuery>,
) -> Result<Json<ListUsersResponse>, StatusCode> {
    if verify_admin_request(&state, &headers).await.is_none() {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let limit = crate::pagination::clamp_limit(query.limit, 50, 100);
    let cursor = crate::pagination::parse_i32_cursor(query.cursor.as_deref());

    let rows = sqlx::query(
        "SELECT id, username, role, permissions, created_at
         FROM admin_users
         WHERE ($1::int IS NULL OR id > $1)
         ORDER BY id ASC
         LIMIT $2",
    )
    .bind(cursor)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();

    let mut users = Vec::with_capacity(page_rows.len());
    for row in page_rows {
        let role: String = row.try_get("role").unwrap_or_else(|_| "admin".to_string());
        let permissions: Value = if role == "admin" {
            default_permissions_for_role("admin")
        } else {
            row.try_get("permissions")
                .unwrap_or_else(|_| default_permissions_for_role(&role))
        };
        let created_at: DateTime<Utc> = row
            .try_get("created_at")
            .unwrap_or_else(|_| Utc::now());
        users.push(UserItem {
            id: row.try_get("id").unwrap_or(0),
            username: row.try_get("username").unwrap_or_default(),
            role,
            permissions,
            created_at: created_at.to_rfc3339(),
        });
    }

    let next_cursor = if has_more {
        users.last().map(|u| u.id.to_string())
    } else {
        None
    };
    let meta = crate::pagination::PageMeta::new(users.len(), limit, has_more, next_cursor);

    Ok(Json(ListUsersResponse { meta, users }))
}

pub async fn create_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<CreateUserRequest>,
) -> Result<(StatusCode, Json<UserItem>), (StatusCode, Json<AuthError>)> {
    let Some(admin_actor) = verify_admin_request(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let username = payload.username.trim().to_lowercase();
    if username.len() < 3
        || username.len() > 32
        || !username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Username harus 3–32 karakter (huruf, angka, ., -, _).",
        ));
    }

    if payload.password.len() < 6 || payload.password.len() > 128 {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Password minimal 6 karakter.",
        ));
    }

    let role = normalize_role(&payload.role)?;
    let permissions = if role == "admin" {
        default_permissions_for_role("admin")
    } else {
        payload
            .permissions
            .filter(|v| v.is_object())
            .unwrap_or_else(|| default_permissions_for_role("mock_user"))
    };

    let password_hash = hash_password(&payload.password)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal hash password."))?;

    let now = Utc::now();
    let row = sqlx::query(
        "INSERT INTO admin_users (username, password_hash, role, permissions, created_at)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING id",
    )
    .bind(&username)
    .bind(&password_hash)
    .bind(&role)
    .bind(&permissions)
    .bind(now)
    .fetch_one(&state.db)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(db_err) = &e {
            if db_err.code().as_deref() == Some("23505") {
                return err(StatusCode::CONFLICT, "Username sudah digunakan.");
            }
        }
        err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuat user baru.")
    })?;

    let id: i32 = row.try_get("id").unwrap_or(0);
    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "users.created",
        &admin_actor,
        &ip,
        &format!("Membuat user '{username}' (role: {role})"),
    )
    .await;

    Ok((
        StatusCode::CREATED,
        Json(UserItem {
            id,
            username,
            role,
            permissions,
            created_at: now.to_rfc3339(),
        }),
    ))
}

pub async fn update_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i32>,
    Json(payload): Json<UpdateUserRequest>,
) -> Result<Json<UserItem>, (StatusCode, Json<AuthError>)> {
    let Some(admin_user) = verify_session_user(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    if admin_user.role != "admin" {
        return Err(err(StatusCode::FORBIDDEN, "Akses khusus admin."));
    }

    let existing = sqlx::query(
        "SELECT id, username, role, permissions, created_at FROM admin_users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal mengambil data user."))?;

    let Some(existing) = existing else {
        return Err(err(StatusCode::NOT_FOUND, "User tidak ditemukan."));
    };

    let username: String = existing.try_get("username").unwrap_or_default();
    let current_role: String = existing.try_get("role").unwrap_or_else(|_| "admin".to_string());
    let current_perms: Value = existing
        .try_get("permissions")
        .unwrap_or_else(|_| default_permissions_for_role(&current_role));
    let created_at: DateTime<Utc> = existing
        .try_get("created_at")
        .unwrap_or_else(|_| Utc::now());

    let new_role = match payload.role {
        Some(ref r) => normalize_role(r)?,
        None => current_role,
    };

    // Prevent self-demotion from admin
    if admin_user.id == id && new_role != "admin" {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Tidak dapat menurunkan role akun sendiri.",
        ));
    }

    let new_perms = if new_role == "admin" {
        default_permissions_for_role("admin")
    } else {
        payload
            .permissions
            .filter(|v| v.is_object())
            .unwrap_or(current_perms)
    };

    if let Some(ref new_pass) = payload.password {
        if !new_pass.is_empty() {
            if new_pass.len() < 6 || new_pass.len() > 128 {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "Password baru minimal 6 karakter.",
                ));
            }
            let hash = hash_password(new_pass)
                .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal hash password."))?;
            sqlx::query(
                "UPDATE admin_users SET role = $1, permissions = $2, password_hash = $3 WHERE id = $4",
            )
            .bind(&new_role)
            .bind(&new_perms)
            .bind(&hash)
            .bind(id)
            .execute(&state.db)
            .await
            .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui user."))?;
        } else {
            sqlx::query("UPDATE admin_users SET role = $1, permissions = $2 WHERE id = $3")
                .bind(&new_role)
                .bind(&new_perms)
                .bind(id)
                .execute(&state.db)
                .await
                .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui user."))?;
        }
    } else {
        sqlx::query("UPDATE admin_users SET role = $1, permissions = $2 WHERE id = $3")
            .bind(&new_role)
            .bind(&new_perms)
            .bind(id)
            .execute(&state.db)
            .await
            .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui user."))?;
    }

    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "users.updated",
        &admin_user.username,
        &ip,
        &format!("Memperbarui akses user '{username}' (role: {new_role})"),
    )
    .await;

    Ok(Json(UserItem {
        id,
        username,
        role: new_role,
        permissions: new_perms,
        created_at: created_at.to_rfc3339(),
    }))
}

pub async fn delete_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i32>,
) -> Result<StatusCode, (StatusCode, Json<AuthError>)> {
    let Some(admin_user) = verify_session_user(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    if admin_user.role != "admin" {
        return Err(err(StatusCode::FORBIDDEN, "Akses khusus admin."));
    }
    if admin_user.id == id {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Tidak dapat menghapus akun sendiri.",
        ));
    }

    let deleted = sqlx::query("DELETE FROM admin_users WHERE id = $1 RETURNING username")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghapus user."))?;

    let Some(row) = deleted else {
        return Err(err(StatusCode::NOT_FOUND, "User tidak ditemukan."));
    };

    let uname: String = row.try_get("username").unwrap_or_default();
    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "users.deleted",
        &admin_user.username,
        &ip,
        &format!("Menghapus user '{uname}'"),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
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
