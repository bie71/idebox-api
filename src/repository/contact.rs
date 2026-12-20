use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

pub struct NewContactMessage<'a> {
    pub id: &'a str,
    pub nama: &'a str,
    pub email: &'a str,
    pub telepon: &'a str,
    pub pesan: &'a str,
    pub remote_ip: &'a str,
    pub user_agent: &'a str,
    pub created_at: DateTime<Utc>,
}

pub struct ContactMessageRow {
    pub id: String,
    pub nama: String,
    pub email: String,
    pub telepon: String,
    pub pesan: String,
    pub remote_ip: String,
    pub telegram_sent: bool,
    pub created_at: DateTime<Utc>,
}

pub async fn insert_contact_message(
    pool: &PgPool,
    msg: &NewContactMessage<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO contact_messages (id, nama, email, telepon, pesan, remote_ip, user_agent, telegram_sent, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, FALSE, $8)",
    )
    .bind(msg.id)
    .bind(msg.nama)
    .bind(msg.email)
    .bind(msg.telepon)
    .bind(msg.pesan)
    .bind(msg.remote_ip)
    .bind(msg.user_agent)
    .bind(msg.created_at)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn mark_telegram_sent(pool: &PgPool, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE contact_messages SET telegram_sent = TRUE WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn list_contact_messages(
    pool: &PgPool,
    cursor_ts: Option<i64>,
    cursor_id: Option<String>,
    limit: i64,
) -> Result<Vec<ContactMessageRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, nama, email, telepon, pesan, remote_ip, telegram_sent, created_at
         FROM contact_messages
         WHERE ($1::bigint IS NULL OR (created_at, id) < (to_timestamp($1::double precision / 1000000.0), $2::text))
         ORDER BY created_at DESC, id DESC
         LIMIT $3",
    )
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| ContactMessageRow {
            id: row.try_get("id").unwrap_or_default(),
            nama: row.try_get("nama").unwrap_or_default(),
            email: row.try_get("email").unwrap_or_default(),
            telepon: row.try_get("telepon").unwrap_or_default(),
            pesan: row.try_get("pesan").unwrap_or_default(),
            remote_ip: row.try_get("remote_ip").unwrap_or_default(),
            telegram_sent: row.try_get("telegram_sent").unwrap_or(false),
            created_at: row.try_get("created_at").unwrap_or_else(|_| Utc::now()),
        })
        .collect())
}

pub async fn delete_contact_message(pool: &PgPool, id: &str) -> Result<u64, sqlx::Error> {
    sqlx::query("DELETE FROM contact_messages WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .map(|res| res.rows_affected())
}
