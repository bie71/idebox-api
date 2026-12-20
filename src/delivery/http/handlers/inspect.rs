use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};

use crate::{
    model::{
        error::ApiError,
        inspect::{DnsInspectResponse, HostQuery, HttpInspectResponse, SslInspectResponse, UrlQuery},
    },
    usecase::inspect as inspect_usecase,
    AppState,
};

pub async fn inspect_dns(
    State(state): State<AppState>,
    Query(q): Query<HostQuery>,
) -> Result<Json<DnsInspectResponse>, (StatusCode, Json<ApiError>)> {
    inspect_usecase::inspect_dns(&state, q).await
}

pub async fn inspect_ssl(
    State(state): State<AppState>,
    Query(q): Query<HostQuery>,
) -> Result<Json<SslInspectResponse>, (StatusCode, Json<ApiError>)> {
    inspect_usecase::inspect_ssl(&state, q).await
}

pub async fn inspect_http(
    State(state): State<AppState>,
    Query(q): Query<UrlQuery>,
) -> Result<Json<HttpInspectResponse>, (StatusCode, Json<ApiError>)> {
    inspect_usecase::inspect_http(&state, q).await
}
