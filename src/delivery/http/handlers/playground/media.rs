use axum::{
    extract::{Multipart, Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        error::ActionError,
        playground::media::{UploadPlaygroundMediaResponse, UploadProfileAvatarResponse},
    },
    usecase::playground::media as media_usecase,
    AppState,
};

pub async fn upload_playground_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    multipart: Multipart,
) -> Result<(StatusCode, Json<UploadPlaygroundMediaResponse>), (StatusCode, Json<ActionError>)> {
    media_usecase::upload_playground_media(&state, &headers, multipart).await
}

pub async fn serve_private_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<axum::response::Response, StatusCode> {
    media_usecase::serve_private_media(&state, &headers, id).await
}

pub async fn upload_profile_avatar(
    State(state): State<AppState>,
    headers: HeaderMap,
    multipart: Multipart,
) -> Result<Json<UploadProfileAvatarResponse>, (StatusCode, Json<ActionError>)> {
    media_usecase::upload_profile_avatar(&state, &headers, multipart).await
}
