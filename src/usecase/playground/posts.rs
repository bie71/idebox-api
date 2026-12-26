use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use crate::{
    constant::playground::{
        ALLOWED_REACTIONS, ALLOWED_STYLE_PRESETS, MAX_STYLED_TEXT_CHARS, MAX_TEXT_CHARS,
    },
    helper::{
        client_ip,
        pagination::{clamp_limit, PageMeta},
    },
    model::{
        error::{action_err, ActionError},
        playground::{
            common::PublicAuthor,
            posts::{
                CreatePostRequest, ListPostsQuery, ListPostsResponse, PublicPostItem,
                ReactRequest, ReactResponse, ReactionBreakdown, UpdatePostVisibilityRequest,
                UpdatePostVisibilityResponse,
            },
        },
    },
    repository::playground::posts as posts_repo,
    usecase::playground::common::{
        build_playground_media_url, can_view_email, can_view_post, load_accepted_friend_ids,
        normalize_text_align, normalize_text_style, normalize_visibility, sanitize_plain_text,
        verify_playground_user,
    },
    AppState,
};

pub async fn list_posts(
    state: &AppState,
    headers: &HeaderMap,
    query: ListPostsQuery,
) -> Result<Json<ListPostsResponse>, StatusCode> {
    let viewer = verify_playground_user(state, headers).await;
    let viewer_id = viewer.as_ref().map(|u| u.id);
    let limit = clamp_limit(query.limit, 20, 50);
    let filter = query
        .filter
        .as_deref()
        .map(str::trim)
        .map(str::to_lowercase)
        .unwrap_or_else(|| "all".to_string());

    if !matches!(filter.as_str(), "all" | "friends" | "mine") {
        return Err(StatusCode::BAD_REQUEST);
    }

    if matches!(filter.as_str(), "friends" | "mine") && viewer_id.is_none() {
        return Ok(Json(ListPostsResponse {
            meta: PageMeta::new(0, limit, false, None),
            items: Vec::new(),
        }));
    }

    let rows = posts_repo::list_posts(
        &state.db,
        query.cursor,
        query.user_id,
        viewer_id,
        &filter,
        limit,
    )
    .await
    .map_err(|e| {
        tracing::error!("list playground posts failed: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let has_more = rows.len() as i64 > limit;
    let rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let post_ids: Vec<i32> = rows.iter().map(|r| r.id).collect();

    let breakdowns = posts_repo::load_reaction_breakdowns(&state.db, &post_ids).await;
    let viewer_friend_ids = match viewer_id {
        Some(vid) => load_accepted_friend_ids(&state.db, vid).await,
        None => HashSet::new(),
    };

    let viewer_reactions = if let (Some(vid), false) = (viewer_id, post_ids.is_empty()) {
        posts_repo::load_viewer_reactions(&state.db, vid, &post_ids).await
    } else {
        HashMap::new()
    };

    let base_url = state.public_base_url.trim_end_matches('/');
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let id = r.id;
        let author_id = r.user_id;
        let visibility = r.visibility;
        let media_file_id = r.media_file_id;
        let media_url = build_playground_media_url(base_url, &media_file_id, &visibility);
        let created_at = r.created_at;
        let (reactions_count, reactions_breakdown) =
            breakdowns.get(&id).cloned().unwrap_or_default();
        let is_owner = viewer_id == Some(author_id);
        let author_email = r.author_email;
        let author_email_visibility = r.author_email_visibility;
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

        items.push(PublicPostItem {
            id,
            post_type: r.post_type,
            content_text: r.content_text,
            style_preset: r.style_preset,
            text_style: r.text_style,
            text_align: r.text_align,
            visibility,
            media_file_id,
            media_url,
            created_at: created_at.to_rfc3339(),
            author: PublicAuthor {
                id: author_id,
                name: r.author_name,
                avatar_url: r.author_avatar_url,
                email: visible_email,
            },
            reactions_count,
            reactions_breakdown,
            comments_count: r.comments_count,
            viewer_reaction: viewer_reactions.get(&id).cloned(),
            can_edit: is_owner,
            can_delete: is_owner,
        });
    }

    let next_cursor = if has_more {
        items.last().map(|p| p.id.to_string())
    } else {
        None
    };
    let meta = PageMeta::new(items.len(), limit, has_more, next_cursor);

    Ok(Json(ListPostsResponse { meta, items }))
}

pub async fn create_post(
    state: &AppState,
    headers: &HeaderMap,
    payload: CreatePostRequest,
) -> Result<(StatusCode, Json<PublicPostItem>), (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google untuk membuat postingan.",
        ));
    };

    let ip = client_ip(headers);
    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("post:user:{}", user.id),
        Duration::from_secs(3600),
        10,
        Some(Duration::from_secs(20)),
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }
    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("post:ip:{ip}"),
        Duration::from_secs(3600),
        25,
        None,
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let visibility = normalize_visibility(&payload.visibility)
        .ok_or_else(|| {
            action_err(
                StatusCode::BAD_REQUEST,
                "Privasi postingan harus 'public', 'friends', atau 'private'.",
            )
        })?
        .to_string();

    let post_type = payload.post_type.trim().to_lowercase();
    let (content_text, style_preset, text_style, text_align, media_file_id, uploaded_media_vis) =
        match post_type.as_str() {
            "text" => {
                let text = sanitize_plain_text(&payload.content_text, MAX_TEXT_CHARS, false)
                    .map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;
                (
                    text,
                    String::new(),
                    "classic".to_string(),
                    "center".to_string(),
                    String::new(),
                    None,
                )
            }
            "styled_text" => {
                let text =
                    sanitize_plain_text(&payload.content_text, MAX_STYLED_TEXT_CHARS, false)
                        .map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;
                let preset = payload.style_preset.trim().to_lowercase();
                if !ALLOWED_STYLE_PRESETS.contains(&preset.as_str()) {
                    return Err(action_err(
                        StatusCode::BAD_REQUEST,
                        "Preset background styled text tidak valid.",
                    ));
                }
                let tstyle = normalize_text_style(&payload.text_style)
                    .ok_or_else(|| action_err(StatusCode::BAD_REQUEST, "Gaya font tidak valid."))?
                    .to_string();
                let talign = normalize_text_align(&payload.text_align)
                    .ok_or_else(|| {
                        action_err(StatusCode::BAD_REQUEST, "Perataan teks tidak valid.")
                    })?
                    .to_string();
                (text, preset, tstyle, talign, String::new(), None)
            }
            "image" => {
                let text = sanitize_plain_text(&payload.content_text, MAX_TEXT_CHARS, true)
                    .map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;
                let fid = payload.media_file_id.trim().to_string();
                if !crate::helper::media::valid_media_id(&fid) {
                    return Err(action_err(
                        StatusCode::BAD_REQUEST,
                        "ID media gambar tidak valid.",
                    ));
                }
                let media_vis = posts_repo::find_owned_unattached_media_visibility(
                    &state.db,
                    &fid,
                    user.id,
                )
                .await
                .map_err(|_| {
                    action_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Gagal memverifikasi media.",
                    )
                })?;

                let Some(media_vis) = media_vis else {
                    return Err(action_err(
                        StatusCode::BAD_REQUEST,
                        "Media gambar tidak ditemukan atau bukan milik Anda.",
                    ));
                };
                (
                    text,
                    String::new(),
                    "classic".to_string(),
                    "center".to_string(),
                    fid,
                    Some(media_vis),
                )
            }
            _ => {
                return Err(action_err(
                    StatusCode::BAD_REQUEST,
                    "Tipe post harus 'text', 'styled_text', atau 'image'.",
                ));
            }
        };

    if !content_text.is_empty() {
        let is_duplicate = posts_repo::is_duplicate_post(&state.db, user.id, &content_text).await;

        if is_duplicate {
            return Err(action_err(
                StatusCode::TOO_MANY_REQUESTS,
                "Postingan duplikat terdeteksi. Ubah teks atau tunggu beberapa menit.",
            ));
        }
    }

    let row = posts_repo::insert_post(
        &state.db,
        user.id,
        &post_type,
        &content_text,
        &style_preset,
        &text_style,
        &text_align,
        &visibility,
        &media_file_id,
    )
    .await
    .map_err(|e| {
        tracing::error!("create playground post failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan postingan.")
    })?;

    // Gamification (best-effort): daily streak + first-post achievement.
    crate::usecase::playground::streak::touch_streak(state, user.id).await;
    crate::usecase::playground::streak::unlock(state, user.id, "first_post").await;

    let post_id = row.id;
    let created_at = row.created_at;

    if !media_file_id.is_empty() {
        let _ = posts_repo::attach_post_media(&state.db, post_id, &visibility, &media_file_id).await;

        if let Some(prev_vis) = uploaded_media_vis {
            let was_private = prev_vis == "private";
            let is_private = visibility == "private";
            if was_private != is_private {
                crate::usecase::media::sync_public_access(state, &media_file_id, !is_private).await;
            }
        }
    }

    let base_url = state.public_base_url.trim_end_matches('/');
    let media_url = build_playground_media_url(base_url, &media_file_id, &visibility);

    Ok((
        StatusCode::CREATED,
        Json(PublicPostItem {
            id: post_id,
            post_type,
            content_text,
            style_preset,
            text_style,
            text_align,
            visibility,
            media_file_id,
            media_url,
            created_at: created_at.to_rfc3339(),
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
            reactions_count: 0,
            reactions_breakdown: ReactionBreakdown::default(),
            comments_count: 0,
            viewer_reaction: None,
            can_edit: true,
            can_delete: true,
        }),
    ))
}

