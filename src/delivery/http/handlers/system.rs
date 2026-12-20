use axum::{extract::State, Json};

use crate::{
    model::system::{HealthResponse, IndexResponse},
    usecase::system as system_usecase,
    AppState,
};

pub async fn index() -> Json<IndexResponse> {
    Json(system_usecase::index())
}

pub async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    Json(system_usecase::health(&state).await)
}
