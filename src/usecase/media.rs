use axum::{
    extract::Multipart,
    http::{header, HeaderMap, StatusCode},
    response::Response,
    Json,
};
use chrono::Utc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

use crate::{
    constant::media::CONFIG_KEY,
    helper::{
        client_ip,
        media::{sanitize_filename, valid_media_id, valid_object_key},
        pagination::{clamp_limit, PageMeta},
        random_id,
    },
    infrastructure::storage::{
        drive, minio,
        settings::{
            encrypt_config, MediaStorageConfig, RuntimeMediaConfig, StoredDriveConfig,
            StoredMediaConfig, StoredMinioConfig,
        },
    },
    model::{
        error::{api_err, ApiError},
        media::{
            DriveListDto, DriveStatusResponse, ListMediaQuery, ListMediaResponse,
            MediaConfigPayload, MediaItem, MediaStatusResponse, MinioStatusResponse,
            NoStoreJson, UpdateMediaPayload,
        },
    },
    repository::media as media_repo,
    AppState,
};

fn validate_secret_value(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > 4096 {
        return Err(format!("{label} panjangnya harus 1-4096 karakter."));
    }
    if value.chars().any(|c| c.is_control()) {
        return Err(format!("{label} mengandung karakter kontrol yang tidak valid."));
    }
    Ok(())
}

fn keep_or_required(input: Option<String>, existing: Option<&str>, label: &str) -> Result<String, String> {
    let candidate = input.unwrap_or_default().trim().to_string();
    if candidate.is_empty() {
        if let Some(value) = existing {
            return Ok(value.to_string());
        }
        return Err(format!("{label} wajib diisi."));
    }
    validate_secret_value(&candidate, label)?;
    Ok(candidate)
}

fn validate_identifier(value: &str, label: &str, max_len: usize, allow_dot: bool) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > max_len {
        return Err(format!("{label} harus berupa string 1-{max_len} karakter."));
    }
    let valid = trimmed.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || (allow_dot && c == '.')
    });
    if !valid {
        return Err(format!("{label} hanya boleh berisi huruf, angka, '-', '_'{} .", if allow_dot { "," } else { "" }));
    }
    Ok(trimmed.to_string())
}

fn validate_optional_identifier(value: Option<String>, label: &str, max_len: usize) -> Result<Option<String>, String> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                validate_identifier(trimmed, label, max_len, true).map(Some)
            }
        }
    }
}

fn validate_minio_endpoint(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 512 {
        return Err("MINIO_ENDPOINT wajib diisi (maks 512 karakter).".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("MINIO_ENDPOINT tidak boleh mengandung spasi atau karakter kontrol.".to_string());
    }
    let url = url::Url::parse(trimmed).map_err(|e| format!("MINIO_ENDPOINT tidak valid: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("MINIO_ENDPOINT harus menggunakan http atau https.".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("MINIO_ENDPOINT tidak boleh berisi username/password.".to_string());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("MINIO_ENDPOINT tidak boleh memiliki query atau fragment.".to_string());
    }
    let host = url.host_str().ok_or_else(|| "MINIO_ENDPOINT tidak memiliki host.".to_string())?;
    let lowered = host
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if lowered.is_empty() || lowered.contains('%') {
        return Err("Host MINIO_ENDPOINT tidak valid.".to_string());
    }
    let blocked_hosts = [
        "metadata.google.internal",
        "metadata",
        "metadata.tencentyun.com",
        "metadata.azure.com",
        "169.254.169.254",
        "100.100.100.200",
        "fd00:ec2::254",
    ];
    if blocked_hosts.iter().any(|blocked| lowered == *blocked) {
        return Err("MINIO_ENDPOINT tidak boleh mengarah ke metadata/cloud metadata.".to_string());
    }
    if let Ok(ip) = lowered.parse::<std::net::IpAddr>() {
        let blocked_v4 = |v4: std::net::Ipv4Addr| {
            v4.is_link_local()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.octets()[0] == 0
                || v4 == std::net::Ipv4Addr::new(100, 100, 100, 200)
        };
        match ip {
            std::net::IpAddr::V4(v4) => {
                if blocked_v4(v4) {
                    return Err("IP MINIO_ENDPOINT tidak diizinkan.".to_string());
                }
            }
            std::net::IpAddr::V6(v6) => {
                let metadata_v6: std::net::Ipv6Addr = "fd00:ec2::254".parse().expect("valid IPv6");
                if v6.is_unspecified()
                    || v6.is_multicast()
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
                    || v6 == metadata_v6
                    || v6.to_ipv4_mapped().is_some_and(blocked_v4)
                {
                    return Err("IP MINIO_ENDPOINT tidak diizinkan.".to_string());
                }
            }
        }
    }
    Ok(trimmed.to_string())
}

fn validate_bucket(raw: &str) -> Result<String, String> {
    let bucket = raw.trim();
    let valid_len = (3..=63).contains(&bucket.len());
    let valid_chars = bucket
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.'));
    let starts_ends_alnum = bucket
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && bucket
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric());
    if !valid_len || !valid_chars || !starts_ends_alnum || bucket.contains("..") || bucket.contains(".-") || bucket.contains("-.") {
        return Err("MINIO_BUCKET harus 3-63 karakter lowercase/angka/titik/strip dan tidak diawali/diakhiri simbol.".to_string());
    }
    if bucket.parse::<std::net::Ipv4Addr>().is_ok() {
        return Err("MINIO_BUCKET tidak boleh berbentuk alamat IP.".to_string());
    }
    Ok(bucket.to_string())
}

fn validate_region(raw: &str) -> Result<String, String> {
    let region = raw.trim();
    if region.is_empty() || region.len() > 64 {
        return Err("MINIO_REGION harus 1-64 karakter.".to_string());
    }
    if !region
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err("MINIO_REGION mengandung karakter tidak valid.".to_string());
    }
    Ok(region.to_string())
}

