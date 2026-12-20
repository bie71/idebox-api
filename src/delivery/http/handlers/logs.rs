use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::logs::{ListLogsQuery, ListLogsResponse},
    usecase::logs as logs_usecase,
    AppState,
};

pub async fn list_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListLogsQuery>,
) -> Result<Json<ListLogsResponse>, StatusCode> {
    logs_usecase::list_logs(&state, &headers, query).await
}

pub async fn clear_logs(State(state): State<AppState>, headers: HeaderMap) -> StatusCode {
    logs_usecase::clear_logs(&state, &headers).await
}
