use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::time::Duration;

use crate::{
    error::{action_err, ActionError},
    AppState,
};
use super::*;


#[derive(Serialize)]
pub struct FriendUserItem {
    pub id: i32,
    pub name: String,
    pub avatar_url: String,
    pub relationship: String,
    pub since: Option<String>,
}


#[derive(Deserialize)]
pub struct FriendsListQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}


#[derive(Serialize)]
pub struct FriendsListResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub friends: Vec<FriendUserItem>,
    pub incoming_requests: Vec<FriendUserItem>,
    pub outgoing_requests: Vec<FriendUserItem>,
}


#[derive(Deserialize)]
pub struct DiscoverUsersQuery {
    pub q: Option<String>,
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}


#[derive(Serialize)]
pub struct DiscoverUsersResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<FriendUserItem>,
}


#[derive(Deserialize)]
pub struct FriendRequestPayload {
    pub user_id: i32,
}


pub async fn list_friends(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<FriendsListQuery>,
) -> Result<Json<FriendsListResponse>, StatusCode> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    let limit = crate::pagination::clamp_limit(query.limit, 100, 200);
    let cursor = crate::pagination::decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor
        .as_ref()
        .and_then(|(_, id)| id.parse::<i32>().ok());

    let rows = sqlx::query(
        "SELECT f.id, f.requester_id, f.addressee_id, f.status, f.updated_at,
                u.id AS peer_id, u.name AS peer_name, u.avatar_url AS peer_avatar_url
         FROM playground_friendships f
         JOIN playground_users u
           ON u.id = CASE WHEN f.requester_id = $1 THEN f.addressee_id ELSE f.requester_id END
         WHERE (f.requester_id = $1 OR f.addressee_id = $1)
           AND u.status = 'active'
           AND ($2::bigint IS NULL OR (f.updated_at, f.id) < (to_timestamp($2::double precision / 1000000.0), $3::int))
         ORDER BY f.updated_at DESC, f.id DESC
         LIMIT $4",
    )
    .bind(user.id)
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut last_cursor: Option<String> = None;
    let mut friends = Vec::new();
    let mut incoming_requests = Vec::new();
    let mut outgoing_requests = Vec::new();

    for r in page_rows {
        let friendship_id: i32 = r.try_get("id").unwrap_or(0);
        let requester_id: i32 = r.try_get("requester_id").unwrap_or(0);
        let status: String = r.try_get("status").unwrap_or_default();
        let updated_at: DateTime<Utc> = r.try_get("updated_at").unwrap_or_else(|_| Utc::now());
        let peer_id: i32 = r.try_get("peer_id").unwrap_or(0);
        let name: String = r.try_get("peer_name").unwrap_or_default();
        let avatar_url: String = r.try_get("peer_avatar_url").unwrap_or_default();
        last_cursor = Some(crate::pagination::encode_ts_cursor(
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
    let meta = crate::pagination::PageMeta::new(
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
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DiscoverUsersQuery>,
) -> Result<Json<DiscoverUsersResponse>, StatusCode> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(StatusCode::UNAUTHORIZED);
    };

    let limit = crate::pagination::clamp_limit(query.limit, 20, 50);
    let cursor = crate::pagination::decode_ts_cursor(query.cursor.as_deref());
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

    let rows = sqlx::query(
        "SELECT u.id, u.name, u.avatar_url, u.last_login_at,
                f.status AS rel_status, f.requester_id
         FROM playground_users u
         LEFT JOIN playground_friendships f
           ON LEAST(f.requester_id, f.addressee_id) = LEAST($1::int, u.id)
          AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($1::int, u.id)
         WHERE u.id != $1
           AND u.status = 'active'
           AND ($2::text IS NULL OR u.name ILIKE $2)
           AND ($3::bigint IS NULL OR (u.last_login_at, u.id) < (to_timestamp($3::double precision / 1000000.0), $4::int))
         ORDER BY u.last_login_at DESC, u.id DESC
         LIMIT $5",
    )
    .bind(user.id)
    .bind(q_pattern)
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut last_cursor: Option<String> = None;
    let items: Vec<FriendUserItem> = page_rows
        .into_iter()
        .map(|r| {
            let id: i32 = r.try_get("id").unwrap_or(0);
            let last_login_at: DateTime<Utc> =
                r.try_get("last_login_at").unwrap_or_else(|_| Utc::now());
            last_cursor = Some(crate::pagination::encode_ts_cursor(
                last_login_at.timestamp_micros(),
                &id.to_string(),
            ));
            let rel_status: Option<String> = r.try_get("rel_status").ok().flatten();
            let requester_id: Option<i32> = r.try_get("requester_id").ok().flatten();
            let relationship = match rel_status.as_deref() {
                Some("accepted") => "friends",
                Some("pending") if requester_id == Some(user.id) => "outgoing_pending",
                Some("pending") => "incoming_pending",
                _ => "none",
            }
            .to_string();

            FriendUserItem {
                id,
                name: r.try_get("name").unwrap_or_default(),
                avatar_url: r.try_get("avatar_url").unwrap_or_default(),
                relationship,
                since: None,
            }
        })
        .collect();

    let meta = crate::pagination::PageMeta::new(
        items.len(),
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );

    Ok(Json(DiscoverUsersResponse { meta, items }))
}


#[derive(Serialize)]
pub struct FriendActionResponse {
    pub ok: bool,
    pub status: String,
}


pub async fn send_friend_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<FriendRequestPayload>,
) -> Result<(StatusCode, Json<FriendActionResponse>), (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if payload.user_id == user.id || payload.user_id <= 0 {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Target pengguna tidak valid.",
        ));
    }

    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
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

    let target_active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM playground_users WHERE id = $1 AND status = 'active')",
    )
    .bind(payload.user_id)
    .fetch_one(&state.db)
    .await
    .unwrap_or(false);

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

    let existing = sqlx::query(
        "SELECT id, requester_id, status
         FROM playground_friendships
         WHERE LEAST(requester_id, addressee_id) = $1
           AND GREATEST(requester_id, addressee_id) = $2",
    )
    .bind(low)
    .bind(high)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa pertemanan."))?;

    if let Some(row) = existing {
        let fid: i32 = row.try_get("id").unwrap_or(0);
        let req_id: i32 = row.try_get("requester_id").unwrap_or(0);
        let status: String = row.try_get("status").unwrap_or_default();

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
        sqlx::query(
            "UPDATE playground_friendships SET status = 'accepted', updated_at = NOW() WHERE id = $1",
        )
        .bind(fid)
        .execute(&state.db)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menerima pertemanan."))?;

        return Ok((
            StatusCode::OK,
            Json(FriendActionResponse {
                ok: true,
                status: "accepted".to_string(),
            }),
        ));
    }

    sqlx::query(
        "INSERT INTO playground_friendships (requester_id, addressee_id, status)
         VALUES ($1, $2, 'pending')",
    )
    .bind(user.id)
    .bind(payload.user_id)
    .execute(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal mengirim permintaan teman."))?;

    Ok((
        StatusCode::CREATED,
        Json(FriendActionResponse {
            ok: true,
            status: "pending".to_string(),
        }),
    ))
}


