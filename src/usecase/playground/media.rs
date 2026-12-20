use axum::{
    extract::Multipart,
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::Utc;
use rand::{distributions::Alphanumeric, Rng};
use std::time::Duration;

use crate::{
    helper::client_ip,
    model::{
        error::{action_err, ActionError},
        playground::common::PlaygroundUserInfo,
        playground::media::{UploadPlaygroundMediaResponse, UploadProfileAvatarResponse},
    },
    repository::playground::media as media_repo,
    usecase::playground::common::{
        build_playground_media_url, can_view_post, detect_image_magic_mime, normalize_visibility,
        verify_playground_user,
    },
    AppState,
};

pub async fn upload_playground_media(
    state: &AppState,
    headers: &HeaderMap,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<UploadPlaygroundMediaResponse>), (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google terlebih dahulu.",
        ));
    };

    let media_runtime = state.media_config.read().await.clone();
    if media_runtime.active_backend().is_none() {
        return Err(action_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Penyimpanan media (Google Drive / MinIO) belum dikonfigurasi di server.",
        ));
    }

    let ip = client_ip(headers);
    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("upload:user:{}", user.id),
        Duration::from_secs(3600),
        12,
        Some(Duration::from_secs(5)),
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let daily_count = media_repo::count_daily_uploads(&state.db, user.id)
        .await
        .unwrap_or(0);

    if daily_count >= state.max_daily_uploads_per_user {
        return Err(action_err(
            StatusCode::TOO_MANY_REQUESTS,
            format!(
                "Batas upload harian Anda ({} gambar/hari) telah tercapai.",
                state.max_daily_uploads_per_user
            ),
        ));
    }

    let mut file_bytes: Option<Vec<u8>> = None;
    let mut raw_visibility: Option<String> = None;
    while let Some(mut field) = multipart.next_field().await.map_err(|_| {
        action_err(StatusCode::BAD_REQUEST, "Gagal membaca data multipart upload.")
    })? {
        match field.name() {
            Some("visibility") => {
                if let Ok(val) = field.text().await {
                    raw_visibility = Some(val);
                }
            }
            Some("file") => {
                let mut buf = Vec::new();
                while let Some(chunk) = field.chunk().await.map_err(|_| {
                    action_err(StatusCode::BAD_REQUEST, "Gagal membaca stream file gambar.")
                })? {
                    if buf.len() + chunk.len() > state.max_image_bytes {
                        return Err(action_err(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            format!(
                                "Ukuran gambar maksimal {} MB.",
                                state.max_image_bytes / (1024 * 1024)
                            ),
                        ));
                    }
                    buf.extend_from_slice(&chunk);
                }
                file_bytes = Some(buf);
            }
            _ => {}
        }
    }

    let visibility = normalize_visibility(raw_visibility.as_deref().unwrap_or("public"))
        .ok_or_else(|| action_err(StatusCode::BAD_REQUEST, "Nilai privasi media tidak valid."))?;
    let make_public = visibility != "private";

    let bytes = file_bytes.ok_or_else(|| {
        action_err(
            StatusCode::BAD_REQUEST,
            "Field 'file' wajib disertakan.",
        )
    })?;
    if bytes.is_empty() {
        return Err(action_err(StatusCode::BAD_REQUEST, "File gambar kosong."));
    }

    let Some((mime_type, ext)) = detect_image_magic_mime(&bytes) else {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Format file tidak didukung. Hanya gambar JPG, PNG, WebP, atau GIF yang diizinkan.",
        ));
    };

    let rand_code: String = rand::rngs::OsRng
        .sample_iter(&Alphanumeric)
        .take(10)
        .map(char::from)
        .collect();
    let filename = format!("pg-u{}-{}-{}.{}", user.id, Utc::now().timestamp(), rand_code, ext);
    let size_bytes = bytes.len();
    let target_folder = media_runtime.storage.drive.as_ref().and_then(|cfg| {
        cfg.playground_folder_id
            .clone()
            .or_else(|| cfg.folder_id.clone())
    });

    let drive_file_id = crate::usecase::media::upload_object(
        state,
        &filename,
        mime_type,
        bytes,
        target_folder.as_deref(),
        make_public,
        "pg",
    )
    .await
    .map_err(|(code, msg)| action_err(code, &msg))?;

    if let Err(e) = media_repo::insert_media(
        &state.db,
        &drive_file_id,
        user.id,
        mime_type,
        size_bytes as i64,
        visibility,
    )
    .await
    {
        tracing::error!("failed inserting playground_media: {e}");
        crate::usecase::media::delete_object_best_effort(state, &drive_file_id).await;
        return Err(action_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal mencatat metadata gambar.",
        ));
    }

    crate::service::audit::record_log(
        &state.db,
        "playground.media.uploaded",
        &user.email,
        &ip,
        &format!("Upload gambar {drive_file_id} ({size_bytes} bytes, {visibility})"),
    )
    .await;

    let base_url = state.public_base_url.trim_end_matches('/');
    let url = build_playground_media_url(base_url, &drive_file_id, visibility).unwrap_or_default();
    Ok((
        StatusCode::CREATED,
        Json(UploadPlaygroundMediaResponse {
            file_id: drive_file_id,
            mime_type: mime_type.to_string(),
            size_bytes,
            visibility: visibility.to_string(),
            url,
        }),
    ))
}

