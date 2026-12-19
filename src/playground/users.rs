use axum::{
    extract::{Path, State},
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
    helpers::client_ip,
    AppState,
};
use super::*;


#[derive(Serialize)]
pub struct PublicUserProfile {
    pub id: i32,
    pub name: String,
    pub avatar_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub created_at: String,
    pub relation: String,
    pub friends_count: i64,
    pub posts_count: i64,
}


#[derive(Deserialize)]
pub struct UpdateProfileRequest {
    pub name: String,
}


#[derive(Serialize)]
pub struct UpdateProfileResponse {
    pub ok: bool,
    pub user: PlaygroundUserInfo,
}


#[derive(Deserialize)]
pub struct UpdateSettingsRequest {
    pub email_visibility: String,
}


pub async fn get_playground_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<i32>,
) -> Result<Json<PublicUserProfile>, (StatusCode, Json<ActionError>)> {
    let viewer = verify_playground_user(&state, &headers).await;
    let viewer_id = viewer.as_ref().map(|u| u.id);

    let row = sqlx::query(
        "SELECT id, name, avatar_url, email, email_visibility, created_at
         FROM playground_users
         WHERE id = $1 AND status = 'active'",
    )
    .bind(user_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat pengguna."))?
    .ok_or_else(|| action_err(StatusCode::NOT_FOUND, "Pengguna tidak ditemukan."))?;

    let id: i32 = row.try_get("id").unwrap_or(user_id);
    let name: String = row.try_get("name").unwrap_or_default();
    let avatar_url: String = row.try_get("avatar_url").unwrap_or_default();
    let raw_email: String = row.try_get("email").unwrap_or_default();
    let email_visibility: String = row
        .try_get("email_visibility")
        .unwrap_or_else(|_| "private".to_string());
    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());

    let friend_ids = match viewer_id {
        Some(vid) => load_accepted_friend_ids(&state.db, vid).await,
        None => HashSet::new(),
    };
    let email = if can_view_email(id, &email_visibility, viewer_id, &friend_ids) {
        Some(raw_email)
    } else {
        None
    };

    let relation = match viewer_id {
        Some(vid) if vid == id => "self".to_string(),
        Some(vid) => {
            let (low, high) = if vid < id { (vid, id) } else { (id, vid) };
            let rel_row = sqlx::query(
                "SELECT status, requester_id, addressee_id
                 FROM playground_friendships
                 WHERE LEAST(requester_id, addressee_id) = $1
                   AND GREATEST(requester_id, addressee_id) = $2
                 LIMIT 1",
            )
            .bind(low)
            .bind(high)
            .fetch_optional(&state.db)
            .await
            .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa relasi."))?;
            match rel_row {
                None => "none".to_string(),
                Some(r) => {
                    let status: String = r.try_get("status").unwrap_or_default();
                    let requester_id: i32 = r.try_get("requester_id").unwrap_or(0);
                    let addressee_id: i32 = r.try_get("addressee_id").unwrap_or(0);
                    if status == "accepted" {
                        "friend".to_string()
                    } else if status == "pending" && requester_id == vid {
                        "request_sent".to_string()
                    } else if status == "pending" && addressee_id == vid {
                        "request_received".to_string()
                    } else {
                        "none".to_string()
                    }
                }
            }
        }
        None => "none".to_string(),
    };

    let friends_row = sqlx::query(
        "SELECT COUNT(*) AS friends_count
         FROM playground_friendships
         WHERE status = 'accepted' AND (requester_id = $1 OR addressee_id = $1)",
    )
    .bind(id)
    .fetch_one(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghitung teman."))?;
    let friends_count: i64 = friends_row.try_get("friends_count").unwrap_or(0);

    let posts_row = sqlx::query(
        "SELECT COUNT(*) AS posts_count
         FROM playground_posts p
         WHERE p.user_id = $1
           AND (
             p.visibility = 'public'
             OR ($2::int IS NOT NULL AND p.user_id = $2)
             OR (
               $2::int IS NOT NULL
               AND p.visibility = 'friends'
               AND EXISTS (
                 SELECT 1 FROM playground_friendships f
                 WHERE f.status = 'accepted'
                   AND LEAST(f.requester_id, f.addressee_id) = LEAST($2::int, p.user_id)
                   AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($2::int, p.user_id)
               )
             )
           )",
    )
    .bind(id)
    .bind(viewer_id)
    .fetch_one(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghitung postingan."))?;
    let posts_count: i64 = posts_row.try_get("posts_count").unwrap_or(0);

    Ok(Json(PublicUserProfile {
        id,
        name,
        avatar_url,
        email,
        created_at: created_at.to_rfc3339(),
        relation,
        friends_count,
        posts_count,
    }))
}


pub(crate) fn normalize_display_name(raw: &str) -> Result<String, &'static str> {
    let cleaned = sanitize_plain_text(raw, 120, false)
        .map_err(|_| "Nama tampilan wajib diisi (maks 80 karakter).")?;
    let single_line: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = single_line.chars().count();
    if count == 0 {
        return Err("Nama tampilan wajib diisi.");
    }
    if count > 80 {
        return Err("Nama tampilan maksimal 80 karakter.");
    }
    Ok(single_line)
}


pub async fn update_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<UpdateProfileRequest>,
) -> Result<Json<UpdateProfileResponse>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("profile:user:{}", user.id),
        Duration::from_secs(3600),
        15,
        Some(Duration::from_secs(3)),
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let name = normalize_display_name(&payload.name).map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;

    let row = sqlx::query(
        "UPDATE playground_users
         SET name = $1, custom_name = TRUE
         WHERE id = $2 AND status = 'active'
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(&name)
    .bind(user.id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui profil."))?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Pengguna tidak ditemukan."));
    };

    let email: String = row.try_get("email").unwrap_or(user.email);
    let ip = client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "playground.profile.updated",
        &email,
        &ip,
        "User mengubah nama profil Playground",
    )
    .await;

    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    Ok(Json(UpdateProfileResponse {
        ok: true,
        user: PlaygroundUserInfo {
            id: row.try_get("id").unwrap_or(user.id),
            email,
            email_visibility: row
                .try_get("email_visibility")
                .unwrap_or_else(|_| user.email_visibility.clone()),
            name: row.try_get("name").unwrap_or(name),
            avatar_url: row.try_get("avatar_url").unwrap_or(user.avatar_url),
            status: row.try_get("status").unwrap_or_else(|_| "active".to_string()),
            created_at: created_at.to_rfc3339(),
        },
    }))
}