fn validate_drive_folder(value: Option<String>, label: &str) -> Result<Option<String>, String> {
    validate_optional_identifier(value, label, 128)
}

fn plaintext_from_payload(
    payload: MediaConfigPayload,
    current: &MediaStorageConfig,
) -> Result<StoredMediaConfig, String> {
    let minio = match payload.minio {
        Some(input) if input.enabled => {
            let endpoint = validate_minio_endpoint(input.endpoint.as_deref().unwrap_or(""))?;
            let existing = current.minio.as_ref();
            let access_key = keep_or_required(
                input.access_key,
                existing.map(|c| c.access_key.as_str()),
                "MINIO_ACCESS_KEY",
            )?;
            let secret_key = keep_or_required(
                input.secret_key,
                existing.map(|c| c.secret_key.as_str()),
                "MINIO_SECRET_KEY",
            )?;
            let bucket = validate_bucket(input.bucket.as_deref().unwrap_or("idebox-media"))?;
            let region = validate_region(input.region.as_deref().unwrap_or("us-east-1"))?;
            let existing_prefix = existing.map(|c| c.inbox_prefix.as_str());
            let raw_prefix = input
                .inbox_prefix
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(existing_prefix)
                .unwrap_or("inbox/");
            let inbox_prefix = Some(crate::helper::media::normalize_inbox_prefix(raw_prefix)?);
            Some(StoredMinioConfig {
                endpoint,
                access_key,
                secret_key,
                bucket,
                region,
                inbox_prefix,
            })
        }
        _ => None,
    };

    let google_drive = match payload.google_drive {
        Some(input) if input.enabled => {
            let existing = current.drive.as_ref();
            let client_id = keep_or_required(
                input.client_id,
                existing.map(|c| c.client_id.as_str()),
                "GDRIVE_CLIENT_ID",
            )?;
            let client_secret = keep_or_required(
                input.client_secret,
                existing.map(|c| c.client_secret.as_str()),
                "GDRIVE_CLIENT_SECRET",
            )?;
            let refresh_token = keep_or_required(
                input.refresh_token,
                existing.map(|c| c.refresh_token.as_str()),
                "GDRIVE_REFRESH_TOKEN",
            )?;
            let folder_id = validate_drive_folder(input.folder_id, "GDRIVE_FOLDER_ID")?;
            let playground_folder_id =
                validate_drive_folder(input.playground_folder_id, "GDRIVE_PLAYGROUND_FOLDER_ID")?;
            let inbox_folder_id =
                validate_drive_folder(input.inbox_folder_id, "GDRIVE_INBOX_FOLDER_ID")?;
            Some(StoredDriveConfig {
                client_id,
                client_secret,
                refresh_token,
                folder_id,
                playground_folder_id,
                inbox_folder_id,
            })
        }
        _ => None,
    };

    Ok(StoredMediaConfig {
        minio,
        google_drive,
    })
}

fn build_media_status(state: &AppState, runtime: &RuntimeMediaConfig) -> MediaStatusResponse {
    let max_upload_mb = runtime
        .storage
        .minio
        .as_ref()
        .map(|c| c.max_upload_bytes)
        .or_else(|| runtime.storage.drive.as_ref().map(|c| c.max_upload_bytes))
        .unwrap_or(state.max_upload_bytes)
        / (1024 * 1024);
    let folder_id = runtime.storage.drive.as_ref().and_then(|cfg| cfg.folder_id.clone());
    let minio = runtime
        .storage
        .minio
        .as_ref()
        .map(|cfg| MinioStatusResponse {
            configured: true,
            endpoint: Some(cfg.endpoint.clone()),
            bucket: Some(cfg.bucket.clone()),
            region: Some(cfg.region.clone()),
            inbox_prefix: Some(cfg.inbox_prefix.clone()),
            access_key_set: !cfg.access_key.is_empty(),
            secret_key_set: !cfg.secret_key.is_empty(),
        })
        .unwrap_or(MinioStatusResponse {
            configured: false,
            endpoint: None,
            bucket: None,
            region: None,
            inbox_prefix: None,
            access_key_set: false,
            secret_key_set: false,
        });
    let google_drive = runtime
        .storage
        .drive
        .as_ref()
        .map(|cfg| DriveStatusResponse {
            configured: true,
            client_id: Some(cfg.client_id.clone()),
            folder_id: cfg.folder_id.clone(),
            playground_folder_id: cfg.playground_folder_id.clone(),
            inbox_folder_id: cfg.inbox_folder_id.clone(),
            client_secret_set: !cfg.client_secret.is_empty(),
            refresh_token_set: !cfg.refresh_token.is_empty(),
        })
        .unwrap_or(DriveStatusResponse {
            configured: false,
            client_id: None,
            folder_id: None,
            playground_folder_id: None,
            inbox_folder_id: None,
            client_secret_set: false,
            refresh_token_set: false,
        });
    MediaStatusResponse {
        configured: runtime.active_backend().is_some(),
        storage: runtime.active_backend(),
        source: runtime.source,
        folder_id,
        max_upload_mb,
        updated_by: runtime.updated_by.clone(),
        updated_at: runtime.updated_at.clone(),
        minio,
        google_drive,
    }
}

