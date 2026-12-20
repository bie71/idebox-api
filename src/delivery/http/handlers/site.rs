use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use serde_json::Value;

use crate::{
    model::{
        error::ApiError,
        site::{SaveSiteConfigResponse, SiteConfigResponse},
    },
    usecase::site as site_usecase,
    AppState,
};

pub async fn get_site_config(
    State(state): State<AppState>,
) -> Result<Json<SiteConfigResponse>, StatusCode> {
    site_usecase::get_site_config(&state).await
}

pub async fn save_site_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Result<Json<SaveSiteConfigResponse>, (StatusCode, Json<ApiError>)> {
    site_usecase::save_site_config(&state, &headers, payload).await
}

pub async fn reset_site_config(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> StatusCode {
    site_usecase::reset_site_config(&state, &headers).await
}