pub async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<UpdateSettingsRequest>,
) -> Result<Json<UpdateProfileResponse>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("settings:user:{}", user.id),
        Duration::from_secs(3600),
        15,
        Some(Duration::from_secs(3)),
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let email_visibility = normalize_email_visibility(&payload.email_visibility).ok_or_else(|| {
        action_err(
            StatusCode::BAD_REQUEST,
            "Privasi email harus 'public', 'friends', atau 'private'.",
        )
    })?;

    let row = sqlx::query(
        "UPDATE playground_users
         SET email_visibility = $1
         WHERE id = $2 AND status = 'active'
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(email_visibility)
    .bind(user.id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui pengaturan."))?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Pengguna tidak ditemukan."));
    };

    let ip = client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "playground.settings.updated",
        &format!("user_id:{}", user.id),
        &ip,
        &format!("User memperbarui privasi email menjadi {email_visibility}"),
    )
    .await;

    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    Ok(Json(UpdateProfileResponse {
        ok: true,
        user: PlaygroundUserInfo {
            id: row.try_get("id").unwrap_or(user.id),
            email: row.try_get("email").unwrap_or(user.email),
            email_visibility: row
                .try_get("email_visibility")
                .unwrap_or_else(|_| email_visibility.to_string()),
            name: row.try_get("name").unwrap_or(user.name),
            avatar_url: row.try_get("avatar_url").unwrap_or(user.avatar_url),
            status: row
                .try_get("status")
                .unwrap_or_else(|_| "active".to_string()),
            created_at: created_at.to_rfc3339(),
        },
    }))
}


pub async fn close_account(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let media_ids: Vec<String> = sqlx::query_scalar(
        "SELECT drive_file_id FROM playground_media WHERE user_id = $1",
    )
    .bind(user.id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    let inbox_media_ids: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT media_file_id
         FROM playground_inbox_messages
         WHERE media_file_id <> ''
           AND (
             sender_id = $1
             OR conversation_id IN (
               SELECT id FROM playground_inbox_conversations
               WHERE user_low_id = $1 OR user_high_id = $1
             )
           )",
    )
    .bind(user.id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    let avatar_fid: String =
        sqlx::query_scalar("SELECT avatar_file_id FROM playground_users WHERE id = $1")
            .bind(user.id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();

    let result = sqlx::query(
        "DELETE FROM playground_users WHERE id = $1 AND status = 'active'",
    )
    .bind(user.id)
    .execute(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("close_account failed for user {}: {e}", user.id);
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menutup akun Playground.")
    })?;

    if result.rows_affected() == 0 {
        return Err(action_err(StatusCode::NOT_FOUND, "Akun tidak ditemukan."));
    }

    let mut seen = std::collections::HashSet::new();
    for fid in media_ids
        .into_iter()
        .chain(inbox_media_ids)
        .chain(std::iter::once(avatar_fid))
    {
        if !fid.is_empty() && seen.insert(fid.clone()) {
            crate::media::delete_object_best_effort(&state, &fid).await;
        }
    }

    let ip = client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "playground.account.closed",
        &user.email,
        &ip,
        &format!("User menutup akun Playground (#{})", user.id),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