fn map_drive_file(dto: crate::model::media::DriveFileDto, base_url: &str) -> MediaItem {
    let size = dto
        .size
        .as_deref()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let is_image = dto.mime_type.starts_with("image/");
    let proxy_url = format!("{}/v1/media/{}", base_url.trim_end_matches('/'), dto.id);
    let direct_url = if is_image {
        format!("https://lh3.googleusercontent.com/d/{}", dto.id)
    } else {
        format!("https://drive.google.com/uc?export=download&id={}", dto.id)
    };
    MediaItem {
        id: dto.id,
        name: dto.name,
        mime_type: dto.mime_type,
        size,
        created_time: dto.created_time,
        modified_time: dto.modified_time,
        web_view_link: dto.web_view_link,
        proxy_url,
        direct_url,
        is_image,
    }
}

fn map_local_media_row(row: &media_repo::LocalMediaRow, base_url: &str) -> MediaItem {
    let proxy_url = format!("{}/v1/media/{}", base_url.trim_end_matches('/'), row.id);
    MediaItem {
        id: row.id.clone(),
        name: row.name.clone(),
        is_image: row.mime_type.starts_with("image/"),
        mime_type: row.mime_type.clone(),
        size: row.size_bytes.max(0) as u64,
        created_time: Some(row.created_at.to_rfc3339()),
        modified_time: Some(row.updated_at.to_rfc3339()),
        web_view_link: None,
        direct_url: proxy_url.clone(),
        proxy_url,
    }
}

fn no_store_json<T>(body: T) -> NoStoreJson<T> {
    ([(header::CACHE_CONTROL, "no-store")], Json(body))
}

pub async fn media_status(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<NoStoreJson<MediaStatusResponse>, (StatusCode, Json<ApiError>)> {
    if crate::usecase::auth::verify_admin_request(state, headers)
        .await
        .is_none()
    {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    }
    let runtime = state.media_config.read().await.clone();
    Ok(no_store_json(build_media_status(state, &runtime)))
}

async fn apply_save_config(
    state: &AppState,
    headers: &HeaderMap,
    payload: MediaConfigPayload,
) -> Result<RuntimeMediaConfig, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    let Some(key) = state.media_config_key.as_ref() else {
        return Err(api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Set MEDIA_CONFIG_KEY atau ADMIN_TOKEN di server sebelum menyimpan konfigurasi media dari dashboard.",
        ));
    };

    let current = state.media_config.read().await.storage.clone();
    let stored = plaintext_from_payload(payload, &current)
        .map_err(|msg| api_err(StatusCode::BAD_REQUEST, msg))?;
    let plaintext = serde_json::to_vec(&stored)
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyerialisasi konfigurasi media."))?;
    let cipher = encrypt_config(key, &plaintext)
        .map_err(|msg| api_err(StatusCode::INTERNAL_SERVER_ERROR, msg))?;
    let now = Utc::now();

    media_repo::upsert_media_config(&state.db, CONFIG_KEY, &cipher, &admin_user, now)
        .await
        .map_err(|e| {
            tracing::error!("failed saving media_config: {e}");
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menyimpan konfigurasi media ke PostgreSQL.",
            )
        })?;

    let storage = stored.into_storage(state.max_upload_bytes);
    let runtime = RuntimeMediaConfig {
        storage,
        source: "dashboard",
        updated_by: Some(admin_user.clone()),
        updated_at: Some(now.to_rfc3339()),
    };
    *state.media_config.write().await = runtime.clone();
    *state.drive_token_cache.write().await = None;

    if let Some(minio) = runtime.storage.minio.clone() {
        let ensure_result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            minio::ensure_bucket(&minio),
        )
        .await;
        match ensure_result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!("verifikasi bucket MinIO setelah simpan config gagal: {e}"),
            Err(_) => tracing::warn!("verifikasi bucket MinIO setelah simpan config timeout."),
        }
    }

    let backend = runtime.active_backend().unwrap_or("none");
    let ip = client_ip(headers);
    crate::service::audit::record_log(
        &state.db,
        "media.config.updated",
        &admin_user,
        &ip,
        &format!("Konfigurasi media diperbarui (backend aktif: {backend})"),
    )
    .await;

    Ok(runtime)
}

