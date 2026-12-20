use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        error::ActionError,
        playground::posts::{
            CreatePostRequest, ListPostsQuery, ListPostsResponse, PublicPostItem, ReactRequest,
            ReactResponse, UpdatePostVisibilityRequest, UpdatePostVisibilityResponse,
        },
    },
    usecase::playground::posts as posts_usecase,
    AppState,
};

pub async fn list_posts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPostsQuery>,
) -> Result<Json<ListPostsResponse>, StatusCode> {
    posts_usecase::list_posts(&state, &headers, query).await
}

pub async fn create_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<CreatePostRequest>,
) -> Result<(StatusCode, Json<PublicPostItem>), (StatusCode, Json<ActionError>)> {
    posts_usecase::create_post(&state, &headers, payload).await
}

pub async fn delete_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    posts_usecase::delete_post(&state, &headers, post_id).await
}

pub async fn update_post_visibility(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
    Json(payload): Json<UpdatePostVisibilityRequest>,
) -> Result<Json<UpdatePostVisibilityResponse>, (StatusCode, Json<ActionError>)> {
    posts_usecase::update_post_visibility(&state, &headers, post_id, payload).await
}

pub async fn toggle_reaction(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
    Json(payload): Json<ReactRequest>,
) -> Result<Json<ReactResponse>, (StatusCode, Json<ActionError>)> {
    posts_usecase::toggle_reaction(&state, &headers, post_id, payload).await
}
