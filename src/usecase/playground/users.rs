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
    helper::client_ip,
    model::{
        error::{action_err, ActionError},
        playground::{
            common::PlaygroundUserInfo,
            users::{PublicUserProfile, UpdateProfileRequest, UpdateProfileResponse, UpdateSettingsRequest},
        },
    },
    repository::playground::users as users_repo,
    usecase::playground::common::{
        can_view_email, load_accepted_friend_ids, normalize_display_name,
        normalize_email_visibility, verify_playground_user,
    },
    AppState,
};

pub async fn get_playground_user(
    state: &AppState,
    headers: &HeaderMap,
    user_id: i32,
) -> Result<Json<PublicUserProfile>, (StatusCode, Json<ActionError>)> {
    let viewer = verify_playground_user(state, headers).await;
    let viewer_id = viewer.as_ref().map(|u| u.id);

    let row = users_repo::find_active_user_profile(&state.db, user_id)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat pengguna."))?
        .ok_or_else(|| action_err(StatusCode::NOT_FOUND, "Pengguna tidak ditemukan."))?;

    let id: i32 = row.id.unwrap_or(user_id);
    let name: String = row.name;
    let avatar_url: String = row.avatar_url;
    let raw_email: String = row.email;
    let email_visibility: String = row.email_visibility;
    let created_at: DateTime<Utc> = row.created_at.unwrap_or_else(|| Utc::now());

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
            let rel_row = users_repo::find_relationship(&state.db, low, high)
                .await
                .map_err(|_| {
                    action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa relasi.")
                })?;
            match rel_row {
                None => "none".to_string(),
                Some(r) => {
                    if r.status == "accepted" {
                        "friend".to_string()
                    } else if r.status == "pending" && r.requester_id == vid {
                        "request_sent".to_string()
                    } else if r.status == "pending" && r.addressee_id == vid {
                        "request_received".to_string()
                    } else {
                        "none".to_string()
                    }
                }
            }
        }
        None => "none".to_string(),
    };

    let friends_count = users_repo::count_friends(&state.db, id)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghitung teman."))?;

    let posts_count = users_repo::count_visible_posts(&state.db, id, viewer_id)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menghitung postingan.",
            )
        })?;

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

pub async fn update_profile(
    state: &AppState,
    headers: &HeaderMap,
    payload: UpdateProfileRequest,
) -> Result<Json<UpdateProfileResponse>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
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

    let name = normalize_display_name(&payload.name)
        .map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;

    let row = users_repo::update_name(&state.db, &name, user.id)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui profil."))?;

    let Some(row) = row else {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Pengguna tidak ditemukan.",
        ));
    };

    let email: String = row.email.clone().unwrap_or(user.email);
    let ip = client_ip(headers);
    crate::service::audit::record_log(
        &state.db,
        "playground.profile.updated",
        &email,
        &ip,
        "User mengubah nama profil Playground",
    )
    .await;

    let created_at: DateTime<Utc> = row.created_at.unwrap_or_else(|| Utc::now());
    Ok(Json(UpdateProfileResponse {
        ok: true,
        user: PlaygroundUserInfo {
            id: row.id.unwrap_or(user.id),
            email,
            email_visibility: row
                .email_visibility
                .unwrap_or_else(|| user.email_visibility.clone()),
            name: row.name.unwrap_or(name),
            avatar_url: row.avatar_url.unwrap_or(user.avatar_url),
            status: row
                .status
                .unwrap_or_else(|| "active".to_string()),
            created_at: created_at.to_rfc3339(),
        },
    }))
}

pub async fn update_settings(
    state: &AppState,
    headers: &HeaderMap,
    payload: UpdateSettingsRequest,
) -> Result<Json<UpdateProfileResponse>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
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

    let row = users_repo::update_email_visibility(&state.db, email_visibility, user.id)
        .await
        .map_err(|_| {
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal memperbarui pengaturan.",
            )
        })?;

    let Some(row) = row else {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Pengguna tidak ditemukan.",
        ));
    };

    let ip = client_ip(headers);
    crate::service::audit::record_log(
        &state.db,
        "playground.settings.updated",
        &format!("user_id:{}", user.id),
        &ip,
        &format!("User memperbarui privasi email menjadi {email_visibility}"),
    )
    .await;

    let created_at: DateTime<Utc> = row.created_at.unwrap_or_else(|| Utc::now());
    Ok(Json(UpdateProfileResponse {
        ok: true,
        user: PlaygroundUserInfo {
            id: row.id.unwrap_or(user.id),
            email: row.email.unwrap_or(user.email),
            email_visibility: row
                .email_visibility
                .unwrap_or_else(|| email_visibility.to_string()),
            name: row.name.unwrap_or(user.name),
            avatar_url: row.avatar_url.unwrap_or(user.avatar_url),
            status: row
                .status
                .unwrap_or_else(|| "active".to_string()),
            created_at: created_at.to_rfc3339(),
        },
    }))
}

pub async fn close_account(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<StatusCode, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let media_ids = users_repo::select_media_file_ids(&state.db, user.id).await;
    let inbox_media_ids = users_repo::select_inbox_media_ids(&state.db, user.id).await;
    let avatar_fid = users_repo::select_avatar_file_id(&state.db, user.id).await;

    let rows_affected = users_repo::delete_active_user(&state.db, user.id)
        .await
        .map_err(|e| {
            tracing::error!("close_account failed for user {}: {e}", user.id);
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menutup akun Playground.",
            )
        })?;

    if rows_affected == 0 {
        return Err(action_err(StatusCode::NOT_FOUND, "Akun tidak ditemukan."));
    }

    let mut seen = HashSet::new();
    for fid in media_ids
        .into_iter()
        .chain(inbox_media_ids)
        .chain(std::iter::once(avatar_fid))
    {
        if !fid.is_empty() && seen.insert(fid.clone()) {
            crate::usecase::media::delete_object_best_effort(state, &fid).await;
        }
    }

    let ip = client_ip(headers);
    crate::service::audit::record_log(
        &state.db,
        "playground.account.closed",
        &user.email,
        &ip,
        &format!("User menutup akun Playground (#{})", user.id),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}
