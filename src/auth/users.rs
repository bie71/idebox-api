use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgPool, Row};

use super::{
    default_mock_role, default_permissions_for_role, hash_password, normalize_role,
    verify_admin_request, verify_session_user,
};
use crate::{
    error::{action_err, ActionError},
    helpers::client_ip,
    AppState,
};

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
) -> Result<(StatusCode, Json<UserItem>), (StatusCode, Json<ActionError>)> {
    let Some(admin_actor) = verify_admin_request(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let username = payload.username.trim().to_lowercase();
    if username.len() < 3
        || username.len() > 32
        || !username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Username harus 3–32 karakter (huruf, angka, ., -, _).",
        ));
    }

    if payload.password.len() < 6 || payload.password.len() > 128 {
        return Err(action_err(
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
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal hash password."))?;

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
                return action_err(StatusCode::CONFLICT, "Username sudah digunakan.");
            }
        }
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuat user baru.")
    })?;

    let id: i32 = row.try_get("id").unwrap_or(0);
    let ip = client_ip(&headers);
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
) -> Result<Json<UserItem>, (StatusCode, Json<ActionError>)> {
    let Some(admin_user) = verify_session_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    if admin_user.role != "admin" {
        return Err(action_err(StatusCode::FORBIDDEN, "Akses khusus admin."));
    }

    let existing = sqlx::query(
        "SELECT id, username, role, permissions, created_at FROM admin_users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal mengambil data user."))?;

    let Some(existing) = existing else {
        return Err(action_err(StatusCode::NOT_FOUND, "User tidak ditemukan."));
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
        return Err(action_err(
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
                return Err(action_err(
                    StatusCode::BAD_REQUEST,
                    "Password baru minimal 6 karakter.",
                ));
            }
            let hash = hash_password(new_pass)
                .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal hash password."))?;
            sqlx::query(
                "UPDATE admin_users SET role = $1, permissions = $2, password_hash = $3 WHERE id = $4",
            )
            .bind(&new_role)
            .bind(&new_perms)
            .bind(&hash)
            .bind(id)
            .execute(&state.db)
            .await
            .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui user."))?;
        } else {
            sqlx::query("UPDATE admin_users SET role = $1, permissions = $2 WHERE id = $3")
                .bind(&new_role)
                .bind(&new_perms)
                .bind(id)
                .execute(&state.db)
                .await
                .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui user."))?;
        }
    } else {
        sqlx::query("UPDATE admin_users SET role = $1, permissions = $2 WHERE id = $3")
            .bind(&new_role)
            .bind(&new_perms)
            .bind(id)
            .execute(&state.db)
            .await
            .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui user."))?;
    }

    let ip = client_ip(&headers);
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
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    let Some(admin_user) = verify_session_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    if admin_user.role != "admin" {
        return Err(action_err(StatusCode::FORBIDDEN, "Akses khusus admin."));
    }
    if admin_user.id == id {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Tidak dapat menghapus akun sendiri.",
        ));
    }

    let deleted = sqlx::query("DELETE FROM admin_users WHERE id = $1 RETURNING username")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghapus user."))?;

    let Some(row) = deleted else {
        return Err(action_err(StatusCode::NOT_FOUND, "User tidak ditemukan."));
    };

    let uname: String = row.try_get("username").unwrap_or_default();
    let ip = client_ip(&headers);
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

