use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        error::ApiError,
        proxy::{ProxyRequest, ProxyResponse},
    },
    usecase::proxy as proxy_usecase,
    AppState,
};

pub async fn proxy_http(
    State(state): State<AppState>,
    req_headers: HeaderMap,
    Json(payload): Json<ProxyRequest>,
) -> Result<Json<ProxyResponse>, (StatusCode, Json<ApiError>)> {
    proxy_usecase::proxy_http(&state, &req_headers, payload).await
}