pub async fn delete_post(
    state: &AppState,
    headers: &HeaderMap,
    post_id: i32,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let row = posts_repo::find_post_for_delete(&state.db, post_id)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membaca post."))?;

    let Some(row) = row else {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Postingan tidak ditemukan.",
        ));
    };

    let owner_id = row.user_id;
    if owner_id != user.id {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Anda hanya dapat menghapus postingan Anda sendiri.",
        ));
    }

    let media_file_id = row.media_file_id;
    posts_repo::delete_post_row(&state.db, post_id)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menghapus postingan.",
            )
        })?;

    if !media_file_id.is_empty() {
        let _ = posts_repo::delete_media_by_drive_id(&state.db, &media_file_id).await;
        crate::usecase::media::delete_object_best_effort(state, &media_file_id).await;
    }

    Ok(StatusCode::NO_CONTENT)
}

pub async fn update_post_visibility(
    state: &AppState,
    headers: &HeaderMap,
    post_id: i32,
    payload: UpdatePostVisibilityRequest,
) -> Result<Json<UpdatePostVisibilityResponse>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("post-vis:user:{}", user.id),
        Duration::from_secs(300),
        30,
        None,
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let new_visibility = normalize_visibility(&payload.visibility).ok_or_else(|| {
        action_err(
            StatusCode::BAD_REQUEST,
            "Privasi postingan harus 'public', 'friends', atau 'private'.",
        )
    })?;

    let row = posts_repo::find_post_for_visibility(&state.db, post_id)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal membaca postingan.",
            )
        })?;

    let Some(row) = row else {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Postingan tidak ditemukan.",
        ));
    };

    let owner_id = row.user_id;
    if owner_id != user.id {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Anda hanya dapat mengubah privasi postingan Anda sendiri.",
        ));
    }

    let old_visibility = row.visibility;
    let media_file_id = row.media_file_id;

    if old_visibility != new_visibility {
        posts_repo::update_post_visibility(&state.db, post_id, new_visibility)
            .await
            .map_err(|_| {
                action_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Gagal memperbarui privasi postingan.",
                )
            })?;

        if !media_file_id.is_empty() {
            let _ =
                posts_repo::update_media_visibility(&state.db, &media_file_id, new_visibility).await;

            let was_private = old_visibility == "private";
            let is_private = new_visibility == "private";
            if was_private != is_private {
                crate::usecase::media::sync_public_access(state, &media_file_id, !is_private).await;
            }
        }
    }

    let base_url = state.public_base_url.trim_end_matches('/');
    let media_url = build_playground_media_url(base_url, &media_file_id, new_visibility);

    Ok(Json(UpdatePostVisibilityResponse {
        ok: true,
        post_id,
        visibility: new_visibility.to_string(),
        media_url,
    }))
}

