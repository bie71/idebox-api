use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    Json,
};

use crate::{
    model::bins::{
        CreateBinResponse, ListBinRequestsQuery, ListBinRequestsResponse, WebhookCaptureResponse,
    },
    usecase::bins as bins_usecase,
    AppState,
};

pub async fn create_bin(
    State(state): State<AppState>,
) -> Result<(StatusCode, Json<CreateBinResponse>), StatusCode> {
    bins_usecase::create_bin(&state).await
}

pub async fn capture_hook_root(
    State(state): State<AppState>,
    Path(bin_id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<WebhookCaptureResponse>, StatusCode> {
    bins_usecase::capture_hook(&state, bin_id, "/".to_string(), method, uri, headers, body).await
}

pub async fn capture_hook_subpath(
    State(state): State<AppState>,
    Path((bin_id, subpath)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<WebhookCaptureResponse>, StatusCode> {
    bins_usecase::capture_hook(
        &state,
        bin_id,
        format!("/{subpath}"),
        method,
        uri,
        headers,
        body,
    )
    .await
}

pub async fn list_bin_requests(
    State(state): State<AppState>,
    Path(bin_id): Path<String>,
    Query(query): Query<ListBinRequestsQuery>,
) -> Result<Json<ListBinRequestsResponse>, StatusCode> {
    bins_usecase::list_bin_requests(&state, bin_id, query).await
}

pub async fn clear_bin_requests(
    State(state): State<AppState>,
    Path(bin_id): Path<String>,
) -> Result<StatusCode, StatusCode> {
    bins_usecase::clear_bin_requests(&state, &bin_id).await
}
