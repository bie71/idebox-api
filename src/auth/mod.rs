use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use serde_json::{json, Value};
use sqlx::Row;

use crate::{
    error::{action_err, ActionError},
    AppState,
};

mod session;
mod users;

pub use session::{cleanup_expired_sessions, login, logout, me};
pub use users::{create_user, delete_user, list_users, seed_admin_user, update_user};

const SESSION_TTL_DAYS: i64 = 7;

#[derive(Clone)]
pub struct AuthUser {
    pub id: i32,
    pub username: String,
    pub role: String,
    pub permissions: Value,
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

fn normalize_role(raw: &str) -> Result<String, (StatusCode, Json<ActionError>)> {
    let r = raw.trim().to_lowercase();
    match r.as_str() {
        "admin" | "mock_user" => Ok(r),
        _ => Err(action_err(
            StatusCode::BAD_REQUEST,
            "Role harus 'admin' atau 'mock_user'.",
        )),
    }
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

pub(super) fn gen_session_token() -> String {
    crate::helpers::random_alphanumeric(64)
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
