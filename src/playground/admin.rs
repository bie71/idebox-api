use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::collections::HashMap;

use crate::{
    error::{action_err, ActionError},
    helpers::client_ip,
    AppState,
};
use super::*;


#[derive(Serialize)]
pub struct AdminPlaygroundUserItem {
    pub id: i32,
    pub email: String,
    pub name: String,
    pub avatar_url: String,
    pub status: String,
    pub created_at: String,
    pub last_login_at: String,
    pub posts_count: i64,
    pub comments_count: i64,
    pub reactions_given_count: i64,
    pub reactions_received_count: i64,
}


#[derive(Deserialize)]
pub struct AdminListUsersQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}


#[derive(Serialize)]
pub struct AdminListUsersResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub users: Vec<AdminPlaygroundUserItem>,
}


#[derive(Deserialize)]
pub struct AdminUpdateUserRequest {
    pub status: String,
}


#[derive(Deserialize)]
pub struct AdminListPostsQuery {
    pub user_id: Option<i32>,
    pub q: Option<String>,
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}


#[derive(Clone, Serialize)]
pub struct AdminReactionUserItem {
    pub user_id: i32,
    pub name: String,
    pub email: String,
    pub avatar_url: String,
    pub reaction_type: String,
    pub created_at: String,
}


#[derive(Clone, Serialize)]
pub struct AdminCommentItem {
    pub id: i32,
    pub post_id: i32,
    pub user_id: i32,
    pub author_name: String,
    pub author_email: String,
    pub author_avatar_url: String,
    pub content_text: String,
    pub created_at: String,
    pub updated_at: Option<String>,
}


#[derive(Serialize)]
pub struct AdminAuthorInfo {
    pub id: i32,
    pub name: String,
    pub email: String,
    pub avatar_url: String,
    pub status: String,
}


#[derive(Serialize)]
pub struct AdminPlaygroundPostItem {
    pub id: i32,
    pub post_type: String,
    pub content_text: String,
    pub style_preset: String,
    pub text_style: String,
    pub text_align: String,
    pub visibility: String,
    pub media_file_id: String,
    pub media_url: Option<String>,
    pub created_at: String,
    pub author: AdminAuthorInfo,
    pub reactions_count: i64,
    pub reactions_breakdown: ReactionBreakdown,
    pub reactions_users: Vec<AdminReactionUserItem>,
    pub comments_count: i64,
    pub comments: Vec<AdminCommentItem>,
}


#[derive(Serialize)]
pub struct AdminListPostsResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<AdminPlaygroundPostItem>,
}


