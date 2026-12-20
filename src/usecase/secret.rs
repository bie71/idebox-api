use axum::{http::StatusCode, Json};
use chrono::{Duration as ChronoDuration, Utc};

use crate::{
    constant::secret::{
        DEFAULT_TTL_SECONDS, MAX_CIPHERTEXT_LEN, MAX_TTL_SECONDS, MIN_TTL_SECONDS, SECRET_ID_LEN,
    },
    helper::random_alphanumeric,
    model::error::{api_err, ApiError},
    model::secret::{
        BurnSecretResponse, CreateSecretRequest, CreateSecretResponse, SecretMetaResponse,
    },
    repository::secret as secret_repo,
    repository::secret::{BurnSecretError, SecretMetaError},
    AppState,
};

pub async fn create_secret(
    state: &AppState,
    payload: CreateSecretRequest,
) -> Result<(StatusCode, Json<CreateSecretResponse>), (StatusCode, Json<ApiError>)> {
    let ciphertext = payload.ciphertext.trim();
    let iv = payload.iv.trim();

    if ciphertext.is_empty() || ciphertext.len() > MAX_CIPHERTEXT_LEN {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "Ciphertext tidak boleh kosong dan maksimal 96 KB.",
        ));
    }
    if iv.len() < 8 || iv.len() > 128 {
        return Err(api_err(StatusCode::BAD_REQUEST, "Format IV tidak valid."));
    }

    let ttl_seconds = payload
        .ttl_seconds
        .unwrap_or(DEFAULT_TTL_SECONDS)
        .clamp(MIN_TTL_SECONDS, MAX_TTL_SECONDS);

    let now = Utc::now();
    let expires_at = now + ChronoDuration::seconds(ttl_seconds);
    let id = random_alphanumeric(SECRET_ID_LEN);

    secret_repo::insert_secret(&state.db, &id, ciphertext, iv, expires_at, now)
        .await
        .map_err(|e| {
            tracing::error!("failed to save burn secret: {e}");
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menyimpan secret ke database.",
            )
        })?;

    let pool = state.db.clone();
    let detail = format!("Burn-after-reading secret #{id} dibuat (TTL {ttl_seconds}s)");
    tokio::spawn(async move {
        crate::service::audit::record_log(&pool, "secret.created", "anonymous", "-", &detail).await;
    });

    Ok((
        StatusCode::CREATED,
        Json(CreateSecretResponse {
            expires_at: expires_at.to_rfc3339(),
            ttl_seconds,
            created_at: now.to_rfc3339(),
            id,
        }),
    ))
}

/// Checks if a secret exists and is still valid WITHOUT burning it.
/// Prevents chat link-preview crawlers from consuming one-time secrets.
pub async fn secret_meta(
    state: &AppState,
    id: String,
) -> Result<Json<SecretMetaResponse>, (StatusCode, Json<ApiError>)> {
    let row = secret_repo::find_active_secret_meta(&state.db, &id)
        .await
        .map_err(|e| match e {
            SecretMetaError::Query(_) => {
                api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa secret.")
            }
            SecretMetaError::Corrupt => {
                api_err(StatusCode::INTERNAL_SERVER_ERROR, "Data secret rusak.")
            }
        })?;

    let Some(row) = row else {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            "Secret tidak ditemukan, sudah dibaca, atau telah kadaluarsa.",
        ));
    };

    Ok(Json(SecretMetaResponse {
        id: row.id,
        exists: true,
        expires_at: row.expires_at.to_rfc3339(),
        created_at: row.created_at.to_rfc3339(),
    }))
}

/// Atomically deletes and returns the secret in one PostgreSQL query.
pub async fn burn_secret(
    state: &AppState,
    id: String,
) -> Result<Json<BurnSecretResponse>, (StatusCode, Json<ApiError>)> {
    let row = secret_repo::delete_and_fetch_secret(&state.db, &id)
        .await
        .map_err(|e| match e {
            BurnSecretError::Query(_) => {
                api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuka secret.")
            }
            BurnSecretError::Corrupt => {
                api_err(StatusCode::INTERNAL_SERVER_ERROR, "Data secret rusak.")
            }
        })?;

    let Some(row) = row else {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            "Secret tidak ditemukan, sudah dibaca, atau telah kadaluarsa.",
        ));
    };

    let burned_id = row.id;
    crate::service::audit::record_log(
        &state.db,
        "secret.burned",
        "anonymous",
        "-",
        &format!("Secret #{burned_id} dibuka dan dihancurkan permanen"),
    )
    .await;

    Ok(Json(BurnSecretResponse {
        id: burned_id,
        ciphertext: row.ciphertext,
        iv: row.iv,
        created_at: row.created_at.to_rfc3339(),
        burned: true,
    }))
}

pub async fn cleanup_expired_secrets(pool: &sqlx::PgPool) {
    match secret_repo::delete_expired_secrets(pool).await {
        Ok(affected) if affected > 0 => {
            tracing::info!("cleaned up {affected} expired burn_secrets");
        }
        Err(e) => {
            tracing::warn!("failed cleaning up expired burn_secrets: {e}");
        }
        _ => {}
    }
}
