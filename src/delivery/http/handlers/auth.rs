use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        auth::{
            CreateUserRequest, ListUsersQuery, ListUsersResponse, LoginRequest, LoginResponse,
            MeResponse, UpdateUserRequest, UserItem,
        },
        error::ActionError,
    },
    usecase::auth as auth_usecase,
    AppState,
};

pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, (StatusCode, Json<ActionError>)> {
    auth_usecase::login(&state, &headers, payload).await
}

pub async fn me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<MeResponse>, StatusCode> {
    auth_usecase::me(&state, &headers).await
}

pub async fn logout(State(state): State<AppState>, headers: HeaderMap) -> StatusCode {
    auth_usecase::logout(&state, &headers).await
}

pub async fn list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListUsersQuery>,
) -> Result<Json<ListUsersResponse>, StatusCode> {
    auth_usecase::list_users(&state, &headers, query).await
}

pub async fn create_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<CreateUserRequest>,
) -> Result<(StatusCode, Json<UserItem>), (StatusCode, Json<ActionError>)> {
    auth_usecase::create_user(&state, &headers, payload).await
}

pub async fn update_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i32>,
    Json(payload): Json<UpdateUserRequest>,
) -> Result<Json<UserItem>, (StatusCode, Json<ActionError>)> {
    auth_usecase::update_user(&state, &headers, id, payload).await
}

pub async fn delete_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i32>,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    auth_usecase::delete_user(&state, &headers, id).await
}
