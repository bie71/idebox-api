use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde_json::Value;
use sqlx::PgPool;

use crate::{
    constant::auth::{
        LIST_USERS_DEFAULT_LIMIT, LIST_USERS_MAX_LIMIT, LOGIN_RATE_LIMIT_MAX,
        LOGIN_RATE_LIMIT_WINDOW, PASSWORD_MAX_LEN, PASSWORD_MIN_LEN, SESSION_TTL_DAYS,
        USERNAME_MAX_LEN, USERNAME_MIN_LEN,
    },
    helper::{
        client_ip,
        pagination::{clamp_limit, parse_i32_cursor, PageMeta},
    },
    infrastructure::rate_limit,
    model::{
        auth::{
            default_permissions_for_role, AuthUser, CreateUserRequest, ListUsersQuery,
            ListUsersResponse, LoginRequest, LoginResponse, MeResponse, UpdateUserRequest,
            UserItem,
        },
        error::{action_err, ActionError},
    },
    repository::auth as auth_repo,
    service::audit::record_log,
    AppState,
};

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

fn gen_session_token() -> String {
    crate::helper::random_alphanumeric(64)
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

    let row = auth_repo::find_session_user(&state.db, token).await.ok()??;

    let role: String = row.role.unwrap_or_else(|| "admin".to_string());
    let perms: Value = row
        .permissions
        .unwrap_or_else(|| default_permissions_for_role(&role));

    Some(AuthUser {
        id: row.id.unwrap_or(0),
        username: row.username.unwrap_or_default(),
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

pub async fn seed_admin_user(pool: &PgPool, username: &str, password: &str) {
    let uname = username.trim().to_lowercase();
    if uname.is_empty() || password.len() < PASSWORD_MIN_LEN {
        tracing::warn!("ADMIN_USERNAME or ADMIN_PASSWORD too short; skipping admin seed");
        return;
    }

    let existing = auth_repo::find_user_exists(pool, &uname).await;

    match existing {
        Ok(Some(_)) => {
            tracing::info!("admin user '{uname}' already exists in PostgreSQL");
        }
        Ok(None) => match hash_password(password) {
            Ok(hash) => {
                let perms = default_permissions_for_role("admin");
                match auth_repo::insert_admin_user(pool, &uname, &hash, "admin", &perms).await {
                    Ok(_) => tracing::info!("seeded admin user '{uname}' in PostgreSQL"),
                    Err(e) => tracing::error!("failed to seed admin user '{uname}': {e}"),
                }
            }
            Err(e) => tracing::error!("failed to hash admin password: {e}"),
        },
        Err(e) => tracing::error!("failed checking admin_users table: {e}"),
    }
}

pub async fn cleanup_expired_sessions(pool: &PgPool) {
    let _ = auth_repo::delete_expired_sessions(pool).await;
}

pub async fn login(
    state: &AppState,
    headers: &HeaderMap,
    payload: LoginRequest,
) -> Result<Json<LoginResponse>, (StatusCode, Json<ActionError>)> {
    let ip = client_ip(headers);
    if !rate_limit::allow(
        &state.login_rate_limiter,
        &ip,
        LOGIN_RATE_LIMIT_WINDOW,
        LOGIN_RATE_LIMIT_MAX,
    )
    .await
    {
        record_log(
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

    let row = auth_repo::find_user_for_login(&state.db, &username)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memproses login."))?;

    let Some(row) = row else {
        record_log(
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

    let Some(user_id) = row.id else {
        return Err(action_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Data user tidak valid.",
        ));
    };
    let stored_username: String = row.username.unwrap_or(username);
    let password_hash: String = row.password_hash.unwrap_or_default();
    let role: String = row.role.unwrap_or_else(|| "admin".to_string());
    let permissions: Value = if role == "admin" {
        default_permissions_for_role("admin")
    } else {
        row.permissions
            .unwrap_or_else(|| default_permissions_for_role(&role))
    };

    if !verify_password(&password, &password_hash) {
        record_log(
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

    auth_repo::insert_session(&state.db, &token, user_id, expires_at, now)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuat sesi login."))?;

    record_log(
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
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Json<MeResponse>, StatusCode> {
    let Some(token) = extract_bearer(headers) else {
        return Err(StatusCode::UNAUTHORIZED);
    };

    let row = auth_repo::find_session_detail(&state.db, token)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(row) = row else {
        return Err(StatusCode::UNAUTHORIZED);
    };

    let username: String = row.username.unwrap_or_default();
    let role: String = row.role.unwrap_or_else(|| "admin".to_string());
    let permissions: Value = if role == "admin" {
        default_permissions_for_role("admin")
    } else {
        row.permissions
            .unwrap_or_else(|| default_permissions_for_role(&role))
    };
    let expires_at: DateTime<Utc> = row.expires_at.unwrap_or_else(Utc::now);

    Ok(Json(MeResponse {
        authenticated: true,
        username,
        role,
        permissions,
        expires_at: expires_at.to_rfc3339(),
    }))
}

pub async fn logout(state: &AppState, headers: &HeaderMap) -> StatusCode {
    let ip = client_ip(headers);
    if let Some(token) = extract_bearer(headers) {
        let actor = verify_session_user(state, headers)
            .await
            .map(|u| u.username)
            .unwrap_or_else(|| "user".to_string());
        let _ = auth_repo::delete_session(&state.db, token).await;
        record_log(&state.db, "auth.logout", &actor, &ip, "Logout").await;
    }
    StatusCode::NO_CONTENT
}

pub async fn list_users(
    state: &AppState,
    headers: &HeaderMap,
    query: ListUsersQuery,
) -> Result<Json<ListUsersResponse>, StatusCode> {
    if verify_admin_request(state, headers).await.is_none() {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let limit = clamp_limit(
        query.limit,
        LIST_USERS_DEFAULT_LIMIT,
        LIST_USERS_MAX_LIMIT,
    );
    let cursor = parse_i32_cursor(query.cursor.as_deref());

    let rows = auth_repo::list_users(&state.db, cursor, limit + 1)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();

    let mut users = Vec::with_capacity(page_rows.len());
    for row in page_rows {
        let role: String = row.role.unwrap_or_else(|| "admin".to_string());
        let permissions: Value = if role == "admin" {
            default_permissions_for_role("admin")
        } else {
            row.permissions
                .unwrap_or_else(|| default_permissions_for_role(&role))
        };
        let created_at: DateTime<Utc> = row.created_at.unwrap_or_else(Utc::now);
        users.push(UserItem {
            id: row.id.unwrap_or(0),
            username: row.username.unwrap_or_default(),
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
    let meta = PageMeta::new(users.len(), limit, has_more, next_cursor);

    Ok(Json(ListUsersResponse { meta, users }))
}

pub async fn create_user(
    state: &AppState,
    headers: &HeaderMap,
    payload: CreateUserRequest,
) -> Result<(StatusCode, Json<UserItem>), (StatusCode, Json<ActionError>)> {
    let Some(admin_actor) = verify_admin_request(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let username = payload.username.trim().to_lowercase();
    if username.len() < USERNAME_MIN_LEN
        || username.len() > USERNAME_MAX_LEN
        || !username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Username harus 3–32 karakter (huruf, angka, ., -, _).",
        ));
    }

    if payload.password.len() < PASSWORD_MIN_LEN || payload.password.len() > PASSWORD_MAX_LEN {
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
    let id = auth_repo::create_user(
        &state.db,
        &username,
        &password_hash,
        &role,
        &permissions,
        now,
    )
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(db_err) = &e {
            if db_err.code().as_deref() == Some("23505") {
                return action_err(StatusCode::CONFLICT, "Username sudah digunakan.");
            }
        }
        action_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal membuat user baru.",
        )
    })?;

    let ip = client_ip(headers);
    record_log(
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
    state: &AppState,
    headers: &HeaderMap,
    id: i32,
    payload: UpdateUserRequest,
) -> Result<Json<UserItem>, (StatusCode, Json<ActionError>)> {
    let Some(admin_user) = verify_session_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    if admin_user.role != "admin" {
        return Err(action_err(StatusCode::FORBIDDEN, "Akses khusus admin."));
    }

    let existing = auth_repo::find_user_by_id(&state.db, id)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal mengambil data user.",
            )
        })?;

    let Some(existing) = existing else {
        return Err(action_err(StatusCode::NOT_FOUND, "User tidak ditemukan."));
    };

    let username: String = existing.username.unwrap_or_default();
    let current_role: String = existing.role.unwrap_or_else(|| "admin".to_string());
    let current_perms: Value = existing
        .permissions
        .unwrap_or_else(|| default_permissions_for_role(&current_role));
    let created_at: DateTime<Utc> = existing.created_at.unwrap_or_else(Utc::now);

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
            if new_pass.len() < PASSWORD_MIN_LEN || new_pass.len() > PASSWORD_MAX_LEN {
                return Err(action_err(
                    StatusCode::BAD_REQUEST,
                    "Password baru minimal 6 karakter.",
                ));
            }
            let hash = hash_password(new_pass).map_err(|_| {
                action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal hash password.")
            })?;
            auth_repo::update_user_with_password(&state.db, id, &new_role, &new_perms, &hash)
                .await
                .map_err(|_| {
                    action_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Gagal memperbarui user.",
                    )
                })?;
        } else {
            auth_repo::update_user(&state.db, id, &new_role, &new_perms)
                .await
                .map_err(|_| {
                    action_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Gagal memperbarui user.",
                    )
                })?;
        }
    } else {
        auth_repo::update_user(&state.db, id, &new_role, &new_perms)
            .await
            .map_err(|_| {
                action_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Gagal memperbarui user.",
                )
            })?;
    }

    let ip = client_ip(headers);
    record_log(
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
    state: &AppState,
    headers: &HeaderMap,
    id: i32,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    let Some(admin_user) = verify_session_user(state, headers).await else {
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

    let deleted = auth_repo::delete_user(&state.db, id)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghapus user."))?;

    let Some(uname) = deleted else {
        return Err(action_err(StatusCode::NOT_FOUND, "User tidak ditemukan."));
    };

    let ip = client_ip(headers);
    record_log(
        &state.db,
        "users.deleted",
        &admin_user.username,
        &ip,
        &format!("Menghapus user '{uname}'"),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}