pub async fn save_media_config(
    state: &AppState,
    headers: &HeaderMap,
    payload: MediaConfigPayload,
) -> Result<NoStoreJson<MediaStatusResponse>, (StatusCode, Json<ApiError>)> {
    let runtime = apply_save_config(state, headers, payload).await?;
    Ok(no_store_json(build_media_status(state, &runtime)))
}

async fn apply_reset_config(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<RuntimeMediaConfig, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    media_repo::delete_media_config(&state.db, CONFIG_KEY)
        .await
        .map_err(|e| {
            tracing::error!("failed deleting media_config: {e}");
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal mereset konfigurasi media.",
            )
        })?;

    let runtime = RuntimeMediaConfig::from_env(state.media_env_config.clone());
    *state.media_config.write().await = runtime.clone();
    *state.drive_token_cache.write().await = None;

    if let Some(minio) = runtime.storage.minio.clone() {
        let ensure_result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            minio::ensure_bucket(&minio),
        )
        .await;
        match ensure_result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!("verifikasi bucket MinIO setelah reset config gagal: {e}"),
            Err(_) => tracing::warn!("verifikasi bucket MinIO setelah reset config timeout."),
        }
    }

    let backend = runtime.active_backend().unwrap_or("none");
    let ip = client_ip(headers);
    crate::service::audit::record_log(
        &state.db,
        "media.config.reset",
        &admin_user,
        &ip,
        &format!("Konfigurasi media direset ke env (backend aktif: {backend})"),
    )
    .await;

    Ok(runtime)
}

pub async fn reset_media_config(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<NoStoreJson<MediaStatusResponse>, (StatusCode, Json<ApiError>)> {
    let runtime = apply_reset_config(state, headers).await?;
    Ok(no_store_json(build_media_status(state, &runtime)))
}

pub async fn list_media(
    state: &AppState,
    headers: &HeaderMap,
    query: ListMediaQuery,
) -> Result<Json<ListMediaResponse>, (StatusCode, Json<ApiError>)> {
    if crate::usecase::auth::verify_admin_request(state, headers)
        .await
        .is_none()
    {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    }

    let limit = clamp_limit(query.limit.map(|v| v as i64), 50, 100);
    let runtime = state.media_config.read().await.clone();
    if let Some(minio) = runtime.storage.minio.as_ref() {
        let cursor = query
            .page_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| s.parse::<i64>().ok());
        let search = query
            .q
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("")
            .to_string();
        let rows = media_repo::list_local_media(&state.db, &search, cursor, limit)
            .await
            .map_err(|e| {
                tracing::error!("list local media failed: {e}");
                api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat daftar file MinIO.")
            })?;
        let has_more = rows.len() as i64 > limit;
        let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
        let mut next_cursor: Option<String> = None;
        let mut items = Vec::with_capacity(page_rows.len());
        for row in &page_rows {
            next_cursor = Some(row.seq.to_string());
            items.push(map_local_media_row(row, &state.public_base_url));
        }
        let next_cursor = if has_more { next_cursor } else { None };
        let meta = PageMeta::new(
            items.len(),
            limit,
            has_more,
            next_cursor.clone(),
        );
        return Ok(Json(ListMediaResponse {
            configured: true,
            storage: Some("minio"),
            max_upload_mb: minio.max_upload_bytes / (1024 * 1024),
            meta,
            items,
            next_page_token: next_cursor,
        }));
    }

    let Some(cfg) = runtime.storage.drive.as_ref() else {
        return Ok(Json(ListMediaResponse {
            configured: false,
            storage: None,
            max_upload_mb: state.max_upload_bytes / (1024 * 1024),
            meta: PageMeta::new(0, limit, false, None),
            items: vec![],
            next_page_token: None,
        }));
    };

    let token = drive::get_access_token(state).await?;

    let mut q_parts = vec!["trashed = false".to_string()];
    if let Some(folder) = cfg.folder_id.as_deref() {
        let escaped = folder.replace('\'', "\\'");
        q_parts.push(format!("'{}' in parents", escaped));
    }
    if let Some(search) = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let escaped = search.replace('\\', "\\\\").replace('\'', "\\'");
        q_parts.push(format!("name contains '{}'", escaped));
    }
    let drive_q = q_parts.join(" and ");

    let mut params: Vec<(&str, String)> = vec![
        ("q", drive_q),
        ("pageSize", limit.to_string()),
        ("orderBy", "createdTime desc".to_string()),
        (
            "fields",
            "nextPageToken,files(id,name,mimeType,size,createdTime,modifiedTime,webViewLink)"
                .to_string(),
        ),
    ];
    if let Some(pt) = query.page_token.filter(|s| !s.trim().is_empty()) {
        params.push(("pageToken", pt));
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init error"))?;

    let resp = client
        .get("https://www.googleapis.com/drive/v3/files")
        .bearer_auth(&token)
        .query(&params)
        .send()
        .await
        .map_err(|e| {
            tracing::error!("drive list failed: {e}");
            api_err(StatusCode::BAD_GATEWAY, "Gagal memuat daftar file dari Google Drive.")
        })?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        tracing::error!("drive list error: {body}");
        return Err(api_err(
            StatusCode::BAD_GATEWAY,
            "Google Drive menolak permintaan daftar file.",
        ));
    }

    let dto: DriveListDto = resp.json().await.map_err(|e| {
        tracing::error!("drive list parse error: {e}");
        api_err(StatusCode::BAD_GATEWAY, "Gagal membaca respon daftar file Google Drive.")
    })?;

    let items: Vec<MediaItem> = dto
        .files
        .into_iter()
        .map(|f| map_drive_file(f, &state.public_base_url))
        .collect();
    let count = items.len();
    let has_more = dto.next_page_token.is_some();
    let meta = PageMeta::new(
        count,
        limit,
        has_more,
        dto.next_page_token.clone(),
    );

    Ok(Json(ListMediaResponse {
        configured: true,
        storage: Some("google_drive"),
        max_upload_mb: cfg.max_upload_bytes / (1024 * 1024),
        meta,
        items,
        next_page_token: dto.next_page_token,
    }))
}

