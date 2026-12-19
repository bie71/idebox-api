use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::{
    collections::HashSet,
    time::Duration,
};

use crate::{
    error::{action_err, ActionError},
    AppState,
};
use super::*;


#[derive(Deserialize)]
pub struct CreateCommentRequest {
    pub content_text: String,
}


#[derive(Serialize)]
pub struct PublicCommentItem {
    pub id: i32,
    pub post_id: i32,
    pub content_text: String,
    pub created_at: String,
    pub updated_at: Option<String>,
    pub author: PublicAuthor,
    pub can_edit: bool,
    pub can_delete: bool,
}


#[derive(Deserialize)]
pub struct ListCommentsQuery {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
}


#[derive(Serialize)]
pub struct ListCommentsResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<PublicCommentItem>,
}


pub async fn list_comments(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
    Query(query): Query<ListCommentsQuery>,
) -> Result<Json<ListCommentsResponse>, StatusCode> {
    let viewer = verify_playground_user(&state, &headers).await;
    let viewer_id = viewer.as_ref().map(|u| u.id);
    let limit = crate::pagination::clamp_limit(query.limit, 100, 200);
    let cursor = crate::pagination::parse_i32_cursor(query.cursor.as_deref());

    let post_row = sqlx::query(
        "SELECT p.user_id, p.visibility
         FROM playground_posts p
         JOIN playground_users u ON u.id = p.user_id
         WHERE p.id = $1 AND u.status = 'active'",
    )
    .bind(post_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(post_row) = post_row else {
        return Err(StatusCode::NOT_FOUND);
    };

    let post_owner_id: i32 = post_row.try_get("user_id").unwrap_or(0);
    let visibility: String = post_row
        .try_get("visibility")
        .unwrap_or_else(|_| "public".to_string());
    if !can_view_post(&state.db, post_owner_id, &visibility, viewer_id).await {
        return Err(StatusCode::FORBIDDEN);
    }

    let rows = sqlx::query(
        "SELECT c.id, c.post_id, c.user_id, c.content_text, c.created_at, c.updated_at,
                u.name AS author_name, u.avatar_url AS author_avatar_url,
                u.email AS author_email, u.email_visibility AS author_email_visibility
         FROM playground_comments c
         JOIN playground_users u ON u.id = c.user_id
         WHERE c.post_id = $1 AND u.status = 'active'
           AND ($2::int IS NULL OR c.id > $2)
         ORDER BY c.id ASC
         LIMIT $3",
    )
    .bind(post_id)
    .bind(cursor)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let viewer_friend_ids = match viewer_id {
        Some(vid) => load_accepted_friend_ids(&state.db, vid).await,
        None => HashSet::new(),
    };

    let items: Vec<PublicCommentItem> = rows
        .into_iter()
        .map(|r| {
            let author_id: i32 = r.try_get("user_id").unwrap_or(0);
            let created_at: DateTime<Utc> =
                r.try_get("created_at").unwrap_or_else(|_| Utc::now());
            let updated_at: Option<DateTime<Utc>> = r.try_get("updated_at").ok().flatten();
            let author_email: String = r.try_get("author_email").unwrap_or_default();
            let author_email_visibility: String = r
                .try_get("author_email_visibility")
                .unwrap_or_else(|_| "private".to_string());
            let visible_email = if can_view_email(
                author_id,
                &author_email_visibility,
                viewer_id,
                &viewer_friend_ids,
            ) {
                Some(author_email)
            } else {
                None
            };
            PublicCommentItem {
                id: r.try_get("id").unwrap_or(0),
                post_id: r.try_get("post_id").unwrap_or(post_id),
                content_text: r.try_get("content_text").unwrap_or_default(),
                created_at: created_at.to_rfc3339(),
                updated_at: updated_at.map(|dt| dt.to_rfc3339()),
                author: PublicAuthor {
                    id: author_id,
                    name: r.try_get("author_name").unwrap_or_default(),
                    avatar_url: r.try_get("author_avatar_url").unwrap_or_default(),
                    email: visible_email,
                },
                can_edit: viewer_id == Some(author_id),
                can_delete: viewer_id == Some(author_id) || viewer_id == Some(post_owner_id),
            }
        })
        .collect();

    let next_cursor = if has_more {
        items.last().map(|c| c.id.to_string())
    } else {
        None
    };
    let meta = crate::pagination::PageMeta::new(items.len(), limit, has_more, next_cursor);
    Ok(Json(ListCommentsResponse { meta, items }))
}


pub async fn create_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
    Json(payload): Json<CreateCommentRequest>,
) -> Result<(StatusCode, Json<PublicCommentItem>), (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google untuk berkomentar.",
        ));
    };

    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("comment:user:{}", user.id),
        Duration::from_secs(3600),
        30,
        Some(Duration::from_secs(5)),
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let post_row = sqlx::query(
        "SELECT p.user_id, p.visibility
         FROM playground_posts p
         JOIN playground_users u ON u.id = p.user_id
         WHERE p.id = $1 AND u.status = 'active'",
    )
    .bind(post_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa postingan."))?;

    let Some(post_row) = post_row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Postingan tidak ditemukan."));
    };

    let author_id: i32 = post_row.try_get("user_id").unwrap_or(0);
    let visibility: String = post_row
        .try_get("visibility")
        .unwrap_or_else(|_| "public".to_string());
    if !can_view_post(&state.db, author_id, &visibility, Some(user.id)).await {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Anda tidak memiliki izin mengomentari postingan ini.",
        ));
    }

    let content_text = sanitize_plain_text(&payload.content_text, MAX_COMMENT_CHARS, false)
        .map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;

    let is_duplicate: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM playground_comments
            WHERE post_id = $1 AND user_id = $2
              AND content_text = $3
              AND created_at > NOW() - INTERVAL '2 minutes'
        )",
    )
    .bind(post_id)
    .bind(user.id)
    .bind(&content_text)
    .fetch_one(&state.db)
    .await
    .unwrap_or(false);

    if is_duplicate {
        return Err(action_err(
            StatusCode::TOO_MANY_REQUESTS,
            "Komentar duplikat terdeteksi. Tunggu beberapa saat.",
        ));
    }

    let row = sqlx::query(
        "INSERT INTO playground_comments (post_id, user_id, content_text)
         VALUES ($1, $2, $3)
         RETURNING id, created_at",
    )
    .bind(post_id)
    .bind(user.id)
    .bind(&content_text)
    .fetch_one(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan komentar."))?;

    let comment_id: i32 = row.try_get("id").unwrap_or(0);
    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());

    Ok((
        StatusCode::CREATED,
        Json(PublicCommentItem {
            id: comment_id,
            post_id,
            content_text,
            created_at: created_at.to_rfc3339(),
            updated_at: None,
            author: PublicAuthor {
                id: user.id,
                name: user.name,
                avatar_url: user.avatar_url,
                email: if can_view_email(
                    user.id,
                    &user.email_visibility,
                    Some(user.id),
                    &HashSet::new(),
                ) {
                    Some(user.email.clone())
                } else {
                    None
                },
            },
            can_edit: true,
            can_delete: true,
        }),
    ))
}


