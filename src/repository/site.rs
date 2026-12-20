use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgPool, Row};

pub struct SiteConfigRow {
    pub value_json: Value,
    pub updated_by: String,
    pub updated_at: DateTime<Utc>,
}

pub async fn find_site_config(
    pool: &PgPool,
    key: &str,
) -> Result<Option<SiteConfigRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT value_json, updated_by, updated_at FROM site_config WHERE key = $1",
    )
    .bind(key)
    .fetch_optional(pool)
    .await?;

    match row {
        Some(row) => {
            let value_json: Value = row.try_get("value_json")?;
            let updated_by: String = row.try_get("updated_by").unwrap_or_default();
            let updated_at: DateTime<Utc> = row
                .try_get("updated_at")
                .unwrap_or_else(|_| Utc::now());
            Ok(Some(SiteConfigRow {
                value_json,
                updated_by,
                updated_at,
            }))
        }
        None => Ok(None),
    }
}

pub async fn upsert_site_config(
    pool: &PgPool,
    key: &str,
    value: &Value,
    updated_by: &str,
    updated_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO site_config (key, value_json, updated_by, updated_at)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (key) DO UPDATE
         SET value_json = EXCLUDED.value_json,
             updated_by = EXCLUDED.updated_by,
             updated_at = EXCLUDED.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(updated_by)
    .bind(updated_at)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn delete_site_config(pool: &PgPool, key: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM site_config WHERE key = $1")
        .bind(key)
        .execute(pool)
        .await
        .map(|_| ())
}
