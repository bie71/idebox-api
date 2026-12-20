use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

pub struct ShortStatsRow {
    pub code: String,
    pub target_url: String,
    pub clicks: i64,
    pub created_at: DateTime<Utc>,
    pub last_clicked_at: Option<DateTime<Utc>>,
}

pub async fn insert_short(
    pool: &PgPool,
    code: &str,
    target_url: &str,
    created_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO short_links (code, target_url, clicks, created_at) VALUES ($1, $2, 0, $3)",
    )
    .bind(code)
    .bind(target_url)
    .bind(created_at)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn increment_click(
    pool: &PgPool,
    code: &str,
    now: DateTime<Utc>,
) -> Result<Option<String>, sqlx::Error> {
    let row = sqlx::query(
        "UPDATE short_links
         SET clicks = clicks + 1, last_clicked_at = $2
         WHERE code = $1
         RETURNING target_url",
    )
    .bind(code)
    .bind(now)
    .fetch_optional(pool)
    .await?;

    match row {
        Some(row) => Ok(Some(row.try_get("target_url")?)),
        None => Ok(None),
    }
}

pub async fn find_short_stats(
    pool: &PgPool,
    code: &str,
) -> Result<Option<ShortStatsRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT code, target_url, clicks, created_at, last_clicked_at
         FROM short_links
         WHERE code = $1",
    )
    .bind(code)
    .fetch_optional(pool)
    .await?;

    match row {
        Some(row) => {
            let created_at: DateTime<Utc> = row.try_get("created_at")?;
            let last_clicked_at: Option<DateTime<Utc>> = row.try_get("last_clicked_at")?;
            Ok(Some(ShortStatsRow {
                code: row.try_get("code").unwrap_or_default(),
                target_url: row.try_get("target_url").unwrap_or_default(),
                clicks: row.try_get("clicks").unwrap_or(0),
                created_at,
                last_clicked_at,
            }))
        }
        None => Ok(None),
    }
}