pub async fn upload_media(
    state: &AppState,
    headers: &HeaderMap,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<MediaItem>), (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let runtime = state.media_config.read().await.clone();
    let drive_cfg = runtime.storage.drive.as_ref();
    let minio_cfg = runtime.storage.minio.as_ref();
    let Some(max_bytes) = minio_cfg
        .map(|c| c.max_upload_bytes)
        .or_else(|| drive_cfg.map(|c| c.max_upload_bytes))
    else {
        return Err(api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Penyimpanan media (Google Drive / MinIO) belum dikonfigurasi di server.",
        ));
    };
    let max_mb = max_bytes / (1024 * 1024);

    let mut temp_path: Option<std::path::PathBuf> = None;
    let mut total_bytes: u64 = 0;
    let mut original_name: Option<String> = None;
    let mut content_type: Option<String> = None;
    let mut custom_name: Option<String> = None;
    let mut make_public = true;

    while let Some(mut field) = multipart.next_field().await.map_err(|e| {
        if let Some(p) = temp_path.take() {
            let _ = std::fs::remove_file(p);
        }
        api_err(
            StatusCode::BAD_REQUEST,
            &format!("Gagal membaca multipart form: {e}"),
        )
    })? {
        let field_name = field.name().unwrap_or("").to_string();
        if field_name == "file" {
            original_name = field.file_name().map(|s| s.to_string());
            content_type = field.content_type().map(|s| s.to_string());

            let rand_suffix = random_id(8);
            let path = std::env::temp_dir().join(format!("idebox-upload-{rand_suffix}.tmp"));
            let mut tmp_file = tokio::fs::File::create(&path).await.map_err(|_| {
                api_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Gagal membuat file sementara untuk streaming upload.",
                )
            })?;
            temp_path = Some(path.clone());

            while let Some(chunk) = field.chunk().await.map_err(|e| {
                let _ = std::fs::remove_file(&path);
                api_err(
                    StatusCode::BAD_REQUEST,
                    &format!("Gagal membaca stream file: {e}"),
                )
            })? {
                total_bytes += chunk.len() as u64;
                if total_bytes > max_bytes as u64 {
                    drop(tmp_file);
                    let _ = tokio::fs::remove_file(&path).await;
                    return Err(api_err(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        &format!("Ukuran file melebihi batas maksimal {} MB.", max_mb),
                    ));
                }
                if let Err(e) = tmp_file.write_all(&chunk).await {
                    drop(tmp_file);
                    let _ = tokio::fs::remove_file(&path).await;
                    tracing::error!("temp file write failed: {e}");
                    return Err(api_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Gagal menulis file sementara di server.",
                    ));
                }
            }
            let _ = tmp_file.flush().await;
        } else if field_name == "name" {
            if let Ok(txt) = field.text().await {
                let trimmed = txt.trim().to_string();
                if !trimmed.is_empty() {
                    custom_name = Some(trimmed);
                }
            }
        } else if field_name == "public" {
            if let Ok(txt) = field.text().await {
                make_public = !matches!(txt.trim().to_lowercase().as_str(), "false" | "0" | "no");
            }
        }
    }

    let Some(path) = temp_path else {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "Field 'file' wajib disertakan pada multipart/form-data.",
        ));
    };

    if total_bytes == 0 {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "File kosong tidak dapat diunggah.",
        ));
    }

    let final_name = sanitize_filename(
        &custom_name
            .or(original_name)
            .unwrap_or_else(|| format!("upload-{}", chrono::Utc::now().timestamp())),
    );
    let mime = content_type.unwrap_or_else(|| "application/octet-stream".to_string());

    if let Some(minio) = minio_cfg {
        let object_id = format!("m{}", random_id(20));
        if let Err((code, msg)) =
            minio::put_file(minio, &object_id, &mime, &path, total_bytes).await
        {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(api_err(code, &msg));
        }
        let _ = tokio::fs::remove_file(&path).await;
        if let Err(e) = media_repo::insert_media_object(
            &state.db,
            &object_id,
            &final_name,
            &object_id,
            &mime,
            total_bytes as i64,
            make_public,
        )
        .await
        {
            tracing::error!("minio media insert failed: {e}");
            let _ = minio::delete_object(minio, &object_id).await;
            return Err(api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal mencatat metadata file MinIO.",
            ));
        }
        let proxy_url = format!(
            "{}/v1/media/{}",
            state.public_base_url.trim_end_matches('/'),
            object_id
        );
        let now = Utc::now().to_rfc3339();
        let item = MediaItem {
            id: object_id,
            name: final_name,
            is_image: mime.starts_with("image/"),
            mime_type: mime,
            size: total_bytes,
            created_time: Some(now.clone()),
            modified_time: Some(now),
            web_view_link: None,
            direct_url: proxy_url.clone(),
            proxy_url,
        };
        let ip = client_ip(headers);
        crate::service::audit::record_log(
            &state.db,
            "media.uploaded",
            &admin_user,
            &ip,
            &format!(
                "Upload '{}' ({}, {} bytes) ke MinIO",
                item.name, item.mime_type, item.size
            ),
        )
        .await;
        return Ok((StatusCode::CREATED, Json(item)));
    }

    let Some(cfg) = drive_cfg else {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google Drive belum dikonfigurasi di server.",
        ));
    };

    let token = match drive::get_access_token(state).await {
        Ok(t) => t,
        Err(e) => {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(e);
        }
    };

    let mut metadata = serde_json::json!({
        "name": final_name,
    });
    if let Some(folder) = cfg.folder_id.as_deref() {
        metadata["parents"] = serde_json::json!([folder]);
    }

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
    {
        Ok(c) => c,
        Err(_) => {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "HTTP client init error",
            ));
        }
    };

    // Step 1: Initiate Google Drive Resumable Upload session
    let init_resp = client
        .post("https://www.googleapis.com/upload/drive/v3/files")
        .bearer_auth(&token)
        .query(&[
            ("uploadType", "resumable"),
            (
                "fields",
                "id,name,mimeType,size,createdTime,modifiedTime,webViewLink",
            ),
        ])
        .header("X-Upload-Content-Type", &mime)
        .header("X-Upload-Content-Length", total_bytes.to_string())
        .json(&metadata)
        .send()
        .await;

    let init_resp = match init_resp {
        Ok(r) => r,
        Err(e) => {
            let _ = tokio::fs::remove_file(&path).await;
            tracing::error!("drive resumable init failed: {e}");
            return Err(api_err(
                StatusCode::BAD_GATEWAY,
                "Gagal memulai sesi upload ke Google Drive.",
            ));
        }
    };

    if !init_resp.status().is_success() {
        let body = init_resp.text().await.unwrap_or_default();
        let _ = tokio::fs::remove_file(&path).await;
        tracing::error!("drive resumable init error: {body}");
        return Err(api_err(
            StatusCode::BAD_GATEWAY,
            "Google Drive menolak inisialisasi upload. Pastikan scope Drive & folder ID valid.",
        ));
    }

    let upload_uri = match init_resp
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
    {
        Some(uri) => uri,
        None => {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(api_err(
                StatusCode::BAD_GATEWAY,
                "Google Drive tidak mengembalikan Location URI untuk resumable upload.",
            ));
        }
    };

    // Step 2: Stream temp file directly to Google Drive resumable session URI (constant RAM)
    let file_for_stream = match tokio::fs::File::open(&path).await {
        Ok(f) => f,
        Err(_) => {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal membuka file sementara untuk dikirim ke Google Drive.",
            ));
        }
    };

    let upload_resp = client
        .put(&upload_uri)
        .header(reqwest::header::CONTENT_TYPE, &mime)
        .header(reqwest::header::CONTENT_LENGTH, total_bytes)
        .body(reqwest::Body::from(file_for_stream))
        .send()
        .await;

    // Always clean up temp file once streaming finishes
    let _ = tokio::fs::remove_file(&path).await;

    let upload_resp = upload_resp.map_err(|e| {
        tracing::error!("drive upload failed: {e}");
        api_err(StatusCode::BAD_GATEWAY, "Gagal mengunggah file ke Google Drive.")
    })?;

    if !upload_resp.status().is_success() {
        let body = upload_resp.text().await.unwrap_or_default();
        tracing::error!("drive upload error: {body}");
        return Err(api_err(
            StatusCode::BAD_GATEWAY,
            "Google Drive menolak upload file. Pastikan kuota Drive mencukupi.",
        ));
    }

    let dto: crate::model::media::DriveFileDto = upload_resp.json().await.map_err(|e| {
        tracing::error!("drive upload parse error: {e}");
        api_err(StatusCode::BAD_GATEWAY, "Respon upload Google Drive tidak valid.")
    })?;

    if make_public {
        let perm_url = format!(
            "https://www.googleapis.com/drive/v3/files/{}/permissions",
            dto.id
        );
        if let Err(e) = client
            .post(&perm_url)
            .bearer_auth(&token)
            .json(&serde_json::json!({
                "role": "reader",
                "type": "anyone"
            }))
            .send()
            .await
        {
            tracing::warn!("failed to set public permission for {}: {e}", dto.id);
        }
    }

    let item = map_drive_file(dto, &state.public_base_url);
    let ip = client_ip(headers);
    crate::service::audit::record_log(
        &state.db,
        "media.uploaded",
        &admin_user,
        &ip,
        &format!("Upload '{}' ({}, {} bytes) ke Google Drive", item.name, item.mime_type, item.size),
    )
    .await;

    Ok((StatusCode::CREATED, Json(item)))
}

