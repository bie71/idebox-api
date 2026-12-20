use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

pub struct WebhookRequestRow {
    pub id: String,
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers_json: String,
    pub body: String,
    pub remote_ip: String,
    pub created_at: DateTime<Utc>,
}

pub struct NewWebhookRequest<'a> {
    pub id: &'a str,
    pub bin_id: &'a str,
    pub method: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    pub headers_json: &'a str,
    pub body: &'a str,
    pub remote_ip: &'a str,
    pub created_at: DateTime<Utc>,
}

pub async fn insert_bin(pool: &PgPool, id: &str, created_at: DateTime<Utc>) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO webhook_bins (id, created_at) VALUES ($1, $2)")
        .bind(id)
        .bind(created_at)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn ensure_bin(pool: &PgPool, id: &str, created_at: DateTime<Utc>) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO webhook_bins (id, created_at) VALUES ($1, $2) ON CONFLICT (id) DO NOTHING")
        .bind(id)
        .bind(created_at)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn insert_request(pool: &PgPool, req: &NewWebhookRequest<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO webhook_requests (id, bin_id, method, path, query, headers_json, body, remote_ip, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(req.id)
    .bind(req.bin_id)
    .bind(req.method)
    .bind(req.path)
    .bind(req.query)
    .bind(req.headers_json)
    .bind(req.body)
    .bind(req.remote_ip)
    .bind(req.created_at)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn prune_bin_requests(pool: &PgPool, bin_id: &str, keep: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM webhook_requests
         WHERE bin_id = $1
           AND id NOT IN (
             SELECT id FROM webhook_requests
             WHERE bin_id = $1
             ORDER BY created_at DESC
             LIMIT $2
           )",
    )
    .bind(bin_id)
    .bind(keep)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn list_requests(
    pool: &PgPool,
    bin_id: &str,
    cursor_ts: Option<i64>,
    cursor_id: Option<String>,
    limit: i64,
) -> Result<Vec<WebhookRequestRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, method, path, query, headers_json, body, remote_ip, created_at
         FROM webhook_requests
         WHERE bin_id = $1
           AND ($2::bigint IS NULL OR (created_at, id) < (to_timestamp($2::double precision / 1000000.0), $3::text))
         ORDER BY created_at DESC, id DESC
         LIMIT $4",
    )
    .bind(bin_id)
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| WebhookRequestRow {
            id: row.try_get("id").unwrap_or_default(),
            method: row.try_get("method").unwrap_or_default(),
            path: row.try_get("path").unwrap_or_default(),
            query: row.try_get("query").unwrap_or_default(),
            headers_json: row.try_get("headers_json").unwrap_or_default(),
            body: row.try_get("body").unwrap_or_default(),
            remote_ip: row.try_get("remote_ip").unwrap_or_default(),
            created_at: row.try_get("created_at").unwrap_or_else(|_| Utc::now()),
        })
        .collect())
}

pub async fn clear_requests(pool: &PgPool, bin_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM webhook_requests WHERE bin_id = $1")
        .bind(bin_id)
        .execute(pool)
        .await
        .map(|_| ())
}
