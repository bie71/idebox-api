use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgPool, Row};

pub struct LoginUserRow {
    pub id: Option<i32>,
    pub username: Option<String>,
    pub password_hash: Option<String>,
    pub role: Option<String>,
    pub permissions: Option<Value>,
}

pub struct SessionUserRow {
    pub id: Option<i32>,
    pub username: Option<String>,
    pub role: Option<String>,
    pub permissions: Option<Value>,
}

pub struct SessionDetailRow {
    pub username: Option<String>,
    pub role: Option<String>,
    pub permissions: Option<Value>,
    pub expires_at: Option<DateTime<Utc>>,
}

pub struct UserRow {
    pub id: Option<i32>,
    pub username: Option<String>,
    pub role: Option<String>,
    pub permissions: Option<Value>,
    pub created_at: Option<DateTime<Utc>>,
}

pub async fn find_user_for_login(
    pool: &PgPool,
    username: &str,
) -> Result<Option<LoginUserRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, username, password_hash, role, permissions
         FROM admin_users
         WHERE username = $1",
    )
    .bind(username)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|row| LoginUserRow {
        id: row.try_get("id").ok(),
        username: row.try_get("username").ok(),
        password_hash: row.try_get("password_hash").ok(),
        role: row.try_get("role").ok(),
        permissions: row.try_get("permissions").ok(),
    }))
}

pub async fn insert_session(
    pool: &PgPool,
    token: &str,
    user_id: i32,
    expires_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO admin_sessions (token, user_id, expires_at, created_at)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(token)
    .bind(user_id)
    .bind(expires_at)
    .bind(created_at)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn find_session_user(
    pool: &PgPool,
    token: &str,
) -> Result<Option<SessionUserRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT u.id, u.username, u.role, u.permissions
         FROM admin_sessions s
         JOIN admin_users u ON u.id = s.user_id
         WHERE s.token = $1 AND s.expires_at > NOW()",
    )
    .bind(token)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|row| SessionUserRow {
        id: row.try_get("id").ok(),
        username: row.try_get("username").ok(),
        role: row.try_get("role").ok(),
        permissions: row.try_get("permissions").ok(),
    }))
}

pub async fn find_session_detail(
    pool: &PgPool,
    token: &str,
) -> Result<Option<SessionDetailRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT u.username, u.role, u.permissions, s.expires_at
         FROM admin_sessions s
         JOIN admin_users u ON u.id = s.user_id
         WHERE s.token = $1 AND s.expires_at > NOW()",
    )
    .bind(token)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|row| SessionDetailRow {
        username: row.try_get("username").ok(),
        role: row.try_get("role").ok(),
        permissions: row.try_get("permissions").ok(),
        expires_at: row.try_get("expires_at").ok(),
    }))
}

pub async fn delete_session(pool: &PgPool, token: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM admin_sessions WHERE token = $1")
        .bind(token)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn delete_expired_sessions(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM admin_sessions WHERE expires_at <= NOW()")
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn find_user_exists(pool: &PgPool, username: &str) -> Result<Option<()>, sqlx::Error> {
    let row = sqlx::query("SELECT id FROM admin_users WHERE username = $1")
        .bind(username)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|_| ()))
}

pub async fn insert_admin_user(
    pool: &PgPool,
    username: &str,
    password_hash: &str,
    role: &str,
    permissions: &Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO admin_users (username, password_hash, role, permissions)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(username)
    .bind(password_hash)
    .bind(role)
    .bind(permissions)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn list_users(
    pool: &PgPool,
    cursor: Option<i32>,
    limit_plus_one: i64,
) -> Result<Vec<UserRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, username, role, permissions, created_at
         FROM admin_users
         WHERE ($1::int IS NULL OR id > $1)
         ORDER BY id ASC
         LIMIT $2",
    )
    .bind(cursor)
    .bind(limit_plus_one)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| UserRow {
            id: row.try_get("id").ok(),
            username: row.try_get("username").ok(),
            role: row.try_get("role").ok(),
            permissions: row.try_get("permissions").ok(),
            created_at: row.try_get("created_at").ok(),
        })
        .collect())
}

pub async fn create_user(
    pool: &PgPool,
    username: &str,
    password_hash: &str,
    role: &str,
    permissions: &Value,
    created_at: DateTime<Utc>,
) -> Result<i32, sqlx::Error> {
    let row = sqlx::query(
        "INSERT INTO admin_users (username, password_hash, role, permissions, created_at)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING id",
    )
    .bind(username)
    .bind(password_hash)
    .bind(role)
    .bind(permissions)
    .bind(created_at)
    .fetch_one(pool)
    .await?;

    Ok(row.try_get("id").unwrap_or(0))
}

pub async fn find_user_by_id(pool: &PgPool, id: i32) -> Result<Option<UserRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, username, role, permissions, created_at FROM admin_users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|row| UserRow {
        id: row.try_get("id").ok(),
        username: row.try_get("username").ok(),
        role: row.try_get("role").ok(),
        permissions: row.try_get("permissions").ok(),
        created_at: row.try_get("created_at").ok(),
    }))
}

pub async fn update_user_with_password(
    pool: &PgPool,
    id: i32,
    role: &str,
    permissions: &Value,
    password_hash: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE admin_users SET role = $1, permissions = $2, password_hash = $3 WHERE id = $4",
    )
    .bind(role)
    .bind(permissions)
    .bind(password_hash)
    .bind(id)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn update_user(
    pool: &PgPool,
    id: i32,
    role: &str,
    permissions: &Value,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE admin_users SET role = $1, permissions = $2 WHERE id = $3")
        .bind(role)
        .bind(permissions)
        .bind(id)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn delete_user(pool: &PgPool, id: i32) -> Result<Option<String>, sqlx::Error> {
    let row = sqlx::query("DELETE FROM admin_users WHERE id = $1 RETURNING username")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| r.try_get("username").unwrap_or_default()))
}
