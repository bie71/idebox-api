use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Redirect,
    Json,
};

use crate::{
    model::{
        error::ApiError,
        short::{CreateShortRequest, ShortLinkResponse, ShortStatsResponse},
    },
    usecase::short as short_usecase,
    AppState,
};

pub async fn create_short(
    State(state): State<AppState>,
    Json(payload): Json<CreateShortRequest>,
) -> Result<(StatusCode, Json<ShortLinkResponse>), (StatusCode, Json<ApiError>)> {
    short_usecase::create_short(&state, payload).await
}

pub async fn redirect_short(
    State(state): State<AppState>,
    Path(code): Path<String>,
) -> Result<Redirect, StatusCode> {
    short_usecase::redirect_short(&state, code).await
}

pub async fn short_stats(
    State(state): State<AppState>,
    Path(code): Path<String>,
) -> Result<Json<ShortStatsResponse>, StatusCode> {
    short_usecase::short_stats(&state, code).await
}
