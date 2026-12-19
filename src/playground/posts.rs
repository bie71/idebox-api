use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use crate::{
    error::{action_err, ActionError},
    helpers::client_ip,
    AppState,
};
use super::*;


#[derive(Deserialize)]
pub struct ListPostsQuery {
    pub cursor: Option<i32>,
    pub limit: Option<i64>,
    pub user_id: Option<i32>,
    pub filter: Option<String>,
}


#[derive(Deserialize)]
pub struct CreatePostRequest {
    pub post_type: String,
    #[serde(default)]
    pub content_text: String,
    #[serde(default)]
    pub style_preset: String,
    #[serde(default)]
    pub text_style: String,
    #[serde(default)]
    pub text_align: String,
    #[serde(default)]
    pub visibility: String,
    #[serde(default)]
    pub media_file_id: String,
}


#[derive(Deserialize)]
pub struct UpdatePostVisibilityRequest {
    pub visibility: String,
}


#[derive(Deserialize)]
pub struct ReactRequest {
    pub reaction_type: String,
}


#[derive(Clone, Serialize)]
pub struct ReactionBreakdown {
    pub like: i64,
    pub love: i64,
    pub haha: i64,
    pub wow: i64,
    pub fire: i64,
}


impl Default for ReactionBreakdown {
    fn default() -> Self {
        Self {
            like: 0,
            love: 0,
            haha: 0,
            wow: 0,
            fire: 0,
        }
    }
}


#[derive(Serialize)]
pub struct PublicPostItem {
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
    pub author: PublicAuthor,
    pub reactions_count: i64,
    pub reactions_breakdown: ReactionBreakdown,
    pub comments_count: i64,
    pub viewer_reaction: Option<String>,
    pub can_edit: bool,
    pub can_delete: bool,
}


#[derive(Serialize)]
pub struct ListPostsResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<PublicPostItem>,
}


#[derive(Serialize)]
pub struct ReactResponse {
    pub ok: bool,
    pub post_id: i32,
    pub viewer_reaction: Option<String>,
    pub reactions_count: i64,
    pub reactions_breakdown: ReactionBreakdown,
}

// --- Admin Monitoring Types ---


pub(crate) async fn load_reaction_breakdowns(
    pool: &PgPool,
    post_ids: &[i32],
) -> HashMap<i32, (i64, ReactionBreakdown)> {
    let mut map: HashMap<i32, (i64, ReactionBreakdown)> = HashMap::new();
    if post_ids.is_empty() {
        return map;
    }

    let rows = sqlx::query(
        "SELECT post_id, reaction_type, COUNT(*)::bigint AS cnt
         FROM playground_reactions
         WHERE post_id = ANY($1)
         GROUP BY post_id, reaction_type",
    )
    .bind(post_ids)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    for row in rows {
        let pid: i32 = row.try_get("post_id").unwrap_or(0);
        let rtype: String = row.try_get("reaction_type").unwrap_or_default();
        let cnt: i64 = row.try_get("cnt").unwrap_or(0);
        let entry = map.entry(pid).or_insert_with(|| (0, ReactionBreakdown::default()));
        entry.0 += cnt;
        match rtype.as_str() {
            "like" => entry.1.like += cnt,
            "love" => entry.1.love += cnt,
            "haha" => entry.1.haha += cnt,
            "wow" => entry.1.wow += cnt,
            "fire" => entry.1.fire += cnt,
            _ => {}
        }
    }

    map
}


