use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        error::ActionError,
        playground::auth::{
            GoogleAuthConfigResponse, GoogleAuthRequest, GoogleAuthResponse, GoogleMeResponse,
            LocalLoginRequest, LocalRegisterRequest,
        },
    },
    usecase::playground::auth as auth_usecase,
    AppState,
};

pub async fn google_auth_config(State(state): State<AppState>) -> Json<GoogleAuthConfigResponse> {
    auth_usecase::google_auth_config(&state)
}

pub async fn local_register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LocalRegisterRequest>,
) -> Result<Json<GoogleAuthResponse>, (StatusCode, Json<ActionError>)> {
    auth_usecase::local_register(&state, &headers, payload).await
}

pub async fn local_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LocalLoginRequest>,
) -> Result<Json<GoogleAuthResponse>, (StatusCode, Json<ActionError>)> {
    auth_usecase::local_login(&state, &headers, payload).await
}

pub async fn google_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<GoogleAuthRequest>,
) -> Result<Json<GoogleAuthResponse>, (StatusCode, Json<ActionError>)> {
    auth_usecase::google_login(&state, &headers, payload).await
}

pub async fn google_me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<GoogleMeResponse>, StatusCode> {
    auth_usecase::google_me(&state, &headers).await
}

pub async fn google_logout(State(state): State<AppState>, headers: HeaderMap) -> StatusCode {
    auth_usecase::google_logout(&state, &headers).await
}