pub async fn toggle_reaction(
    state: &AppState,
    headers: &HeaderMap,
    post_id: i32,
    payload: ReactRequest,
) -> Result<Json<ReactResponse>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google untuk memberi reaction.",
        ));
    };

    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("react:user:{}", user.id),
        Duration::from_secs(300),
        60,
        None,
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let rtype = payload.reaction_type.trim().to_lowercase();
    if !ALLOWED_REACTIONS.contains(&rtype.as_str()) {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Tipe reaction tidak valid.",
        ));
    }

    let post_row = posts_repo::find_post_access(&state.db, post_id)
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
            "Anda tidak memiliki izin melihat postingan ini.",
        ));
    }

    let existing = posts_repo::find_reaction(&state.db, post_id, user.id).await;

    // Gamification (best-effort): daily streak + first-reaction achievement.
    crate::usecase::playground::streak::touch_streak(state, user.id).await;
    crate::usecase::playground::streak::unlock(state, user.id, "first_reaction").await;

    let viewer_reaction = if existing.as_deref() == Some(rtype.as_str()) {
        posts_repo::delete_reaction(&state.db, post_id, user.id)
            .await
            .map_err(|_| {
                action_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Gagal membatalkan reaction.",
                )
            })?;
        None
    } else {
        posts_repo::upsert_reaction(&state.db, post_id, user.id, &rtype)
            .await
            .map_err(|_| {
                action_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Gagal menyimpan reaction.",
                )
            })?;
        Some(rtype)
    };

    let breakdowns = posts_repo::load_reaction_breakdowns(&state.db, &[post_id]).await;
    let (reactions_count, reactions_breakdown) =
        breakdowns.get(&post_id).cloned().unwrap_or_default();

    Ok(Json(ReactResponse {
        ok: true,
        post_id,
        viewer_reaction,
        reactions_count,
        reactions_breakdown,
    }))
}
