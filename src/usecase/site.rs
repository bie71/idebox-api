use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::Utc;
use serde_json::Value;

use crate::{
    constant::site::CONFIG_KEY,
    helper::client_ip,
    model::error::{api_err, ApiError},
    model::site::{SaveSiteConfigResponse, SiteConfigResponse},
    repository::site as site_repo,
    AppState,
};

pub async fn get_site_config(
    state: &AppState,
) -> Result<Json<SiteConfigResponse>, StatusCode> {
    let row = site_repo::find_site_config(&state.db, CONFIG_KEY)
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

    Ok(Json(SiteConfigResponse {
        configured: true,
        data: Some(row.value_json),
        updated_by: Some(row.updated_by),
        updated_at: Some(row.updated_at.to_rfc3339()),
    }))
}

pub async fn save_site_config(
    state: &AppState,
    headers: &HeaderMap,
    payload: Value,
) -> Result<Json<SaveSiteConfigResponse>, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if !payload.is_object() {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "Payload konfigurasi harus berupa JSON object.",
        ));
    }

    let now = Utc::now();
    site_repo::upsert_site_config(&state.db, CONFIG_KEY, &payload, &admin_user, now)
        .await
        .map_err(|e| {
            tracing::error!("failed to save site_config: {e}");
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menyimpan konfigurasi situs ke PostgreSQL.",
            )
        })?;

    let ip = client_ip(headers);
    crate::service::audit::record_log(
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

pub async fn reset_site_config(state: &AppState, headers: &HeaderMap) -> StatusCode {
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        return StatusCode::UNAUTHORIZED;
    };

    if site_repo::delete_site_config(&state.db, CONFIG_KEY)
        .await
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR;
    }

    let ip = client_ip(headers);
    crate::service::audit::record_log(
        &state.db,
        "site.config.reset",
        &admin_user,
        &ip,
        "Konfigurasi konten portofolio di-reset ke default",
    )
    .await;

    StatusCode::NO_CONTENT
}
