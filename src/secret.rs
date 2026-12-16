use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use rand::{distributions::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::AppState;

const MAX_CIPHERTEXT_LEN: usize = 96 * 1024;
const MIN_TTL_SECONDS: i64 = 60;
const MAX_TTL_SECONDS: i64 = 7 * 24 * 3600;
const DEFAULT_TTL_SECONDS: i64 = 3600;

#[derive(Deserialize)]
pub struct CreateSecretRequest {
    pub ciphertext: String,
    pub iv: String,
    pub ttl_seconds: Option<i64>,
}

#[derive(Serialize)]
pub struct CreateSecretResponse {
    pub id: String,
    pub expires_at: String,
    pub ttl_seconds: i64,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct SecretMetaResponse {
    pub id: String,
    pub exists: bool,
    pub expires_at: String,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct BurnSecretResponse {
    pub id: String,
    pub ciphertext: String,
    pub iv: String,
    pub created_at: String,
    pub burned: bool,
}

#[derive(Serialize)]
pub struct SecretError {
    pub error: String,
}

fn gen_secret_id() -> String {
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(14)
        .map(char::from)
        .collect()
}

pub async fn create_secret(
    State(state): State<AppState>,
    Json(payload): Json<CreateSecretRequest>,
) -> Result<(StatusCode, Json<CreateSecretResponse>), (StatusCode, Json<SecretError>)> {
    let ciphertext = payload.ciphertext.trim();
    let iv = payload.iv.trim();

    if ciphertext.is_empty() || ciphertext.len() > MAX_CIPHERTEXT_LEN {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Ciphertext tidak boleh kosong dan maksimal 96 KB.",
        ));
    }
    if iv.len() < 8 || iv.len() > 128 {
        return Err(err(StatusCode::BAD_REQUEST, "Format IV tidak valid."));
    }

    let ttl_seconds = payload
        .ttl_seconds
        .unwrap_or(DEFAULT_TTL_SECONDS)
        .clamp(MIN_TTL_SECONDS, MAX_TTL_SECONDS);

    let now = Utc::now();
    let expires_at = now + ChronoDuration::seconds(ttl_seconds);
    let id = gen_secret_id();

    sqlx::query(
        "INSERT INTO burn_secrets (id, ciphertext, iv, expires_at, created_at)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(&id)
    .bind(ciphertext)
    .bind(iv)
    .bind(expires_at)
    .bind(now)
    .execute(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("failed to save burn secret: {e}");
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal menyimpan secret ke database.",
        )
    })?;

    Ok((
        StatusCode::CREATED,
        Json(CreateSecretResponse {
            id: id.clone(),
            expires_at: expires_at.to_rfc3339(),
            ttl_seconds,
            created_at: now.to_rfc3339(),
        }),
    ))
    .map(|resp| {
        let pool = state.db.clone();
        let detail = format!("Burn-after-reading secret #{id} dibuat (TTL {ttl_seconds}s)");
        tokio::spawn(async move {
            crate::logs::record_log(&pool, "secret.created", "anonymous", "-", &detail).await;
        });
        resp
    })
}

/// Checks if a secret exists and is still valid WITHOUT burning it.
/// Prevents chat link-preview crawlers from consuming one-time secrets.
pub async fn secret_meta(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SecretMetaResponse>, (StatusCode, Json<SecretError>)> {
    let row = sqlx::query(
        "SELECT id, expires_at, created_at
         FROM burn_secrets
         WHERE id = $1 AND expires_at > NOW()",
    )
    .bind(&id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa secret."))?;

    let Some(row) = row else {
        return Err(err(
            StatusCode::NOT_FOUND,
            "Secret tidak ditemukan, sudah dibaca, atau telah kadaluarsa.",
        ));
    };

    let expires_at: DateTime<Utc> = row
        .try_get("expires_at")
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Data secret rusak."))?;
    let created_at: DateTime<Utc> = row
        .try_get("created_at")
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Data secret rusak."))?;

    Ok(Json(SecretMetaResponse {
        id: row.try_get("id").unwrap_or(id),
        exists: true,
        expires_at: expires_at.to_rfc3339(),
        created_at: created_at.to_rfc3339(),
    }))
}

/// Atomically deletes and returns the secret in one PostgreSQL query.
pub async fn burn_secret(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<BurnSecretResponse>, (StatusCode, Json<SecretError>)> {
    let row = sqlx::query(
        "DELETE FROM burn_secrets
         WHERE id = $1 AND expires_at > NOW()
         RETURNING id, ciphertext, iv, created_at",
    )
    .bind(&id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuka secret."))?;

    let Some(row) = row else {
        return Err(err(
            StatusCode::NOT_FOUND,
            "Secret tidak ditemukan, sudah dibaca, atau telah kadaluarsa.",
        ));
    };

    let created_at: DateTime<Utc> = row
        .try_get("created_at")
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Data secret rusak."))?;

    let burned_id: String = row.try_get("id").unwrap_or(id);
    crate::logs::record_log(
        &state.db,
        "secret.burned",
        "anonymous",
        "-",
        &format!("Secret #{burned_id} dibuka dan dihancurkan permanen"),
    )
    .await;

    Ok(Json(BurnSecretResponse {
        id: burned_id,
        ciphertext: row.try_get("ciphertext").unwrap_or_default(),
        iv: row.try_get("iv").unwrap_or_default(),
        created_at: created_at.to_rfc3339(),
        burned: true,
    }))
}

pub async fn cleanup_expired_secrets(pool: &sqlx::PgPool) {
    match sqlx::query("DELETE FROM burn_secrets WHERE expires_at <= NOW()")
        .execute(pool)
        .await
    {
        Ok(res) if res.rows_affected() > 0 => {
            tracing::info!("cleaned up {} expired burn_secrets", res.rows_affected());
        }
        Err(e) => {
            tracing::warn!("failed cleaning up expired burn_secrets: {e}");
        }
        _ => {}
    }
}

fn err(status: StatusCode, msg: &str) -> (StatusCode, Json<SecretError>) {
    (
        status,
        Json(SecretError {
            error: msg.to_string(),
        }),
    )
}
