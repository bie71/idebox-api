use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        error::ActionError,
        playground::admin::{
            AdminListPostsQuery, AdminListPostsResponse, AdminListUsersQuery,
            AdminListUsersResponse, AdminPlaygroundUserItem, AdminUpdateUserRequest,
        },
    },
    usecase::playground::admin as admin_usecase,
    AppState,
};

pub async fn admin_list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AdminListUsersQuery>,
) -> Result<Json<AdminListUsersResponse>, StatusCode> {
    admin_usecase::admin_list_users(&state, &headers, query).await
}

pub async fn admin_update_user_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<i32>,
    Json(payload): Json<AdminUpdateUserRequest>,
) -> Result<Json<AdminPlaygroundUserItem>, (StatusCode, Json<ActionError>)> {
    admin_usecase::admin_update_user_status(&state, &headers, user_id, payload).await
}

pub async fn admin_list_posts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AdminListPostsQuery>,
) -> Result<Json<AdminListPostsResponse>, StatusCode> {
    admin_usecase::admin_list_posts(&state, &headers, query).await
}

pub async fn admin_delete_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
) -> StatusCode {
    admin_usecase::admin_delete_post(&state, &headers, post_id).await
}

pub async fn admin_delete_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(comment_id): Path<i32>,
) -> StatusCode {
    admin_usecase::admin_delete_comment(&state, &headers, comment_id).await
}
