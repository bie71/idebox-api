use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};

use crate::{
    model::{
        error::ApiError,
        secret::{BurnSecretResponse, CreateSecretRequest, CreateSecretResponse, SecretMetaResponse},
    },
    usecase::secret as secret_usecase,
    AppState,
};

pub async fn create_secret(
    State(state): State<AppState>,
    Json(payload): Json<CreateSecretRequest>,
) -> Result<(StatusCode, Json<CreateSecretResponse>), (StatusCode, Json<ApiError>)> {
    secret_usecase::create_secret(&state, payload).await
}

pub async fn secret_meta(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SecretMetaResponse>, (StatusCode, Json<ApiError>)> {
    secret_usecase::secret_meta(&state, id).await
}

pub async fn burn_secret(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<BurnSecretResponse>, (StatusCode, Json<ApiError>)> {
    secret_usecase::burn_secret(&state, id).await
}
