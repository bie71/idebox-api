use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

pub struct MediaOwnerRow {
    pub user_id: i32,
    pub visibility: String,
}

pub struct UpdatedAvatarRow {
    pub id: Option<i32>,
    pub email: Option<String>,
    pub email_visibility: Option<String>,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub status: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
}

pub async fn count_daily_uploads(pool: &PgPool, user_id: i32) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM playground_media
         WHERE user_id = $1 AND created_at > NOW() - INTERVAL '24 hours'",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn insert_media(
    pool: &PgPool,
    drive_file_id: &str,
    user_id: i32,
    mime_type: &str,
    size_bytes: i64,
    visibility: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO playground_media (drive_file_id, user_id, mime_type, size_bytes, visibility)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(drive_file_id)
    .bind(user_id)
    .bind(mime_type)
    .bind(size_bytes)
    .bind(visibility)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn insert_avatar_media(
    pool: &PgPool,
    drive_file_id: &str,
    user_id: i32,
    mime_type: &str,
    size_bytes: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO playground_media (drive_file_id, user_id, mime_type, size_bytes, attached_post_id, visibility)
         VALUES ($1, $2, $3, $4, 0, 'public')",
    )
    .bind(drive_file_id)
    .bind(user_id)
    .bind(mime_type)
    .bind(size_bytes)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn find_media_owner(
    pool: &PgPool,
    drive_file_id: &str,
) -> Result<Option<MediaOwnerRow>, sqlx::Error> {
    let row = sqlx::query("SELECT user_id, visibility FROM playground_media WHERE drive_file_id = $1")
        .bind(drive_file_id)
        .fetch_optional(pool)
        .await?;

    Ok(row.map(|r| MediaOwnerRow {
        user_id: r.try_get("user_id").unwrap_or(0),
        visibility: r
            .try_get("visibility")
            .unwrap_or_else(|_| "public".to_string()),
    }))
}

pub async fn find_avatar_file_id(pool: &PgPool, user_id: i32) -> String {
    sqlx::query_scalar("SELECT avatar_file_id FROM playground_users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

pub async fn update_avatar(
    pool: &PgPool,
    user_id: i32,
    avatar_url: &str,
    drive_file_id: &str,
) -> Result<Option<UpdatedAvatarRow>, sqlx::Error> {
    let row = sqlx::query(
        "UPDATE playground_users
         SET avatar_url = $1, avatar_file_id = $2, custom_avatar = TRUE
         WHERE id = $3 AND status = 'active'
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(avatar_url)
    .bind(drive_file_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| UpdatedAvatarRow {
        id: r.try_get("id").ok(),
        email: r.try_get("email").ok(),
        email_visibility: r.try_get("email_visibility").ok(),
        name: r.try_get("name").ok(),
        avatar_url: r.try_get("avatar_url").ok(),
        status: r.try_get("status").ok(),
        created_at: r.try_get("created_at").ok(),
    }))
}

pub async fn delete_media_by_file_id(pool: &PgPool, drive_file_id: &str) {
    let _ = sqlx::query("DELETE FROM playground_media WHERE drive_file_id = $1")
        .bind(drive_file_id)
        .execute(pool)
        .await;
}