pub async fn admin_list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AdminListUsersQuery>,
) -> Result<Json<AdminListUsersResponse>, StatusCode> {
    if crate::auth::verify_admin_request(&state, &headers)
        .await
        .is_none()
    {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let limit = crate::pagination::clamp_limit(query.limit, 50, 100);
    let cursor = crate::pagination::decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor
        .as_ref()
        .and_then(|(_, id)| id.parse::<i32>().ok());

    let rows = sqlx::query(
        "SELECT u.id, u.email, u.name, u.avatar_url, u.status, u.created_at, u.last_login_at,
                (SELECT COUNT(*)::bigint FROM playground_posts p WHERE p.user_id = u.id) AS posts_count,
                (SELECT COUNT(*)::bigint FROM playground_comments c WHERE c.user_id = u.id) AS comments_count,
                (SELECT COUNT(*)::bigint FROM playground_reactions r WHERE r.user_id = u.id) AS reactions_given_count,
                (SELECT COUNT(*)::bigint
                 FROM playground_reactions r
                 JOIN playground_posts p ON p.id = r.post_id
                 WHERE p.user_id = u.id) AS reactions_received_count
         FROM playground_users u
         WHERE ($1::bigint IS NULL OR (u.last_login_at, u.id) < (to_timestamp($1::double precision / 1000000.0), $2::int))
         ORDER BY u.last_login_at DESC, u.id DESC
         LIMIT $3",
    )
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("admin list playground users failed: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut last_cursor: Option<String> = None;
    let mut users = Vec::with_capacity(page_rows.len());
    for r in page_rows {
        let id: i32 = r.try_get("id").unwrap_or(0);
        let created_at: DateTime<Utc> =
            r.try_get("created_at").unwrap_or_else(|_| Utc::now());
        let last_login_at: DateTime<Utc> =
            r.try_get("last_login_at").unwrap_or_else(|_| Utc::now());
        last_cursor = Some(crate::pagination::encode_ts_cursor(
            last_login_at.timestamp_micros(),
            &id.to_string(),
        ));
        users.push(AdminPlaygroundUserItem {
            id,
            email: r.try_get("email").unwrap_or_default(),
            name: r.try_get("name").unwrap_or_default(),
            avatar_url: r.try_get("avatar_url").unwrap_or_default(),
            status: r.try_get("status").unwrap_or_default(),
            created_at: created_at.to_rfc3339(),
            last_login_at: last_login_at.to_rfc3339(),
            posts_count: r.try_get("posts_count").unwrap_or(0),
            comments_count: r.try_get("comments_count").unwrap_or(0),
            reactions_given_count: r.try_get("reactions_given_count").unwrap_or(0),
            reactions_received_count: r.try_get("reactions_received_count").unwrap_or(0),
        });
    }

    let meta = crate::pagination::PageMeta::new(
        users.len(),
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );

    Ok(Json(AdminListUsersResponse { meta, users }))
}


pub async fn admin_update_user_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<i32>,
    Json(payload): Json<AdminUpdateUserRequest>,
) -> Result<Json<AdminPlaygroundUserItem>, (StatusCode, Json<ActionError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let status = payload.status.trim().to_lowercase();
    if !matches!(status.as_str(), "active" | "banned") {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Status harus 'active' atau 'banned'.",
        ));
    }

    let row = sqlx::query(
        "UPDATE playground_users SET status = $1 WHERE id = $2
         RETURNING id, email, name, avatar_url, status, created_at, last_login_at",
    )
    .bind(&status)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui status user."))?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "User Playground tidak ditemukan."));
    };

    if status == "banned" {
        let _ = sqlx::query("DELETE FROM playground_sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(&state.db)
            .await;
    }

    let email: String = row.try_get("email").unwrap_or_default();
    let ip = client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "playground.user.status",
        &admin_user,
        &ip,
        &format!("Ubah status user Playground '{email}' -> {status}"),
    )
    .await;

    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    let last_login_at: DateTime<Utc> =
        row.try_get("last_login_at").unwrap_or_else(|_| Utc::now());

    Ok(Json(AdminPlaygroundUserItem {
        id: row.try_get("id").unwrap_or(user_id),
        email,
        name: row.try_get("name").unwrap_or_default(),
        avatar_url: row.try_get("avatar_url").unwrap_or_default(),
        status,
        created_at: created_at.to_rfc3339(),
        last_login_at: last_login_at.to_rfc3339(),
        posts_count: 0,
        comments_count: 0,
        reactions_given_count: 0,
        reactions_received_count: 0,
    }))
}


