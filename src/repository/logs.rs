use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

pub struct ActivityLogRow {
    pub id: i64,
    pub event_type: String,
    pub actor: String,
    pub remote_ip: String,
    pub detail: String,
    pub created_at: DateTime<Utc>,
}

pub async fn insert_log(
    pool: &PgPool,
    event_type: &str,
    actor: &str,
    remote_ip: &str,
    detail: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO activity_logs (event_type, actor, remote_ip, detail)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(event_type)
    .bind(actor)
    .bind(remote_ip)
    .bind(detail)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn prune_logs(pool: &PgPool, keep: i64) {
    let _ = sqlx::query(
        "DELETE FROM activity_logs
         WHERE id NOT IN (
           SELECT id FROM activity_logs ORDER BY created_at DESC, id DESC LIMIT $1
         )",
    )
    .bind(keep)
    .execute(pool)
    .await;
}

pub async fn list_logs(
    pool: &PgPool,
    prefix_pattern: Option<&str>,
    cursor: Option<i64>,
    limit: i64,
) -> Result<Vec<ActivityLogRow>, sqlx::Error> {
    let rows = if let Some(pattern) = prefix_pattern {
        sqlx::query(
            "SELECT id, event_type, actor, remote_ip, detail, created_at
             FROM activity_logs
             WHERE event_type LIKE $1
               AND ($2::bigint IS NULL OR id < $2)
             ORDER BY id DESC
             LIMIT $3",
        )
        .bind(pattern)
        .bind(cursor)
        .bind(limit + 1)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query(
            "SELECT id, event_type, actor, remote_ip, detail, created_at
             FROM activity_logs
             WHERE ($1::bigint IS NULL OR id < $1)
             ORDER BY id DESC
             LIMIT $2",
        )
        .bind(cursor)
        .bind(limit + 1)
        .fetch_all(pool)
        .await?
    };

    Ok(rows
        .into_iter()
        .map(|row| ActivityLogRow {
            id: row.try_get("id").unwrap_or(0),
            event_type: row.try_get("event_type").unwrap_or_default(),
            actor: row.try_get("actor").unwrap_or_default(),
            remote_ip: row.try_get("remote_ip").unwrap_or_default(),
            detail: row.try_get("detail").unwrap_or_default(),
            created_at: row.try_get("created_at").unwrap_or_else(|_| Utc::now()),
        })
        .collect())
}

pub async fn delete_all_logs(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM activity_logs")
        .execute(pool)
        .await
        .map(|_| ())
}
