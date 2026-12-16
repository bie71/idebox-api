use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::Row;

use crate::AppState;

const CONFIG_KEY: &str = "portfolio_main";

#[derive(Serialize)]
pub struct SiteConfigResponse {
    pub configured: bool,
    pub data: Option<Value>,
    pub updated_by: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Serialize)]
pub struct SaveSiteConfigResponse {
    pub ok: bool,
    pub updated_by: String,
    pub updated_at: String,
}

#[derive(Serialize)]
pub struct SiteConfigError {
    pub error: String,
}

fn extract_client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

pub async fn get_site_config(
    State(state): State<AppState>,
) -> Result<Json<SiteConfigResponse>, StatusCode> {
    let row = sqlx::query(
        "SELECT value_json, updated_by, updated_at FROM site_config WHERE key = $1",
    )
    .bind(CONFIG_KEY)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(row) = row else {
        return Ok(Json(SiteConfigResponse {
            configured: false,
            data: None,
            updated_by: None,
            updated_at: None,
        }));
    };

    let value_json: Value = row
        .try_get("value_json")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let updated_by: String = row.try_get("updated_by").unwrap_or_default();
    let updated_at: DateTime<Utc> = row
        .try_get("updated_at")
        .unwrap_or_else(|_| Utc::now());

    Ok(Json(SiteConfigResponse {
        configured: true,
        data: Some(value_json),
        updated_by: Some(updated_by),
        updated_at: Some(updated_at.to_rfc3339()),
    }))
}

pub async fn save_site_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Result<Json<SaveSiteConfigResponse>, (StatusCode, Json<SiteConfigError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if !payload.is_object() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Payload konfigurasi harus berupa JSON object.",
        ));
    }

    let now = Utc::now();
    sqlx::query(
        "INSERT INTO site_config (key, value_json, updated_by, updated_at)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (key) DO UPDATE
         SET value_json = EXCLUDED.value_json,
             updated_by = EXCLUDED.updated_by,
             updated_at = EXCLUDED.updated_at",
    )
    .bind(CONFIG_KEY)
    .bind(&payload)
    .bind(&admin_user)
    .bind(now)
    .execute(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("failed to save site_config: {e}");
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal menyimpan konfigurasi situs ke PostgreSQL.",
        )
    })?;

    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "site.config.updated",
        &admin_user,
        &ip,
        "Konfigurasi konten portofolio diperbarui",
    )
    .await;

    Ok(Json(SaveSiteConfigResponse {
        ok: true,
        updated_by: admin_user,
        updated_at: now.to_rfc3339(),
    }))
}

pub async fn reset_site_config(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> StatusCode {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return StatusCode::UNAUTHORIZED;
    };

    if sqlx::query("DELETE FROM site_config WHERE key = $1")
        .bind(CONFIG_KEY)
        .execute(&state.db)
        .await
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR;
    }

    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "site.config.reset",
        &admin_user,
        &ip,
        "Konfigurasi konten portofolio di-reset ke default",
    )
    .await;

    StatusCode::NO_CONTENT
}

fn err(status: StatusCode, msg: &str) -> (StatusCode, Json<SiteConfigError>) {
    (
        status,
        Json(SiteConfigError {
            error: msg.to_string(),
        }),
    )
}
