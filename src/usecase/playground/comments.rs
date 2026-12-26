use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use std::{
    collections::HashSet,
    time::Duration,
};

use crate::{
    constant::playground::MAX_COMMENT_CHARS,
    helper::pagination::{clamp_limit, parse_i32_cursor, PageMeta},
    model::{
        error::{action_err, ActionError},
        playground::{
            comments::{
                CreateCommentRequest, ListCommentsQuery, ListCommentsResponse, PublicCommentItem,
            },
            common::PublicAuthor,
        },
    },
    repository::playground::comments as comments_repo,
    usecase::playground::common::{
        can_view_email, can_view_post, load_accepted_friend_ids, sanitize_plain_text,
        verify_playground_user,
    },
    AppState,
};

pub async fn list_comments(
    state: &AppState,
    headers: &HeaderMap,
    post_id: i32,
    query: ListCommentsQuery,
) -> Result<Json<ListCommentsResponse>, StatusCode> {
    let viewer = verify_playground_user(state, headers).await;
    let viewer_id = viewer.as_ref().map(|u| u.id);
    let limit = clamp_limit(query.limit, 100, 200);
    let cursor = parse_i32_cursor(query.cursor.as_deref());

    let post_row = comments_repo::find_post_access(&state.db, post_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(post_row) = post_row else {
        return Err(StatusCode::NOT_FOUND);
    };

    let post_owner_id = post_row.user_id;
    let visibility = post_row.visibility;
    if !can_view_post(&state.db, post_owner_id, &visibility, viewer_id).await {
        return Err(StatusCode::FORBIDDEN);
    }

    let rows = comments_repo::list_comments(&state.db, post_id, cursor, limit)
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
            let author_id: i32 = r.user_id.unwrap_or(0);
            let created_at: DateTime<Utc> = r.created_at.unwrap_or_else(Utc::now);
            let author_email: String = r.author_email;
            let author_email_visibility: String = r.author_email_visibility;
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
                id: r.id.unwrap_or(0),
                post_id: r.post_id.unwrap_or(post_id),
                content_text: r.content_text.unwrap_or_default(),
                created_at: created_at.to_rfc3339(),
                updated_at: r.updated_at.map(|dt| dt.to_rfc3339()),
                author: PublicAuthor {
                    id: author_id,
                    name: r.author_name,
                    avatar_url: r.author_avatar_url,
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
    let meta = PageMeta::new(items.len(), limit, has_more, next_cursor);
    Ok(Json(ListCommentsResponse { meta, items }))
}

pub async fn create_comment(
    state: &AppState,
    headers: &HeaderMap,
    post_id: i32,
    payload: CreateCommentRequest,
) -> Result<(StatusCode, Json<PublicCommentItem>), (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google untuk berkomentar.",
        ));
    };

    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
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

    let post_row = comments_repo::find_post_access(&state.db, post_id)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal memeriksa postingan.",
            )
        })?;

    let Some(post_row) = post_row else {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Postingan tidak ditemukan.",
        ));
    };

    let author_id = post_row.user_id;
    let visibility = post_row.visibility;
    if !can_view_post(&state.db, author_id, &visibility, Some(user.id)).await {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Anda tidak memiliki izin mengomentari postingan ini.",
        ));
    }

    let content_text = sanitize_plain_text(&payload.content_text, MAX_COMMENT_CHARS, false)
        .map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;

    let is_duplicate =
        comments_repo::is_duplicate_comment(&state.db, post_id, user.id, &content_text).await;

    if is_duplicate {
        return Err(action_err(
            StatusCode::TOO_MANY_REQUESTS,
            "Komentar duplikat terdeteksi. Tunggu beberapa saat.",
        ));
    }

    let row = comments_repo::insert_comment(&state.db, post_id, user.id, &content_text)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan komentar."))?;

    // Gamification (best-effort): daily streak + first-comment achievement.
    crate::usecase::playground::streak::touch_streak(state, user.id).await;
    crate::usecase::playground::streak::unlock(state, user.id, "first_comment").await;

    let comment_id = row.id;
    let created_at = row.created_at;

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
    state: &AppState,
    headers: &HeaderMap,
    comment_id: i32,
    payload: CreateCommentRequest,
) -> Result<Json<PublicCommentItem>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google terlebih dahulu.",
        ));
    };

    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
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

    let row = comments_repo::find_comment_for_edit(&state.db, comment_id)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal memeriksa komentar.",
            )
        })?;

    let Some(row) = row else {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Komentar tidak ditemukan.",
        ));
    };

    let owner_id = row.user_id;
    if owner_id != user.id {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Anda hanya dapat mengedit komentar milik Anda sendiri.",
        ));
    }

    let content_text = sanitize_plain_text(&payload.content_text, MAX_COMMENT_CHARS, false)
        .map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;

    let now = Utc::now();
    comments_repo::update_comment_content(&state.db, comment_id, &content_text, now)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal memperbarui komentar.",
            )
        })?;

    let post_id = row.post_id;
    let created_at: DateTime<Utc> = row.created_at.unwrap_or(now);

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
    state: &AppState,
    headers: &HeaderMap,
    comment_id: i32,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let row = comments_repo::find_comment_permissions(&state.db, comment_id)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal memeriksa komentar.",
            )
        })?;

    let Some(row) = row else {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Komentar tidak ditemukan.",
        ));
    };

    let comment_owner_id = row.comment_owner_id;
    let post_owner_id = row.post_owner_id;
    if user.id != comment_owner_id && user.id != post_owner_id {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Anda tidak memiliki izin untuk menghapus komentar ini.",
        ));
    }

    comments_repo::delete_comment_row(&state.db, comment_id)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menghapus komentar.",
            )
        })?;

    Ok(StatusCode::NO_CONTENT)
}