pub async fn update_media(
    state: &AppState,
    headers: &HeaderMap,
    file_id: String,
    payload: UpdateMediaPayload,
) -> Result<Json<MediaItem>, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if !valid_media_id(&file_id) {
        return Err(api_err(StatusCode::BAD_REQUEST, "ID file media tidak valid."));
    }

    if state.media_config.read().await.storage.minio.is_some() {
        if payload.name.is_none() && payload.description.is_none() {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                "Minimal satu field (name atau description) harus diisi.",
            ));
        }
        let new_name = payload
            .name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(|s| sanitize_filename(&s));
        let row = if let Some(name) = new_name {
            media_repo::update_media_name(&state.db, &file_id, &name).await
        } else {
            media_repo::get_media_by_id(&state.db, &file_id).await
        }
        .map_err(|e| {
            tracing::error!("minio media update failed: {e}");
            api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui file MinIO.")
        })?;
        let Some(row) = row else {
            return Err(api_err(StatusCode::NOT_FOUND, "File tidak ditemukan."));
        };
        let item = map_local_media_row(&row, &state.public_base_url);
        let ip = client_ip(headers);
        crate::service::audit::record_log(
            &state.db,
            "media.updated",
            &admin_user,
            &ip,
            &format!("Rename/update file MinIO {} -> '{}'", item.id, item.name),
        )
        .await;
        return Ok(Json(item));
    }

    let mut patch_body = serde_json::Map::new();
    if let Some(name) = payload.name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        patch_body.insert(
            "name".to_string(),
            serde_json::Value::String(sanitize_filename(&name)),
        );
    }
    if let Some(desc) = payload.description {
        patch_body.insert("description".to_string(), serde_json::Value::String(desc));
    }
    if patch_body.is_empty() {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "Minimal satu field (name atau description) harus diisi.",
        ));
    }

    let token = drive::get_access_token(state).await?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init error"))?;

    let url = format!("https://www.googleapis.com/drive/v3/files/{file_id}");
    let resp = client
        .patch(&url)
        .bearer_auth(&token)
        .query(&[(
            "fields",
            "id,name,mimeType,size,createdTime,modifiedTime,webViewLink",
        )])
        .json(&serde_json::Value::Object(patch_body))
        .send()
        .await
        .map_err(|e| {
            tracing::error!("drive update failed: {e}");
            api_err(StatusCode::BAD_GATEWAY, "Gagal memperbarui metadata file di Google Drive.")
        })?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        tracing::error!("drive update error ({status}): {body}");
        return Err(api_err(
            if status == reqwest::StatusCode::NOT_FOUND {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_GATEWAY
            },
            "Gagal memperbarui file di Google Drive.",
        ));
    }

    let dto: crate::model::media::DriveFileDto = resp
        .json()
        .await
        .map_err(|_| api_err(StatusCode::BAD_GATEWAY, "Respon update Google Drive tidak valid."))?;

    let item = map_drive_file(dto, &state.public_base_url);
    let ip = client_ip(headers);
    crate::service::audit::record_log(
        &state.db,
        "media.updated",
        &admin_user,
        &ip,
        &format!("Rename/update file {} -> '{}'", item.id, item.name),
    )
    .await;

    Ok(Json(item))
}