pub async fn list_posts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPostsQuery>,
) -> Result<Json<ListPostsResponse>, StatusCode> {
    let viewer = verify_playground_user(&state, &headers).await;
    let viewer_id = viewer.as_ref().map(|u| u.id);
    let limit = crate::pagination::clamp_limit(query.limit, 20, 50);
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
            meta: crate::pagination::PageMeta::new(0, limit, false, None),
            items: Vec::new(),
        }));
    }

    let rows = sqlx::query(
        "SELECT p.id, p.user_id, p.post_type, p.content_text, p.style_preset,
                p.text_style, p.text_align, p.visibility, p.media_file_id, p.created_at,
                u.name AS author_name, u.avatar_url AS author_avatar_url,
                u.email AS author_email, u.email_visibility AS author_email_visibility,
                (SELECT COUNT(*)::bigint FROM playground_comments c WHERE c.post_id = p.id) AS comments_count
         FROM playground_posts p
         JOIN playground_users u ON u.id = p.user_id
         WHERE u.status = 'active'
           AND ($1::int IS NULL OR p.id < $1)
           AND ($2::int IS NULL OR p.user_id = $2)
           AND (
             p.visibility = 'public'
             OR ($3::int IS NOT NULL AND p.user_id = $3)
             OR (
               $3::int IS NOT NULL
               AND p.visibility = 'friends'
               AND EXISTS (
                 SELECT 1 FROM playground_friendships f
                 WHERE f.status = 'accepted'
                   AND LEAST(f.requester_id, f.addressee_id) = LEAST($3::int, p.user_id)
                   AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($3::int, p.user_id)
               )
             )
           )
           AND (
             $4 = 'all'
             OR ($4 = 'mine' AND $3::int IS NOT NULL AND p.user_id = $3)
             OR (
               $4 = 'friends' AND $3::int IS NOT NULL AND (
                 p.user_id = $3
                 OR EXISTS (
                   SELECT 1 FROM playground_friendships f
                   WHERE f.status = 'accepted'
                     AND LEAST(f.requester_id, f.addressee_id) = LEAST($3::int, p.user_id)
                     AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($3::int, p.user_id)
                 )
               )
             )
           )
         ORDER BY p.id DESC
         LIMIT $5",
    )
    .bind(query.cursor)
    .bind(query.user_id)
    .bind(viewer_id)
    .bind(&filter)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("list playground posts failed: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let has_more = rows.len() as i64 > limit;
    let rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let post_ids: Vec<i32> = rows
        .iter()
        .filter_map(|r| r.try_get::<i32, _>("id").ok())
        .collect();

    let breakdowns = load_reaction_breakdowns(&state.db, &post_ids).await;
    let viewer_friend_ids = match viewer_id {
        Some(vid) => load_accepted_friend_ids(&state.db, vid).await,
        None => HashSet::new(),
    };

    let mut viewer_reactions: HashMap<i32, String> = HashMap::new();
    if let (Some(vid), false) = (viewer_id, post_ids.is_empty()) {
        let vrows = sqlx::query(
            "SELECT post_id, reaction_type
             FROM playground_reactions
             WHERE user_id = $1 AND post_id = ANY($2)",
        )
        .bind(vid)
        .bind(&post_ids)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
        for vr in vrows {
            if let (Ok(pid), Ok(rt)) = (vr.try_get("post_id"), vr.try_get("reaction_type")) {
                viewer_reactions.insert(pid, rt);
            }
        }
    }

    let base_url = state.public_base_url.trim_end_matches('/');
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let id: i32 = r.try_get("id").unwrap_or(0);
        let author_id: i32 = r.try_get("user_id").unwrap_or(0);
        let visibility: String = r
            .try_get("visibility")
            .unwrap_or_else(|_| "public".to_string());
        let media_file_id: String = r.try_get("media_file_id").unwrap_or_default();
        let media_url = build_playground_media_url(base_url, &media_file_id, &visibility);
        let created_at: DateTime<Utc> = r.try_get("created_at").unwrap_or_else(|_| Utc::now());
        let (reactions_count, reactions_breakdown) =
            breakdowns.get(&id).cloned().unwrap_or_default();
        let is_owner = viewer_id == Some(author_id);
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

        items.push(PublicPostItem {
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
            author: PublicAuthor {
                id: author_id,
                name: r.try_get("author_name").unwrap_or_default(),
                avatar_url: r.try_get("author_avatar_url").unwrap_or_default(),
                email: visible_email,
            },
            reactions_count,
            reactions_breakdown,
            comments_count: r.try_get("comments_count").unwrap_or(0),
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
    let meta = crate::pagination::PageMeta::new(items.len(), limit, has_more, next_cursor);

    Ok(Json(ListPostsResponse { meta, items }))
}


pub async fn create_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<CreatePostRequest>,
) -> Result<(StatusCode, Json<PublicPostItem>), (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google untuk membuat postingan.",
        ));
    };

    let ip = client_ip(&headers);
    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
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
    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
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
        .ok_or_else(|| action_err(StatusCode::BAD_REQUEST, "Privasi postingan harus 'public', 'friends', atau 'private'."))?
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
                let text = sanitize_plain_text(&payload.content_text, MAX_STYLED_TEXT_CHARS, false)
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
                    .ok_or_else(|| action_err(StatusCode::BAD_REQUEST, "Perataan teks tidak valid."))?
                    .to_string();
                (text, preset, tstyle, talign, String::new(), None)
            }
            "image" => {
                let text = sanitize_plain_text(&payload.content_text, MAX_TEXT_CHARS, true)
                    .map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;
                let fid = payload.media_file_id.trim().to_string();
                if !crate::media::valid_media_id(&fid) {
                    return Err(action_err(
                        StatusCode::BAD_REQUEST,
                        "ID media gambar tidak valid.",
                    ));
                }
                let owned = sqlx::query(
                    "SELECT id, visibility FROM playground_media
                     WHERE drive_file_id = $1 AND user_id = $2 AND attached_post_id IS NULL",
                )
                .bind(&fid)
                .bind(user.id)
                .fetch_optional(&state.db)
                .await
                .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memverifikasi media."))?;

                let Some(media_row) = owned else {
                    return Err(action_err(
                        StatusCode::BAD_REQUEST,
                        "Media gambar tidak ditemukan atau bukan milik Anda.",
                    ));
                };
                let media_vis: String = media_row
                    .try_get("visibility")
                    .unwrap_or_else(|_| "public".to_string());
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
        let is_duplicate: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM playground_posts
                WHERE user_id = $1
                  AND content_text = $2
                  AND created_at > NOW() - INTERVAL '5 minutes'
            )",
        )
        .bind(user.id)
        .bind(&content_text)
        .fetch_one(&state.db)
        .await
        .unwrap_or(false);

        if is_duplicate {
            return Err(action_err(
                StatusCode::TOO_MANY_REQUESTS,
                "Postingan duplikat terdeteksi. Ubah teks atau tunggu beberapa menit.",
            ));
        }
    }

    let row = sqlx::query(
        "INSERT INTO playground_posts
            (user_id, post_type, content_text, style_preset, text_style, text_align, visibility, media_file_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING id, created_at",
    )
    .bind(user.id)
    .bind(&post_type)
    .bind(&content_text)
    .bind(&style_preset)
    .bind(&text_style)
    .bind(&text_align)
    .bind(&visibility)
    .bind(&media_file_id)
    .fetch_one(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("create playground post failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan postingan.")
    })?;

    let post_id: i32 = row.try_get("id").unwrap_or(0);
    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());

    if !media_file_id.is_empty() {
        let _ = sqlx::query(
            "UPDATE playground_media SET attached_post_id = $1, visibility = $2 WHERE drive_file_id = $3",
        )
        .bind(post_id)
        .bind(&visibility)
        .bind(&media_file_id)
        .execute(&state.db)
        .await;

        if let Some(prev_vis) = uploaded_media_vis {
            let was_private = prev_vis == "private";
            let is_private = visibility == "private";
            if was_private != is_private {
                crate::media::sync_public_access(&state, &media_file_id, !is_private)
                    .await;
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
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let row = sqlx::query("SELECT user_id, media_file_id FROM playground_posts WHERE id = $1")
        .bind(post_id)
        .fetch_optional(&state.db)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membaca post."))?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Postingan tidak ditemukan."));
    };

    let owner_id: i32 = row.try_get("user_id").unwrap_or(0);
    if owner_id != user.id {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Anda hanya dapat menghapus postingan Anda sendiri.",
        ));
    }

    let media_file_id: String = row.try_get("media_file_id").unwrap_or_default();
    sqlx::query("DELETE FROM playground_posts WHERE id = $1")
        .bind(post_id)
        .execute(&state.db)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghapus postingan."))?;

    if !media_file_id.is_empty() {
        let _ = sqlx::query("DELETE FROM playground_media WHERE drive_file_id = $1")
            .bind(&media_file_id)
            .execute(&state.db)
            .await;
        crate::media::delete_object_best_effort(&state, &media_file_id).await;
    }

    Ok(StatusCode::NO_CONTENT)
}


