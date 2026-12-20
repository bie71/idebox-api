use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

pub struct LocalMediaRow {
    pub seq: i64,
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub struct MediaConfigRow {
    pub value_cipher: String,
    pub updated_by: Option<String>,
    pub updated_at: Option<DateTime<Utc>>,
}

fn map_local_row(row: &sqlx::postgres::PgRow) -> LocalMediaRow {
    LocalMediaRow {
        seq: row.try_get("seq").unwrap_or(0),
        id: row.try_get("id").unwrap_or_default(),
        name: row.try_get("name").unwrap_or_default(),
        mime_type: row.try_get("mime_type").unwrap_or_default(),
        size_bytes: row.try_get("size_bytes").unwrap_or(0),
        created_at: row.try_get("created_at").unwrap_or_else(|_| Utc::now()),
        updated_at: row.try_get("updated_at").unwrap_or_else(|_| Utc::now()),
    }
}

pub async fn list_local_media(
    pool: &PgPool,
    search: &str,
    cursor: Option<i64>,
    limit: i64,
) -> Result<Vec<LocalMediaRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT seq, id, name, mime_type, size_bytes, created_at, updated_at
         FROM media_objects
         WHERE ($1::text = '' OR name ILIKE '%' || $1 || '%')
           AND ($2::bigint IS NULL OR seq < $2)
         ORDER BY seq DESC
         LIMIT $3",
    )
    .bind(search)
    .bind(cursor)
    .bind(limit + 1)
    .fetch_all(pool)
    .await?;

    Ok(rows.iter().map(map_local_row).collect())
}

pub async fn update_media_name(
    pool: &PgPool,
    id: &str,
    name: &str,
) -> Result<Option<LocalMediaRow>, sqlx::Error> {
    let row = sqlx::query(
        "UPDATE media_objects
         SET name = $2, updated_at = NOW()
         WHERE id = $1
         RETURNING id, name, mime_type, size_bytes, created_at, updated_at",
    )
    .bind(id)
    .bind(name)
    .fetch_optional(pool)
    .await?;
    Ok(row.as_ref().map(map_local_row))
}

pub async fn get_media_by_id(
    pool: &PgPool,
    id: &str,
) -> Result<Option<LocalMediaRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, name, mime_type, size_bytes, created_at, updated_at
         FROM media_objects WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.as_ref().map(map_local_row))
}

pub async fn insert_media_object(
    pool: &PgPool,
    id: &str,
    name: &str,
    object_key: &str,
    mime_type: &str,
    size_bytes: i64,
    is_public: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO media_objects (id, name, object_key, mime_type, size_bytes, is_public)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(name)
    .bind(object_key)
    .bind(mime_type)
    .bind(size_bytes)
    .bind(is_public)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn delete_media_object(pool: &PgPool, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM media_objects WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn get_playground_media_visibility(
    pool: &PgPool,
    drive_file_id: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT visibility FROM playground_media WHERE drive_file_id = $1")
        .bind(drive_file_id)
        .fetch_optional(pool)
        .await
}

pub async fn get_media_config_row(
    pool: &PgPool,
    key: &str,
) -> Result<Option<MediaConfigRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT value_cipher, updated_by, updated_at FROM media_config WHERE key = $1",
    )
    .bind(key)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| MediaConfigRow {
        value_cipher: row.try_get("value_cipher").unwrap_or_default(),
        updated_by: row.try_get("updated_by").ok(),
        updated_at: row.try_get("updated_at").ok(),
    }))
}

pub async fn upsert_media_config(
    pool: &PgPool,
    key: &str,
    value_cipher: &str,
    updated_by: &str,
    updated_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO media_config (key, value_cipher, updated_by, updated_at)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (key) DO UPDATE
         SET value_cipher = EXCLUDED.value_cipher,
             updated_by = EXCLUDED.updated_by,
             updated_at = EXCLUDED.updated_at",
    )
    .bind(key)
    .bind(value_cipher)
    .bind(updated_by)
    .bind(updated_at)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn delete_media_config(pool: &PgPool, key: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM media_config WHERE key = $1")
        .bind(key)
        .execute(pool)
        .await
        .map(|_| ())
}
