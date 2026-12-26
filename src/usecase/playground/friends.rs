use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use std::time::Duration;

use crate::{
    helper::pagination::{
        clamp_limit, decode_ts_cursor, encode_ts_cursor, PageMeta,
    },
    model::{
        error::{action_err, ActionError},
        playground::friends::{
            DiscoverUsersQuery, DiscoverUsersResponse, FriendActionResponse, FriendRequestPayload,
            FriendUserItem, FriendsListQuery, FriendsListResponse,
        },
    },
    repository::playground::friends as friends_repo,
    usecase::playground::common::verify_playground_user,
    AppState,
};

pub async fn list_friends(
    state: &AppState,
    headers: &HeaderMap,
    query: FriendsListQuery,
) -> Result<Json<FriendsListResponse>, StatusCode> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    let limit = clamp_limit(query.limit, 100, 200);
    let cursor = decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor
        .as_ref()
        .and_then(|(_, id)| id.parse::<i32>().ok());

    let rows = friends_repo::list_friendships(&state.db, user.id, cursor_ts, cursor_id, limit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut last_cursor: Option<String> = None;
    let mut friends = Vec::new();
    let mut incoming_requests = Vec::new();
    let mut outgoing_requests = Vec::new();

    for r in page_rows {
        let friendship_id = r.id;
        let requester_id = r.requester_id;
        let status = r.status;
        let updated_at = r.updated_at;
        let peer_id = r.peer_id;
        let name = r.name;
        let avatar_url = r.avatar_url;
        last_cursor = Some(encode_ts_cursor(
            updated_at.timestamp_micros(),
            &friendship_id.to_string(),
        ));

        if status == "accepted" {
            friends.push(FriendUserItem {
                id: peer_id,
                name,
                avatar_url,
                relationship: "friends".to_string(),
                since: Some(updated_at.to_rfc3339()),
            });
        } else if status == "pending" {
            if requester_id == user.id {
                outgoing_requests.push(FriendUserItem {
                    id: peer_id,
                    name,
                    avatar_url,
                    relationship: "outgoing_pending".to_string(),
                    since: Some(updated_at.to_rfc3339()),
                });
            } else {
                incoming_requests.push(FriendUserItem {
                    id: peer_id,
                    name,
                    avatar_url,
                    relationship: "incoming_pending".to_string(),
                    since: Some(updated_at.to_rfc3339()),
                });
            }
        }
    }

    let count = friends.len() + incoming_requests.len() + outgoing_requests.len();
    let meta = PageMeta::new(
        count,
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );

    Ok(Json(FriendsListResponse {
        meta,
        friends,
        incoming_requests,
        outgoing_requests,
    }))
}

pub async fn discover_users(
    state: &AppState,
    headers: &HeaderMap,
    query: DiscoverUsersQuery,
) -> Result<Json<DiscoverUsersResponse>, StatusCode> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(StatusCode::UNAUTHORIZED);
    };

    let limit = clamp_limit(query.limit, 20, 50);
    let cursor = decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor
        .as_ref()
        .and_then(|(_, id)| id.parse::<i32>().ok());
    let q_pattern = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{s}%"));

    let rows = friends_repo::list_discover_users(
        &state.db,
        user.id,
        q_pattern.as_deref(),
        cursor_ts,
        cursor_id,
        limit,
    )
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut last_cursor: Option<String> = None;
    let items: Vec<FriendUserItem> = page_rows
        .into_iter()
        .map(|r| {
            let id = r.id;
            let last_login_at = r.last_login_at;
            last_cursor = Some(encode_ts_cursor(
                last_login_at.timestamp_micros(),
                &id.to_string(),
            ));
            let relationship = match r.rel_status.as_deref() {
                Some("accepted") => "friends",
                Some("pending") if r.requester_id == Some(user.id) => "outgoing_pending",
                Some("pending") => "incoming_pending",
                _ => "none",
            }
            .to_string();

            FriendUserItem {
                id,
                name: r.name,
                avatar_url: r.avatar_url,
                relationship,
                since: None,
            }
        })
        .collect();

    let meta = PageMeta::new(
        items.len(),
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );

    Ok(Json(DiscoverUsersResponse { meta, items }))
}

pub async fn send_friend_request(
    state: &AppState,
    headers: &HeaderMap,
    payload: FriendRequestPayload,
) -> Result<(StatusCode, Json<FriendActionResponse>), (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if payload.user_id == user.id || payload.user_id <= 0 {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Target pengguna tidak valid.",
        ));
    }

    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("friend-req:user:{}", user.id),
        Duration::from_secs(3600),
        30,
        None,
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let target_active = friends_repo::target_is_active(&state.db, payload.user_id).await;

    if !target_active {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Pengguna tidak ditemukan atau tidak aktif.",
        ));
    }

    let (low, high) = if user.id < payload.user_id {
        (user.id, payload.user_id)
    } else {
        (payload.user_id, user.id)
    };

    let existing = friends_repo::find_existing_friendship(&state.db, low, high)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal memeriksa pertemanan.",
            )
        })?;

    if let Some(row) = existing {
        let fid = row.id;
        let req_id = row.requester_id;
        let status = row.status;

        if status == "accepted" {
            return Err(action_err(
                StatusCode::BAD_REQUEST,
                "Anda sudah berteman dengan pengguna ini.",
            ));
        }
        if req_id == user.id {
            return Err(action_err(
                StatusCode::BAD_REQUEST,
                "Permintaan pertemanan sudah dikirim.",
            ));
        }

        // Target previously requested us -> auto-accept to become mutual friends.
        friends_repo::accept_friendship_by_id(&state.db, fid)
            .await
            .map_err(|_| {
                action_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Gagal menerima pertemanan.",
                )
            })?;

        return Ok((
            StatusCode::OK,
            Json(FriendActionResponse {
                ok: true,
                status: "accepted".to_string(),
            }),
        ));
    }

    friends_repo::insert_friend_request(&state.db, user.id, payload.user_id)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal mengirim permintaan teman.",
            )
        })?;

    Ok((
        StatusCode::CREATED,
        Json(FriendActionResponse {
            ok: true,
            status: "pending".to_string(),
        }),
    ))
}

pub async fn accept_friend_request(
    state: &AppState,
    headers: &HeaderMap,
    requester_id: i32,
) -> Result<Json<FriendActionResponse>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let rows_affected = friends_repo::accept_friend_request(&state.db, requester_id, user.id)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menerima permintaan teman.",
            )
        })?;

    if rows_affected == 0 {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Permintaan pertemanan tidak ditemukan.",
        ));
    }

    // Gamification (best-effort): first-friend achievement for both sides.
    crate::usecase::playground::streak::unlock(state, user.id, "first_friend").await;
    crate::usecase::playground::streak::unlock(state, requester_id, "first_friend").await;

    Ok(Json(FriendActionResponse {
        ok: true,
        status: "accepted".to_string(),
    }))
}

pub async fn remove_or_reject_friend(
    state: &AppState,
    headers: &HeaderMap,
    other_user_id: i32,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let rows_affected = friends_repo::delete_friendship(&state.db, user.id, other_user_id)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menghapus pertemanan.",
            )
        })?;

    if rows_affected == 0 {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Relasi pertemanan tidak ditemukan.",
        ));
    }

    Ok(StatusCode::NO_CONTENT)
}