pub async fn delete_media(
    state: &AppState,
    headers: &HeaderMap,
    file_id: String,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if !valid_media_id(&file_id) {
        return Err(api_err(StatusCode::BAD_REQUEST, "ID file media tidak valid."));
    }

    let runtime = state.media_config.read().await.clone();
    if let Some(minio) = runtime.storage.minio.as_ref() {
        let _ = media_repo::delete_media_object(&state.db, &file_id).await;
        if let Err(e) = minio::delete_object(minio, &file_id).await {
            tracing::warn!("minio media delete failed for {file_id}: {e}");
        }
        let ip = client_ip(headers);
        crate::service::audit::record_log(
            &state.db,
            "media.deleted",
            &admin_user,
            &ip,
            &format!("Menghapus file MinIO ID: {file_id}"),
        )
        .await;
        return Ok(StatusCode::NO_CONTENT);
    }

    let token = drive::get_access_token(state).await?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init error"))?;

    let url = format!("https://www.googleapis.com/drive/v3/files/{file_id}");
    let resp = client
        .delete(&url)
        .bearer_auth(&token)
        .send()
        .await
        .map_err(|e| {
            tracing::error!("drive delete failed: {e}");
            api_err(StatusCode::BAD_GATEWAY, "Gagal menghapus file di Google Drive.")
        })?;

    if !resp.status().is_success() && resp.status() != reqwest::StatusCode::NOT_FOUND {
        let body = resp.text().await.unwrap_or_default();
        tracing::error!("drive delete error: {body}");
        return Err(api_err(
            StatusCode::BAD_GATEWAY,
            "Google Drive menolak penghapusan file.",
        ));
    }

    let ip = client_ip(headers);
    crate::service::audit::record_log(
        &state.db,
        "media.deleted",
        &admin_user,
        &ip,
        &format!("Menghapus file Google Drive ID: {file_id}"),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn serve_media(state: &AppState, file_id: String) -> Result<Response, StatusCode> {
    if !valid_media_id(&file_id) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let media_vis: Option<String> =
        media_repo::get_playground_media_visibility(&state.db, &file_id)
            .await
            .ok()
            .flatten();

    if media_vis.as_deref() == Some("private") {
        return Err(StatusCode::FORBIDDEN);
    }

    stream_file_response(state, &file_id, "public, max-age=86400").await
}

/// Storage-backed media serving: MinIO when configured, otherwise Google Drive.
pub async fn stream_file_response(
    state: &AppState,
    file_id: &str,
    cache_control: &'static str,
) -> Result<Response, StatusCode> {
    if !valid_object_key(file_id) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let runtime = state.media_config.read().await.clone();
    if let Some(minio) = runtime.storage.minio.as_ref() {
        return minio::stream_object_response(minio, file_id, cache_control).await;
    }
    drive::stream_drive_file_response(state, file_id, cache_control).await
}

/// Download an object fully into memory (used for atomic view-once media).
pub async fn download_object_bytes(
    state: &AppState,
    file_id: &str,
) -> Result<Vec<u8>, StatusCode> {
    if !valid_object_key(file_id) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let runtime = state.media_config.read().await.clone();
    if let Some(minio) = runtime.storage.minio.as_ref() {
        return minio::get_object_bytes(minio, file_id).await;
    }
    drive::download_drive_file_bytes(state, file_id).await
}

/// Storage-backed object upload: MinIO when configured, otherwise Google Drive.
pub async fn upload_object(
    state: &AppState,
    filename: &str,
    mime: &str,
    bytes: Vec<u8>,
    folder_id: Option<&str>,
    make_public: bool,
    key_prefix: &str,
) -> Result<String, (StatusCode, String)> {
    let runtime = state.media_config.read().await.clone();
    if let Some(minio) = runtime.storage.minio.as_ref() {
        let key = format!("{key_prefix}{}", random_id(20));
        minio::put_object(minio, &key, mime, bytes).await?;
        Ok(key)
    } else {
        drive::upload_bytes_to_drive(state, filename, mime, bytes, folder_id, make_public).await
    }
}

/// Sync public visibility; MinIO serves through authenticated proxy so no-op.
pub async fn sync_public_access(state: &AppState, file_id: &str, make_public: bool) {
    if state.media_config.read().await.storage.minio.is_some() {
        return;
    }
    drive::sync_drive_anyone_permission(state, file_id, make_public).await;
}

/// Best-effort storage delete across MinIO or Google Drive.
pub async fn delete_object_best_effort(state: &AppState, file_id: &str) {
    let runtime = state.media_config.read().await.clone();
    if let Some(minio) = runtime.storage.minio.as_ref() {
        if let Err(e) = minio::delete_object(minio, file_id).await {
            tracing::warn!("best-effort minio delete failed for {file_id}: {e}");
        }
        return;
    }
    drive::delete_drive_file_best_effort(state, file_id).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{infrastructure::storage::minio::MinioConfig, model::media::MinioConfigPayload};

    #[test]
    fn validates_minio_endpoint_and_bucket() {
        assert!(validate_minio_endpoint("http://minio-local:9000").is_ok());
        assert!(validate_minio_endpoint("https://minio.internal.example/").is_ok());
        assert!(validate_minio_endpoint("ftp://minio.example").is_err());
        assert!(validate_minio_endpoint("http://169.254.169.254/latest").is_err());
        assert!(validate_minio_endpoint("http://metadata.google.internal./").is_err());
        assert!(validate_minio_endpoint("http://[::ffff:169.254.169.254]/").is_err());
        assert!(validate_minio_endpoint("http://[fd00:0ec2::0254]/").is_err());
        assert!(validate_minio_endpoint("http://100.100.100.200/").is_err());
        assert!(validate_minio_endpoint("http://user:pass@minio.example:9000").is_err());
        assert!(validate_bucket("idebox-media").is_ok());
        assert!(validate_bucket("Bad_Bucket").is_err());
        assert!(validate_bucket("ab").is_err());
    }

    #[test]
    fn blank_secret_keeps_existing_value() {
        let current = MediaStorageConfig {
            drive: None,
            minio: Some(MinioConfig {
                endpoint: "http://minio:9000".to_string(),
                access_key: "admin".to_string(),
                secret_key: "secret".to_string(),
                bucket: "idebox-media".to_string(),
                region: "us-east-1".to_string(),
                max_upload_bytes: 1024,
                inbox_prefix: "inbox/".to_string(),
            }),
        };
        let stored = plaintext_from_payload(
            MediaConfigPayload {
                minio: Some(MinioConfigPayload {
                    enabled: true,
                    endpoint: Some("http://minio:9000".to_string()),
                    access_key: None,
                    secret_key: None,
                    bucket: Some("idebox-media".to_string()),
                    region: Some("us-east-1".to_string()),
                    inbox_prefix: None,
                }),
                google_drive: None,
            },
            &current,
        )
        .unwrap();
        assert_eq!(stored.minio.unwrap().secret_key, "secret");
    }
}