#[derive(Serialize)]
pub struct UpdatePostVisibilityResponse {
    pub ok: bool,
    pub post_id: i32,
    pub visibility: String,
    pub media_url: Option<String>,
}


pub async fn update_post_visibility(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
    Json(payload): Json<UpdatePostVisibilityRequest>,
) -> Result<Json<UpdatePostVisibilityResponse>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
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

    let row = sqlx::query(
        "SELECT user_id, visibility, media_file_id FROM playground_posts WHERE id = $1",
    )
    .bind(post_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membaca postingan."))?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Postingan tidak ditemukan."));
    };

    let owner_id: i32 = row.try_get("user_id").unwrap_or(0);
    if owner_id != user.id {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Anda hanya dapat mengubah privasi postingan Anda sendiri.",
        ));
    }

    let old_visibility: String = row
        .try_get("visibility")
        .unwrap_or_else(|_| "public".to_string());
    let media_file_id: String = row.try_get("media_file_id").unwrap_or_default();

    if old_visibility != new_visibility {
        sqlx::query("UPDATE playground_posts SET visibility = $1 WHERE id = $2")
            .bind(new_visibility)
            .bind(post_id)
            .execute(&state.db)
            .await
            .map_err(|_| {
                action_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Gagal memperbarui privasi postingan.",
                )
            })?;

        if !media_file_id.is_empty() {
            let _ = sqlx::query(
                "UPDATE playground_media SET visibility = $1 WHERE drive_file_id = $2",
            )
            .bind(new_visibility)
            .bind(&media_file_id)
            .execute(&state.db)
            .await;

            let was_private = old_visibility == "private";
            let is_private = new_visibility == "private";
            if was_private != is_private {
                crate::media::sync_public_access(&state, &media_file_id, !is_private)
                    .await;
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
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
    Json(payload): Json<ReactRequest>,
) -> Result<Json<ReactResponse>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google untuk memberi reaction.",
        ));
    };

    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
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
        return Err(action_err(StatusCode::BAD_REQUEST, "Tipe reaction tidak valid."));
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
            "Anda tidak memiliki izin melihat postingan ini.",
        ));
    }

    let existing: Option<String> = sqlx::query_scalar(
        "SELECT reaction_type FROM playground_reactions WHERE post_id = $1 AND user_id = $2",
    )
    .bind(post_id)
    .bind(user.id)
    .fetch_optional(&state.db)
    .await
    .unwrap_or(None);

    let viewer_reaction = if existing.as_deref() == Some(rtype.as_str()) {
        sqlx::query("DELETE FROM playground_reactions WHERE post_id = $1 AND user_id = $2")
            .bind(post_id)
            .bind(user.id)
            .execute(&state.db)
            .await
            .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membatalkan reaction."))?;
        None
    } else {
        sqlx::query(
            "INSERT INTO playground_reactions (post_id, user_id, reaction_type, created_at)
             VALUES ($1, $2, $3, NOW())
             ON CONFLICT (post_id, user_id) DO UPDATE
             SET reaction_type = EXCLUDED.reaction_type, created_at = NOW()",
        )
        .bind(post_id)
        .bind(user.id)
        .bind(&rtype)
        .execute(&state.db)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan reaction."))?;
        Some(rtype)
    };

    let breakdowns = load_reaction_breakdowns(&state.db, &[post_id]).await;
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

