use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        error::ActionError,
        playground::friends::{
            DiscoverUsersQuery, DiscoverUsersResponse, FriendActionResponse, FriendRequestPayload,
            FriendsListQuery, FriendsListResponse,
        },
    },
    usecase::playground::friends as friends_usecase,
    AppState,
};

pub async fn list_friends(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<FriendsListQuery>,
) -> Result<Json<FriendsListResponse>, StatusCode> {
    friends_usecase::list_friends(&state, &headers, query).await
}

pub async fn discover_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DiscoverUsersQuery>,
) -> Result<Json<DiscoverUsersResponse>, StatusCode> {
    friends_usecase::discover_users(&state, &headers, query).await
}

pub async fn send_friend_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<FriendRequestPayload>,
) -> Result<(StatusCode, Json<FriendActionResponse>), (StatusCode, Json<ActionError>)> {
    friends_usecase::send_friend_request(&state, &headers, payload).await
}

pub async fn accept_friend_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(requester_id): Path<i32>,
) -> Result<Json<FriendActionResponse>, (StatusCode, Json<ActionError>)> {
    friends_usecase::accept_friend_request(&state, &headers, requester_id).await
}

pub async fn remove_or_reject_friend(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(other_user_id): Path<i32>,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    friends_usecase::remove_or_reject_friend(&state, &headers, other_user_id).await
}
