use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use std::collections::HashMap;

use crate::{
    helper::{client_ip, pagination},
    model::{
        error::{action_err, ActionError},
        playground::admin::{
            AdminAuthorInfo, AdminCommentItem, AdminListPostsQuery, AdminListPostsResponse,
            AdminListUsersQuery, AdminListUsersResponse, AdminPlaygroundPostItem,
            AdminPlaygroundUserItem, AdminReactionUserItem, AdminUpdateUserRequest,
        },
    },
    repository::playground::admin as admin_repo,
    usecase::playground::common::build_playground_media_url,
    AppState,
};

pub async fn admin_list_users(
    state: &AppState,
    headers: &HeaderMap,
    query: AdminListUsersQuery,
) -> Result<Json<AdminListUsersResponse>, StatusCode> {
    if crate::usecase::auth::verify_admin_request(state, headers)
        .await
        .is_none()
    {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let limit = pagination::clamp_limit(query.limit, 50, 100);
    let cursor = pagination::decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor.as_ref().and_then(|(_, id)| id.parse::<i32>().ok());

    let rows = admin_repo::list_users(&state.db, cursor_ts, cursor_id, limit)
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
        let id = r.id;
        let last_login_at = r.last_login_at;
        last_cursor = Some(pagination::encode_ts_cursor(
            last_login_at.timestamp_micros(),
            &id.to_string(),
        ));
        users.push(AdminPlaygroundUserItem {
            id,
            email: r.email,
            name: r.name,
            avatar_url: r.avatar_url,
            status: r.status,
            created_at: r.created_at.to_rfc3339(),
            last_login_at: last_login_at.to_rfc3339(),
            posts_count: r.posts_count,
            comments_count: r.comments_count,
            reactions_given_count: r.reactions_given_count,
            reactions_received_count: r.reactions_received_count,
        });
    }

    let meta = pagination::PageMeta::new(
        users.len(),
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );

    Ok(Json(AdminListUsersResponse { meta, users }))
}

pub async fn admin_update_user_status(
    state: &AppState,
    headers: &HeaderMap,
    user_id: i32,
    payload: AdminUpdateUserRequest,
) -> Result<Json<AdminPlaygroundUserItem>, (StatusCode, Json<ActionError>)> {
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let status = payload.status.trim().to_lowercase();
    if !matches!(status.as_str(), "active" | "banned") {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Status harus 'active' atau 'banned'.",
        ));
    }

    let row = admin_repo::update_user_status(&state.db, user_id, &status)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui status user."))?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "User Playground tidak ditemukan."));
    };

    if status == "banned" {
        admin_repo::delete_user_sessions(&state.db, user_id).await;
    }

    let email: String = row.email;
    let ip = client_ip(headers);
    crate::service::audit::record_log(
        &state.db,
        "playground.user.status",
        &admin_user,
        &ip,
        &format!("Ubah status user Playground '{email}' -> {status}"),
    )
    .await;

    Ok(Json(AdminPlaygroundUserItem {
        id: row.id,
        email,
        name: row.name,
        avatar_url: row.avatar_url,
        status,
        created_at: row.created_at.to_rfc3339(),
        last_login_at: row.last_login_at.to_rfc3339(),
        posts_count: 0,
        comments_count: 0,
        reactions_given_count: 0,
        reactions_received_count: 0,
    }))
}