pub async fn accept_friend_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(requester_id): Path<i32>,
) -> Result<Json<FriendActionResponse>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let result = sqlx::query(
        "UPDATE playground_friendships
         SET status = 'accepted', updated_at = NOW()
         WHERE requester_id = $1 AND addressee_id = $2 AND status = 'pending'",
    )
    .bind(requester_id)
    .bind(user.id)
    .execute(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menerima permintaan teman."))?;

    if result.rows_affected() == 0 {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Permintaan pertemanan tidak ditemukan.",
        ));
    }

    Ok(Json(FriendActionResponse {
        ok: true,
        status: "accepted".to_string(),
    }))
}


pub async fn remove_or_reject_friend(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(other_user_id): Path<i32>,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let result = sqlx::query(
        "DELETE FROM playground_friendships
         WHERE (requester_id = $1 AND addressee_id = $2)
            OR (requester_id = $2 AND addressee_id = $1)",
    )
    .bind(user.id)
    .bind(other_user_id)
    .execute(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghapus pertemanan."))?;

    if result.rows_affected() == 0 {
        return Err(action_err(StatusCode::NOT_FOUND, "Relasi pertemanan tidak ditemukan."));
    }

    Ok(StatusCode::NO_CONTENT)
}

// --- User Profile Settings & Close Account Handlers ---