pub async fn update_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(comment_id): Path<i32>,
    Json(payload): Json<CreateCommentRequest>,
) -> Result<Json<PublicCommentItem>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google terlebih dahulu.",
        ));
    };

    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("edit_comment:user:{}", user.id),
        Duration::from_secs(3600),
        40,
        Some(Duration::from_secs(3)),
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let row = sqlx::query(
        "SELECT c.id, c.post_id, c.user_id, c.created_at, p.user_id AS post_owner_id
         FROM playground_comments c
         JOIN playground_posts p ON p.id = c.post_id
         WHERE c.id = $1",
    )
    .bind(comment_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa komentar."))?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Komentar tidak ditemukan."));
    };

    let owner_id: i32 = row.try_get("user_id").unwrap_or(0);
    if owner_id != user.id {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Anda hanya dapat mengedit komentar milik Anda sendiri.",
        ));
    }

    let content_text = sanitize_plain_text(&payload.content_text, MAX_COMMENT_CHARS, false)
        .map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;

    let now = Utc::now();
    sqlx::query(
        "UPDATE playground_comments
         SET content_text = $1, updated_at = $2
         WHERE id = $3",
    )
    .bind(&content_text)
    .bind(now)
    .bind(comment_id)
    .execute(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui komentar."))?;

    let post_id: i32 = row.try_get("post_id").unwrap_or(0);
    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or(now);

    Ok(Json(PublicCommentItem {
        id: comment_id,
        post_id,
        content_text,
        created_at: created_at.to_rfc3339(),
        updated_at: Some(now.to_rfc3339()),
        author: PublicAuthor {
            id: user.id,
            name: user.name,
            avatar_url: user.avatar_url,
            email: if can_view_email(
                user.id,
                &user.email_visibility,
                Some(user.id),
                &HashSet::new(),
            ) {
                Some(user.email.clone())
            } else {
                None
            },
        },
        can_edit: true,
        can_delete: true,
    }))
}


pub async fn delete_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(comment_id): Path<i32>,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let row = sqlx::query(
        "SELECT c.user_id AS comment_owner_id, p.user_id AS post_owner_id
         FROM playground_comments c
         JOIN playground_posts p ON p.id = c.post_id
         WHERE c.id = $1",
    )
    .bind(comment_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa komentar."))?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Komentar tidak ditemukan."));
    };

    let comment_owner_id: i32 = row.try_get("comment_owner_id").unwrap_or(0);
    let post_owner_id: i32 = row.try_get("post_owner_id").unwrap_or(0);
    if user.id != comment_owner_id && user.id != post_owner_id {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Anda tidak memiliki izin untuk menghapus komentar ini.",
        ));
    }

    sqlx::query("DELETE FROM playground_comments WHERE id = $1")
        .bind(comment_id)
        .execute(&state.db)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghapus komentar."))?;

    Ok(StatusCode::NO_CONTENT)
}

// =============================================================================
// ADMIN DASHBOARD INSPECTION & MODERATION ENDPOINTS
// =============================================================================

