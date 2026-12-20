use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        error::ActionError,
        playground::users::{PublicUserProfile, UpdateProfileRequest, UpdateProfileResponse, UpdateSettingsRequest},
    },
    usecase::playground::users as users_usecase,
    AppState,
};

pub async fn get_playground_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<i32>,
) -> Result<Json<PublicUserProfile>, (StatusCode, Json<ActionError>)> {
    users_usecase::get_playground_user(&state, &headers, user_id).await
}

pub async fn update_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<UpdateProfileRequest>,
) -> Result<Json<UpdateProfileResponse>, (StatusCode, Json<ActionError>)> {
    users_usecase::update_profile(&state, &headers, payload).await
}

pub async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<UpdateSettingsRequest>,
) -> Result<Json<UpdateProfileResponse>, (StatusCode, Json<ActionError>)> {
    users_usecase::update_settings(&state, &headers, payload).await
}

pub async fn close_account(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    users_usecase::close_account(&state, &headers).await
}
