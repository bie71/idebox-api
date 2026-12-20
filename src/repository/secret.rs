use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

pub struct SecretMetaRow {
    pub id: String,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

pub struct BurnSecretRow {
    pub id: String,
    pub ciphertext: String,
    pub iv: String,
    pub created_at: DateTime<Utc>,
}

#[allow(dead_code)]
pub enum SecretMetaError {
    Query(sqlx::Error),
    Corrupt,
}

#[allow(dead_code)]
pub enum BurnSecretError {
    Query(sqlx::Error),
    Corrupt,
}

pub async fn insert_secret(
    pool: &PgPool,
    id: &str,
    ciphertext: &str,
    iv: &str,
    expires_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO burn_secrets (id, ciphertext, iv, expires_at, created_at)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(ciphertext)
    .bind(iv)
    .bind(expires_at)
    .bind(created_at)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn find_active_secret_meta(
    pool: &PgPool,
    id: &str,
) -> Result<Option<SecretMetaRow>, SecretMetaError> {
    let row = sqlx::query(
        "SELECT id, expires_at, created_at
         FROM burn_secrets
         WHERE id = $1 AND expires_at > NOW()",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(SecretMetaError::Query)?;

    let Some(row) = row else {
        return Ok(None);
    };

    let expires_at: DateTime<Utc> = row.try_get("expires_at").map_err(|_| SecretMetaError::Corrupt)?;
    let created_at: DateTime<Utc> = row.try_get("created_at").map_err(|_| SecretMetaError::Corrupt)?;

    Ok(Some(SecretMetaRow {
        id: row.try_get("id").unwrap_or_else(|_| id.to_string()),
        expires_at,
        created_at,
    }))
}

pub async fn delete_and_fetch_secret(
    pool: &PgPool,
    id: &str,
) -> Result<Option<BurnSecretRow>, BurnSecretError> {
    let row = sqlx::query(
        "DELETE FROM burn_secrets
         WHERE id = $1 AND expires_at > NOW()
         RETURNING id, ciphertext, iv, created_at",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(BurnSecretError::Query)?;

    let Some(row) = row else {
        return Ok(None);
    };

    let created_at: DateTime<Utc> = row.try_get("created_at").map_err(|_| BurnSecretError::Corrupt)?;

    Ok(Some(BurnSecretRow {
        id: row.try_get("id").unwrap_or_else(|_| id.to_string()),
        ciphertext: row.try_get("ciphertext").unwrap_or_default(),
        iv: row.try_get("iv").unwrap_or_default(),
        created_at,
    }))
}

pub async fn delete_expired_secrets(pool: &PgPool) -> Result<u64, sqlx::Error> {
    sqlx::query("DELETE FROM burn_secrets WHERE expires_at <= NOW()")
        .execute(pool)
        .await
        .map(|res| res.rows_affected())
}