pub async fn admin_list_posts(
    state: &AppState,
    headers: &HeaderMap,
    query: AdminListPostsQuery,
) -> Result<Json<AdminListPostsResponse>, StatusCode> {
    if crate::usecase::auth::verify_admin_request(state, headers)
        .await
        .is_none()
    {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let limit = pagination::clamp_limit(query.limit, 50, 100);
    let cursor = pagination::parse_i32_cursor(query.cursor.as_deref());
    let q_pattern = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{s}%"));

    let rows = admin_repo::list_posts(
        &state.db,
        query.user_id,
        q_pattern.as_deref(),
        cursor,
        limit,
    )
    .await
    .map_err(|e| {
        tracing::error!("admin list playground posts failed: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let has_more = rows.len() as i64 > limit;
    let rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let post_ids: Vec<i32> = rows.iter().map(|r| r.id).collect();

    let breakdowns = admin_repo::load_reaction_breakdowns(&state.db, &post_ids).await;

    let mut reactions_by_post: HashMap<i32, Vec<AdminReactionUserItem>> = HashMap::new();
    let mut comments_by_post: HashMap<i32, Vec<AdminCommentItem>> = HashMap::new();

    if !post_ids.is_empty() {
        let rrows = admin_repo::list_reactions_for_posts(&state.db, &post_ids)
            .await
            .unwrap_or_default();
        for rr in rrows {
            reactions_by_post
                .entry(rr.post_id)
                .or_default()
                .push(AdminReactionUserItem {
                    user_id: rr.user_id,
                    name: rr.name,
                    email: rr.email,
                    avatar_url: rr.avatar_url,
                    reaction_type: rr.reaction_type,
                    created_at: rr.created_at.to_rfc3339(),
                });
        }

        let crows = admin_repo::list_comments_for_posts(&state.db, &post_ids)
            .await
            .unwrap_or_default();
        for cr in crows {
            comments_by_post
                .entry(cr.post_id)
                .or_default()
                .push(AdminCommentItem {
                    id: cr.id,
                    post_id: cr.post_id,
                    user_id: cr.user_id,
                    author_name: cr.author_name,
                    author_email: cr.author_email,
                    author_avatar_url: cr.author_avatar_url,
                    content_text: cr.content_text,
                    created_at: cr.created_at.to_rfc3339(),
                    updated_at: cr.updated_at.map(|dt| dt.to_rfc3339()),
                });
        }
    }

    let base_url = state.public_base_url.trim_end_matches('/');
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let id = r.id;
        let media_url = build_playground_media_url(base_url, &r.media_file_id, &r.visibility);
        let (reactions_count, reactions_breakdown) =
            breakdowns.get(&id).cloned().unwrap_or_default();
        let reactions_users = reactions_by_post.remove(&id).unwrap_or_default();
        let comments = comments_by_post.remove(&id).unwrap_or_default();
        let comments_count = comments.len() as i64;

        items.push(AdminPlaygroundPostItem {
            id,
            post_type: r.post_type,
            content_text: r.content_text,
            style_preset: r.style_preset,
            text_style: r.text_style,
            text_align: r.text_align,
            visibility: r.visibility,
            media_file_id: r.media_file_id,
            media_url,
            created_at: r.created_at.to_rfc3339(),
            author: AdminAuthorInfo {
                id: r.user_id,
                name: r.author_name,
                email: r.author_email,
                avatar_url: r.author_avatar_url,
                status: r.author_status,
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
    let meta = pagination::PageMeta::new(items.len(), limit, has_more, next_cursor);
    Ok(Json(AdminListPostsResponse { meta, items }))
}

pub async fn admin_delete_post(
    state: &AppState,
    headers: &HeaderMap,
    post_id: i32,
) -> StatusCode {
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        return StatusCode::UNAUTHORIZED;
    };

    let Ok(row) = admin_repo::find_post_media(&state.db, post_id).await else {
        return StatusCode::INTERNAL_SERVER_ERROR;
    };

    let Some(media_file_id) = row else {
        return StatusCode::NOT_FOUND;
    };

    if admin_repo::delete_post(&state.db, post_id).await.is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR;
    }

    if !media_file_id.is_empty() {
        admin_repo::delete_media_by_file_id(&state.db, &media_file_id).await;
        crate::usecase::media::delete_object_best_effort(state, &media_file_id).await;
    }

    let ip = client_ip(headers);
    crate::service::audit::record_log(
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
    state: &AppState,
    headers: &HeaderMap,
    comment_id: i32,
) -> StatusCode {
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        return StatusCode::UNAUTHORIZED;
    };

    let Ok(rows_affected) = admin_repo::delete_comment(&state.db, comment_id).await else {
        return StatusCode::INTERNAL_SERVER_ERROR;
    };

    if rows_affected == 0 {
        return StatusCode::NOT_FOUND;
    }

    let ip = client_ip(headers);
    crate::service::audit::record_log(
        &state.db,
        "playground.comment.moderated",
        &admin_user,
        &ip,
        &format!("Admin menghapus komentar Playground #{comment_id}"),
    )
    .await;

    StatusCode::NO_CONTENT
}