pub async fn serve_private_media(
    state: &AppState,
    headers: &HeaderMap,
    id: String,
) -> Result<axum::response::Response, StatusCode> {
    if !crate::helper::media::valid_media_id(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let viewer = verify_playground_user(state, headers).await;
    let is_admin = crate::usecase::auth::verify_admin_request(state, headers)
        .await
        .is_some();

    if viewer.is_none() && !is_admin {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let row = media_repo::find_media_owner(&state.db, &id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(row) = row else {
        return Err(StatusCode::NOT_FOUND);
    };

    if !is_admin {
        let viewer_id = viewer.as_ref().map(|u| u.id);
        if !can_view_post(&state.db, row.user_id, &row.visibility, viewer_id).await {
            return Err(StatusCode::FORBIDDEN);
        }
    }

    crate::usecase::media::stream_file_response(state, &id, "private, no-store").await
}

pub async fn upload_profile_avatar(
    state: &AppState,
    headers: &HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<UploadProfileAvatarResponse>, (StatusCode, Json<ActionError>)> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let media_runtime = state.media_config.read().await.clone();
    if media_runtime.active_backend().is_none() {
        return Err(action_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Penyimpanan media (Google Drive / MinIO) belum dikonfigurasi di server.",
        ));
    }

    let ip = client_ip(headers);
    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("avatar:user:{}", user.id),
        Duration::from_secs(3600),
        10,
        Some(Duration::from_secs(5)),
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let daily_count = media_repo::count_daily_uploads(&state.db, user.id)
        .await
        .unwrap_or(0);

    if daily_count >= state.max_daily_uploads_per_user {
        return Err(action_err(
            StatusCode::TOO_MANY_REQUESTS,
            "Batas upload harian Anda telah tercapai.",
        ));
    }

    let mut file_bytes: Option<Vec<u8>> = None;
    while let Some(mut field) = multipart.next_field().await.map_err(|_| {
        action_err(StatusCode::BAD_REQUEST, "Gagal membaca data upload foto profil.")
    })? {
        if field.name() == Some("file") {
            let mut buf = Vec::new();
            while let Some(chunk) = field.chunk().await.map_err(|_| {
                action_err(StatusCode::BAD_REQUEST, "Gagal membaca stream file gambar.")
            })? {
                if buf.len() + chunk.len() > state.max_image_bytes {
                    return Err(action_err(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        format!(
                            "Ukuran foto profil maksimal {} MB.",
                            state.max_image_bytes / (1024 * 1024)
                        ),
                    ));
                }
                buf.extend_from_slice(&chunk);
            }
            file_bytes = Some(buf);
            break;
        }
    }

    let bytes = file_bytes.ok_or_else(|| {
        action_err(StatusCode::BAD_REQUEST, "Field 'file' wajib disertakan.")
    })?;
    if bytes.is_empty() {
        return Err(action_err(StatusCode::BAD_REQUEST, "File foto kosong."));
    }

    let Some((mime_type, ext)) = detect_image_magic_mime(&bytes) else {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Format file tidak didukung. Gunakan JPG, PNG, WebP, atau GIF.",
        ));
    };

    let old_avatar_file_id = media_repo::find_avatar_file_id(&state.db, user.id).await;

    let rand_code: String = rand::rngs::OsRng
        .sample_iter(&Alphanumeric)
        .take(10)
        .map(char::from)
        .collect();
    let filename = format!("pg-avatar-u{}-{}-{}.{}", user.id, Utc::now().timestamp(), rand_code, ext);
    let size_bytes = bytes.len();
    let target_folder = media_runtime.storage.drive.as_ref().and_then(|cfg| {
        cfg.playground_folder_id
            .clone()
            .or_else(|| cfg.folder_id.clone())
    });

    let drive_file_id = crate::usecase::media::upload_object(
        state,
        &filename,
        mime_type,
        bytes,
        target_folder.as_deref(),
        true,
        "pga",
    )
    .await
    .map_err(|(code, msg)| action_err(code, &msg))?;

    if let Err(e) = media_repo::insert_avatar_media(
        &state.db,
        &drive_file_id,
        user.id,
        mime_type,
        size_bytes as i64,
    )
    .await
    {
        tracing::error!("failed inserting avatar playground_media: {e}");
        crate::usecase::media::delete_object_best_effort(state, &drive_file_id).await;
        return Err(action_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal mencatat metadata foto profil.",
        ));
    }

    let avatar_url = format!(
        "{}/v1/media/{}",
        state.public_base_url.trim_end_matches('/'),
        drive_file_id
    );

    let row = media_repo::update_avatar(&state.db, user.id, &avatar_url, &drive_file_id)
        .await
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui foto profil."))?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Pengguna tidak ditemukan."));
    };

    if !old_avatar_file_id.is_empty() && old_avatar_file_id != drive_file_id {
        media_repo::delete_media_by_file_id(&state.db, &old_avatar_file_id).await;
        crate::usecase::media::delete_object_best_effort(state, &old_avatar_file_id).await;
    }

    let email: String = row.email.unwrap_or(user.email);
    crate::service::audit::record_log(
        &state.db,
        "playground.profile.avatar_updated",
        &email,
        &ip,
        &format!("User memperbarui foto profil ({drive_file_id})"),
    )
    .await;

    let created_at = row.created_at.unwrap_or_else(Utc::now);
    Ok(Json(UploadProfileAvatarResponse {
        ok: true,
        user: PlaygroundUserInfo {
            id: row.id.unwrap_or(user.id),
            email,
            email_visibility: row
                .email_visibility
                .unwrap_or_else(|| user.email_visibility.clone()),
            name: row.name.unwrap_or(user.name),
            avatar_url: row.avatar_url.unwrap_or(avatar_url),
            status: row.status.unwrap_or_else(|| "active".to_string()),
            created_at: created_at.to_rfc3339(),
        },
    }))
}
