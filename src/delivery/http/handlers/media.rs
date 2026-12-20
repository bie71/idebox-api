use axum::{
    extract::{Multipart, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    Json,
};

use crate::{
    model::{
        error::ApiError,
        media::{
            ListMediaQuery, ListMediaResponse, MediaConfigPayload, MediaItem,
            MediaStatusResponse, NoStoreJson, UpdateMediaPayload,
        },
    },
    usecase::media as media_usecase,
    AppState,
};

pub async fn media_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<NoStoreJson<MediaStatusResponse>, (StatusCode, Json<ApiError>)> {
    media_usecase::media_status(&state, &headers).await
}

pub async fn save_media_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<MediaConfigPayload>,
) -> Result<NoStoreJson<MediaStatusResponse>, (StatusCode, Json<ApiError>)> {
    media_usecase::save_media_config(&state, &headers, payload).await
}

pub async fn reset_media_config(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<NoStoreJson<MediaStatusResponse>, (StatusCode, Json<ApiError>)> {
    media_usecase::reset_media_config(&state, &headers).await
}

pub async fn list_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListMediaQuery>,
) -> Result<Json<ListMediaResponse>, (StatusCode, Json<ApiError>)> {
    media_usecase::list_media(&state, &headers, query).await
}

pub async fn serve_media(
    State(state): State<AppState>,
    Path(file_id): Path<String>,
) -> Result<Response, StatusCode> {
    media_usecase::serve_media(&state, file_id).await
}

pub async fn update_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(file_id): Path<String>,
    Json(payload): Json<UpdateMediaPayload>,
) -> Result<Json<MediaItem>, (StatusCode, Json<ApiError>)> {
    media_usecase::update_media(&state, &headers, file_id, payload).await
}

pub async fn delete_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(file_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    media_usecase::delete_media(&state, &headers, file_id).await
}

pub async fn upload_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    multipart: Multipart,
) -> Result<(StatusCode, Json<MediaItem>), (StatusCode, Json<ApiError>)> {
    media_usecase::upload_media(&state, &headers, multipart).await
}
