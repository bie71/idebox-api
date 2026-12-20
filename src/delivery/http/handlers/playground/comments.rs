use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        error::ActionError,
        playground::comments::{
            CreateCommentRequest, ListCommentsQuery, ListCommentsResponse, PublicCommentItem,
        },
    },
    usecase::playground::comments as comments_usecase,
    AppState,
};

pub async fn list_comments(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
    Query(query): Query<ListCommentsQuery>,
) -> Result<Json<ListCommentsResponse>, StatusCode> {
    comments_usecase::list_comments(&state, &headers, post_id, query).await
}

pub async fn create_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
    Json(payload): Json<CreateCommentRequest>,
) -> Result<(StatusCode, Json<PublicCommentItem>), (StatusCode, Json<ActionError>)> {
    comments_usecase::create_comment(&state, &headers, post_id, payload).await
}

pub async fn update_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(comment_id): Path<i32>,
    Json(payload): Json<CreateCommentRequest>,
) -> Result<Json<PublicCommentItem>, (StatusCode, Json<ActionError>)> {
    comments_usecase::update_comment(&state, &headers, comment_id, payload).await
}

pub async fn delete_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(comment_id): Path<i32>,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    comments_usecase::delete_comment(&state, &headers, comment_id).await
}
