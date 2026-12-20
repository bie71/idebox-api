use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

pub struct UserAuthRow {
    pub id: Option<i32>,
    pub email: Option<String>,
    pub email_visibility: Option<String>,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub status: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
}

pub struct LoginUserRow {
    pub id: Option<i32>,
    pub email: Option<String>,
    pub email_visibility: Option<String>,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub status: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub password_hash: String,
}

impl From<&LoginUserRow> for UserAuthRow {
    fn from(row: &LoginUserRow) -> Self {
        Self {
            id: row.id,
            email: row.email.clone(),
            email_visibility: row.email_visibility.clone(),
            name: row.name.clone(),
            avatar_url: row.avatar_url.clone(),
            status: row.status.clone(),
            created_at: row.created_at,
        }
    }
}

fn map_auth_row(row: &sqlx::postgres::PgRow) -> UserAuthRow {
    UserAuthRow {
        id: row.try_get("id").ok(),
        email: row.try_get("email").ok(),
        email_visibility: row.try_get("email_visibility").ok(),
        name: row.try_get("name").ok(),
        avatar_url: row.try_get("avatar_url").ok(),
        status: row.try_get("status").ok(),
        created_at: row.try_get("created_at").ok(),
    }
}

pub async fn create_session(
    pool: &PgPool,
    token: &str,
    user_id: i32,
    expires_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO playground_sessions (token, user_id, expires_at, created_at)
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

pub async fn insert_local_user(
    pool: &PgPool,
    google_sub: &str,
    email: &str,
    name: &str,
    password_hash: &str,
) -> Result<Option<UserAuthRow>, sqlx::Error> {
    let row = sqlx::query(
        "INSERT INTO playground_users (google_sub, email, name, password_hash, last_login_at)
         VALUES ($1, $2, $3, $4, NOW())
         ON CONFLICT DO NOTHING
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(google_sub)
    .bind(email)
    .bind(name)
    .bind(password_hash)
    .fetch_optional(pool)
    .await?;

    Ok(row.as_ref().map(map_auth_row))
}

pub async fn find_user_by_email_for_login(
    pool: &PgPool,
    email: &str,
) -> Result<Option<LoginUserRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, email, email_visibility, name, avatar_url, status, created_at, password_hash
         FROM playground_users
         WHERE email = $1",
    )
    .bind(email)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|row| LoginUserRow {
        id: row.try_get("id").ok(),
        email: row.try_get("email").ok(),
        email_visibility: row.try_get("email_visibility").ok(),
        name: row.try_get("name").ok(),
        avatar_url: row.try_get("avatar_url").ok(),
        status: row.try_get("status").ok(),
        created_at: row.try_get("created_at").ok(),
        password_hash: row.try_get("password_hash").unwrap_or_default(),
    }))
}

pub async fn update_last_login(pool: &PgPool, user_id: i32) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE playground_users SET last_login_at = NOW() WHERE id = $1")
        .bind(user_id)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn upsert_google_user(
    pool: &PgPool,
    sub: &str,
    email: &str,
    name: &str,
    avatar_url: &str,
) -> Result<UserAuthRow, sqlx::Error> {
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
    .bind(email)
    .bind(name)
    .bind(avatar_url)
    .fetch_one(pool)
    .await?;

    Ok(map_auth_row(&row))
}

pub async fn delete_session_by_token(pool: &PgPool, token: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM playground_sessions WHERE token = $1")
        .bind(token)
        .execute(pool)
        .await
        .map(|_| ())
}
