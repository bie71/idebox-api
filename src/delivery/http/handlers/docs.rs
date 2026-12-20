use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        docs::{DocSection, DocSectionPayload, ListDocsQuery, ListDocsResponse},
        error::ApiError,
    },
    usecase::docs as docs_usecase,
    AppState,
};

pub async fn list_docs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListDocsQuery>,
) -> Result<Json<ListDocsResponse>, StatusCode> {
    docs_usecase::list_docs(&state, &headers, query).await
}

pub async fn create_doc(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<DocSectionPayload>,
) -> Result<(StatusCode, Json<DocSection>), (StatusCode, Json<ApiError>)> {
    docs_usecase::create_doc(&state, &headers, payload).await
}

pub async fn update_doc(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    Json(payload): Json<DocSectionPayload>,
) -> Result<Json<DocSection>, (StatusCode, Json<ApiError>)> {
    docs_usecase::update_doc(&state, &headers, id, payload).await
}

pub async fn delete_doc(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    docs_usecase::delete_doc(&state, &headers, id).await
}

pub async fn reset_default_docs(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<ListDocsResponse>, (StatusCode, Json<ApiError>)> {
    docs_usecase::reset_default_docs(&state, &headers).await
}