pub async fn admin_list_posts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AdminListPostsQuery>,
) -> Result<Json<AdminListPostsResponse>, StatusCode> {
    if crate::auth::verify_admin_request(&state, &headers)
        .await
        .is_none()
    {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let limit = crate::pagination::clamp_limit(query.limit, 50, 100);
    let cursor = crate::pagination::parse_i32_cursor(query.cursor.as_deref());
    let q_pattern = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{s}%"));

    let rows = sqlx::query(
        "SELECT p.id, p.user_id, p.post_type, p.content_text, p.style_preset,
                p.text_style, p.text_align, p.visibility, p.media_file_id, p.created_at,
                u.name AS author_name, u.email AS author_email, u.avatar_url AS author_avatar_url, u.status AS author_status
         FROM playground_posts p
         JOIN playground_users u ON u.id = p.user_id
         WHERE ($1::int IS NULL OR p.user_id = $1)
           AND ($2::text IS NULL OR p.content_text ILIKE $2 OR u.name ILIKE $2 OR u.email ILIKE $2)
           AND ($3::int IS NULL OR p.id < $3)
         ORDER BY p.id DESC
         LIMIT $4",
    )
    .bind(query.user_id)
    .bind(q_pattern)
    .bind(cursor)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("admin list playground posts failed: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let has_more = rows.len() as i64 > limit;
    let rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let post_ids: Vec<i32> = rows
        .iter()
        .filter_map(|r| r.try_get::<i32, _>("id").ok())
        .collect();

    let breakdowns = load_reaction_breakdowns(&state.db, &post_ids).await;

    let mut reactions_by_post: HashMap<i32, Vec<AdminReactionUserItem>> = HashMap::new();
    let mut comments_by_post: HashMap<i32, Vec<AdminCommentItem>> = HashMap::new();

    if !post_ids.is_empty() {
        let rrows = sqlx::query(
            "SELECT r.post_id, r.user_id, r.reaction_type, r.created_at,
                    u.name, u.email, u.avatar_url
             FROM playground_reactions r
             JOIN playground_users u ON u.id = r.user_id
             WHERE r.post_id = ANY($1)
             ORDER BY r.created_at DESC",
        )
        .bind(&post_ids)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();

        for rr in rrows {
            let pid: i32 = rr.try_get("post_id").unwrap_or(0);
            let created_at: DateTime<Utc> =
                rr.try_get("created_at").unwrap_or_else(|_| Utc::now());
            reactions_by_post
                .entry(pid)
                .or_default()
                .push(AdminReactionUserItem {
                    user_id: rr.try_get("user_id").unwrap_or(0),
                    name: rr.try_get("name").unwrap_or_default(),
                    email: rr.try_get("email").unwrap_or_default(),
                    avatar_url: rr.try_get("avatar_url").unwrap_or_default(),
                    reaction_type: rr.try_get("reaction_type").unwrap_or_default(),
                    created_at: created_at.to_rfc3339(),
                });
        }

        let crows = sqlx::query(
            "SELECT c.id, c.post_id, c.user_id, c.content_text, c.created_at, c.updated_at,
                    u.name AS author_name, u.email AS author_email, u.avatar_url AS author_avatar_url
             FROM playground_comments c
             JOIN playground_users u ON u.id = c.user_id
             WHERE c.post_id = ANY($1)
             ORDER BY c.created_at ASC, c.id ASC",
        )
        .bind(&post_ids)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();

        for cr in crows {
            let pid: i32 = cr.try_get("post_id").unwrap_or(0);
            let created_at: DateTime<Utc> =
                cr.try_get("created_at").unwrap_or_else(|_| Utc::now());
            let updated_at: Option<DateTime<Utc>> = cr.try_get("updated_at").ok().flatten();
            comments_by_post
                .entry(pid)
                .or_default()
                .push(AdminCommentItem {
                    id: cr.try_get("id").unwrap_or(0),
                    post_id: pid,
                    user_id: cr.try_get("user_id").unwrap_or(0),
                    author_name: cr.try_get("author_name").unwrap_or_default(),
                    author_email: cr.try_get("author_email").unwrap_or_default(),
                    author_avatar_url: cr.try_get("author_avatar_url").unwrap_or_default(),
                    content_text: cr.try_get("content_text").unwrap_or_default(),
                    created_at: created_at.to_rfc3339(),
                    updated_at: updated_at.map(|dt| dt.to_rfc3339()),
                });
        }
    }

    let base_url = state.public_base_url.trim_end_matches('/');
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let id: i32 = r.try_get("id").unwrap_or(0);
        let visibility: String = r
            .try_get("visibility")
            .unwrap_or_else(|_| "public".to_string());
        let media_file_id: String = r.try_get("media_file_id").unwrap_or_default();
        let media_url = build_playground_media_url(base_url, &media_file_id, &visibility);
        let created_at: DateTime<Utc> = r.try_get("created_at").unwrap_or_else(|_| Utc::now());
        let (reactions_count, reactions_breakdown) =
            breakdowns.get(&id).cloned().unwrap_or_default();
        let reactions_users = reactions_by_post.remove(&id).unwrap_or_default();
        let comments = comments_by_post.remove(&id).unwrap_or_default();
        let comments_count = comments.len() as i64;

        items.push(AdminPlaygroundPostItem {
            id,
            post_type: r.try_get("post_type").unwrap_or_default(),
            content_text: r.try_get("content_text").unwrap_or_default(),
            style_preset: r.try_get("style_preset").unwrap_or_default(),
            text_style: r
                .try_get("text_style")
                .unwrap_or_else(|_| "classic".to_string()),
            text_align: r
                .try_get("text_align")
                .unwrap_or_else(|_| "center".to_string()),
            visibility,
            media_file_id,
            media_url,
            created_at: created_at.to_rfc3339(),
            author: AdminAuthorInfo {
                id: r.try_get("user_id").unwrap_or(0),
                name: r.try_get("author_name").unwrap_or_default(),
                email: r.try_get("author_email").unwrap_or_default(),
                avatar_url: r.try_get("author_avatar_url").unwrap_or_default(),
                status: r.try_get("author_status").unwrap_or_default(),
            },
            reactions_count,
            reactions_breakdown,
            reactions_users,
            comments_count,
            comments,
        });
    }

    let next_cursor = if has_more {
        items.last().map(|p| p.id.to_string())
    } else {
        None
    };
    let meta = crate::pagination::PageMeta::new(items.len(), limit, has_more, next_cursor);
    Ok(Json(AdminListPostsResponse { meta, items }))
}


pub async fn admin_delete_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
) -> StatusCode {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return StatusCode::UNAUTHORIZED;
    };

    let Ok(row) = sqlx::query("SELECT media_file_id FROM playground_posts WHERE id = $1")
        .bind(post_id)
        .fetch_optional(&state.db)
        .await
    else {
        return StatusCode::INTERNAL_SERVER_ERROR;
    };

    let Some(row) = row else {
        return StatusCode::NOT_FOUND;
    };

    let media_file_id: String = row.try_get("media_file_id").unwrap_or_default();
    if sqlx::query("DELETE FROM playground_posts WHERE id = $1")
        .bind(post_id)
        .execute(&state.db)
        .await
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR;
    }

    if !media_file_id.is_empty() {
        let _ = sqlx::query("DELETE FROM playground_media WHERE drive_file_id = $1")
            .bind(&media_file_id)
            .execute(&state.db)
            .await;
        crate::media::delete_object_best_effort(&state, &media_file_id).await;
    }

    let ip = client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "playground.post.moderated",
        &admin_user,
        &ip,
        &format!("Admin menghapus post Playground #{post_id}"),
    )
    .await;

    StatusCode::NO_CONTENT
}


pub async fn admin_delete_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(comment_id): Path<i32>,
) -> StatusCode {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return StatusCode::UNAUTHORIZED;
    };

    let Ok(res) = sqlx::query("DELETE FROM playground_comments WHERE id = $1")
        .bind(comment_id)
        .execute(&state.db)
        .await
    else {
        return StatusCode::INTERNAL_SERVER_ERROR;
    };

    if res.rows_affected() == 0 {
        return StatusCode::NOT_FOUND;
    }

    let ip = client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "playground.comment.moderated",
        &admin_user,
        &ip,
        &format!("Admin menghapus komentar Playground #{comment_id}"),
    )
    .await;

    StatusCode::NO_CONTENT
}

// --- Mutual Friendship Handlers ---

