use axum::{
    body::Body,
    extract::{Multipart, Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
    Json,
};
use chrono::{DateTime, Utc};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

use crate::AppState;

#[derive(Clone)]
pub struct DriveConfig {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
    pub folder_id: Option<String>,
    pub playground_folder_id: Option<String>,
    pub max_upload_bytes: usize,
}

#[derive(Clone)]
pub struct CachedAccessToken {
    pub token: String,
    pub expires_at: Instant,
}

#[derive(Serialize)]
pub struct MediaStatusResponse {
    pub configured: bool,
    pub folder_id: Option<String>,
    pub max_upload_mb: usize,
}

#[derive(Serialize)]
pub struct MediaItem {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    pub created_time: Option<String>,
    pub modified_time: Option<String>,
    pub web_view_link: Option<String>,
    pub proxy_url: String,
    pub direct_url: String,
    pub is_image: bool,
}

#[derive(Serialize)]
pub struct ListMediaResponse {
    pub configured: bool,
    pub max_upload_mb: usize,
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<MediaItem>,
    pub next_page_token: Option<String>,
}

#[derive(Serialize)]
pub struct MediaError {
    pub error: String,
}

#[derive(Deserialize)]
pub struct ListMediaQuery {
    pub q: Option<String>,
    pub limit: Option<u32>,
    pub page_token: Option<String>,
}

#[derive(Deserialize)]
pub struct UpdateMediaPayload {
    pub name: Option<String>,
    pub description: Option<String>,
}

#[derive(Deserialize)]
struct OAuthTokenResponse {
    access_token: String,
    #[serde(default = "default_expires_in")]
    expires_in: u64,
}

fn default_expires_in() -> u64 {
    3500
}

#[derive(Deserialize)]
struct DriveFileDto {
    id: String,
    name: String,
    #[serde(rename = "mimeType", default)]
    mime_type: String,
    #[serde(default)]
    size: Option<String>,
    #[serde(rename = "createdTime", default)]
    created_time: Option<String>,
    #[serde(rename = "modifiedTime", default)]
    modified_time: Option<String>,
    #[serde(rename = "webViewLink", default)]
    web_view_link: Option<String>,
}

#[derive(Deserialize)]
struct DriveListDto {
    #[serde(default)]
    files: Vec<DriveFileDto>,
    #[serde(rename = "nextPageToken", default)]
    next_page_token: Option<String>,
}

fn err(status: StatusCode, msg: &str) -> (StatusCode, Json<MediaError>) {
    (
        status,
        Json(MediaError {
            error: msg.to_string(),
        }),
    )
}

fn extract_client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

#[derive(Deserialize)]
struct DriveFileMetaCheck {
    #[serde(default)]
    trashed: bool,
    #[serde(default)]
    parents: Vec<String>,
    #[serde(default)]
    size: Option<String>,
}

fn sanitize_filename(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(200)
        .collect();
    let trimmed = cleaned.trim_matches('.').trim();
    if trimmed.is_empty() {
        format!("upload-{}", chrono::Utc::now().timestamp())
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn valid_drive_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn map_drive_file(dto: DriveFileDto, base_url: &str) -> MediaItem {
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

fn map_local_media_row(row: &sqlx::postgres::PgRow, base_url: &str) -> MediaItem {
    let id: String = row.try_get("id").unwrap_or_default();
    let name: String = row.try_get("name").unwrap_or_default();
    let mime_type: String = row.try_get("mime_type").unwrap_or_default();
    let size: i64 = row.try_get("size_bytes").unwrap_or(0);
    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    let updated_at: DateTime<Utc> = row.try_get("updated_at").unwrap_or_else(|_| Utc::now());
    let proxy_url = format!("{}/v1/media/{}", base_url.trim_end_matches('/'), id);
    MediaItem {
        id,
        name,
        is_image: mime_type.starts_with("image/"),
        mime_type,
        size: size.max(0) as u64,
        created_time: Some(created_at.to_rfc3339()),
        modified_time: Some(updated_at.to_rfc3339()),
        web_view_link: None,
        direct_url: proxy_url.clone(),
        proxy_url,
    }
}

pub(crate) async fn get_access_token(
    state: &AppState,
) -> Result<String, (StatusCode, Json<MediaError>)> {
    let Some(cfg) = state.drive_config.as_ref() else {
        return Err(err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google Drive belum dikonfigurasi di server (set GDRIVE_CLIENT_ID, GDRIVE_CLIENT_SECRET, GDRIVE_REFRESH_TOKEN).",
        ));
    };

    {
        let guard = state.drive_token_cache.read().await;
        if let Some(cached) = guard.as_ref() {
            if Instant::now() + Duration::from_secs(60) < cached.expires_at {
                return Ok(cached.token.clone());
            }
        }
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init error"))?;

    let resp = client
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("client_id", cfg.client_id.as_str()),
            ("client_secret", cfg.client_secret.as_str()),
            ("refresh_token", cfg.refresh_token.as_str()),
            ("grant_type", "refresh_token"),
        ])
        .send()
        .await
        .map_err(|e| {
            tracing::error!("google oauth token request failed: {e}");
            err(
                StatusCode::BAD_GATEWAY,
                "Gagal menghubungi Google OAuth2 untuk refresh access token.",
            )
        })?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        tracing::error!("google oauth token error ({status}): {body}");
        return Err(err(
            StatusCode::BAD_GATEWAY,
            "Refresh token Google Drive tidak valid atau sudah dicabut. Cek GDRIVE_REFRESH_TOKEN di server.",
        ));
    }

    let parsed: OAuthTokenResponse = resp.json().await.map_err(|e| {
        tracing::error!("google oauth parse error: {e}");
        err(StatusCode::BAD_GATEWAY, "Respon OAuth2 Google tidak valid.")
    })?;

    let expires_in = parsed.expires_in.max(120);
    let mut guard = state.drive_token_cache.write().await;
    *guard = Some(CachedAccessToken {
        token: parsed.access_token.clone(),
        expires_at: Instant::now() + Duration::from_secs(expires_in),
    });

    Ok(parsed.access_token)
}

pub async fn media_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<MediaStatusResponse>, (StatusCode, Json<MediaError>)> {
    if crate::auth::verify_admin_request(&state, &headers)
        .await
        .is_none()
    {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    }

    let (configured, folder_id, max_upload_mb) = if let Some(minio) = state.minio_config.as_ref() {
        (true, None, minio.max_upload_bytes / (1024 * 1024))
    } else if let Some(drive) = state.drive_config.as_ref() {
        (
            true,
            drive.folder_id.clone(),
            drive.max_upload_bytes / (1024 * 1024),
        )
    } else {
        (false, None, 25)
    };

    Ok(Json(MediaStatusResponse {
        configured,
        folder_id,
        max_upload_mb,
    }))
}

pub async fn list_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListMediaQuery>,
) -> Result<Json<ListMediaResponse>, (StatusCode, Json<MediaError>)> {
    if crate::auth::verify_admin_request(&state, &headers)
        .await
        .is_none()
    {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    }

    let limit = crate::pagination::clamp_limit(
        query.limit.map(|v| v as i64),
        50,
        100,
    );
    if let Some(minio) = state.minio_config.as_ref() {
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
        let rows = sqlx::query(
            "SELECT seq, id, name, mime_type, size_bytes, created_at, updated_at
             FROM media_objects
             WHERE ($1::text = '' OR name ILIKE '%' || $1 || '%')
               AND ($2::bigint IS NULL OR seq < $2)
             ORDER BY seq DESC
             LIMIT $3",
        )
        .bind(&search)
        .bind(cursor)
        .bind(limit + 1)
        .fetch_all(&state.db)
        .await
        .map_err(|e| {
            tracing::error!("list local media failed: {e}");
            err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat daftar file lokal.")
        })?;
        let has_more = rows.len() as i64 > limit;
        let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
        let mut next_cursor: Option<String> = None;
        let mut items = Vec::with_capacity(page_rows.len());
        for row in &page_rows {
            let seq: i64 = row.try_get("seq").unwrap_or(0);
            next_cursor = Some(seq.to_string());
            items.push(map_local_media_row(row, &state.public_base_url));
        }
        let next_cursor = if has_more { next_cursor } else { None };
        let meta = crate::pagination::PageMeta::new(
            items.len(),
            limit,
            has_more,
            next_cursor.clone(),
        );
        return Ok(Json(ListMediaResponse {
            configured: true,
            max_upload_mb: minio.max_upload_bytes / (1024 * 1024),
            meta,
            items,
            next_page_token: next_cursor,
        }));
    }

    let Some(cfg) = state.drive_config.as_ref() else {
        return Ok(Json(ListMediaResponse {
            configured: false,
            max_upload_mb: 25,
            meta: crate::pagination::PageMeta::new(0, limit, false, None),
            items: vec![],
            next_page_token: None,
        }));
    };

    let token = get_access_token(&state).await?;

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
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init error"))?;

    let resp = client
        .get("https://www.googleapis.com/drive/v3/files")
        .bearer_auth(&token)
        .query(&params)
        .send()
        .await
        .map_err(|e| {
            tracing::error!("drive list failed: {e}");
            err(StatusCode::BAD_GATEWAY, "Gagal memuat daftar file dari Google Drive.")
        })?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        tracing::error!("drive list error: {body}");
        return Err(err(
            StatusCode::BAD_GATEWAY,
            "Google Drive menolak permintaan daftar file.",
        ));
    }

    let dto: DriveListDto = resp.json().await.map_err(|e| {
        tracing::error!("drive list parse error: {e}");
        err(StatusCode::BAD_GATEWAY, "Gagal membaca respon daftar file Google Drive.")
    })?;

    let items: Vec<MediaItem> = dto
        .files
        .into_iter()
        .map(|f| map_drive_file(f, &state.public_base_url))
        .collect();
    let count = items.len();
    let has_more = dto.next_page_token.is_some();
    let meta = crate::pagination::PageMeta::new(
        count,
        limit,
        has_more,
        dto.next_page_token.clone(),
    );

    Ok(Json(ListMediaResponse {
        configured: true,
        max_upload_mb: cfg.max_upload_bytes / (1024 * 1024),
        meta,
        items,
        next_page_token: dto.next_page_token,
    }))
}

pub async fn upload_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<MediaItem>), (StatusCode, Json<MediaError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let drive_cfg = state.drive_config.as_ref();
    let minio_cfg = state.minio_config.as_ref();
    let Some(max_bytes) = minio_cfg
        .map(|c| c.max_upload_bytes)
        .or_else(|| drive_cfg.map(|c| c.max_upload_bytes))
    else {
        return Err(err(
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
        err(
            StatusCode::BAD_REQUEST,
            &format!("Gagal membaca multipart form: {e}"),
        )
    })? {
        let field_name = field.name().unwrap_or("").to_string();
        if field_name == "file" {
            original_name = field.file_name().map(|s| s.to_string());
            content_type = field.content_type().map(|s| s.to_string());

            let rand_suffix: u64 = rand::thread_rng().gen();
            let path = std::env::temp_dir().join(format!("idebox-upload-{rand_suffix}.tmp"));
            let mut tmp_file = tokio::fs::File::create(&path).await.map_err(|_| {
                err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Gagal membuat file sementara untuk streaming upload.",
                )
            })?;
            temp_path = Some(path.clone());

            while let Some(chunk) = field.chunk().await.map_err(|e| {
                let _ = std::fs::remove_file(&path);
                err(
                    StatusCode::BAD_REQUEST,
                    &format!("Gagal membaca stream file: {e}"),
                )
            })? {
                total_bytes += chunk.len() as u64;
                if total_bytes > max_bytes as u64 {
                    drop(tmp_file);
                    let _ = tokio::fs::remove_file(&path).await;
                    return Err(err(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        &format!("Ukuran file melebihi batas maksimal {} MB.", max_mb),
                    ));
                }
                if let Err(e) = tmp_file.write_all(&chunk).await {
                    drop(tmp_file);
                    let _ = tokio::fs::remove_file(&path).await;
                    tracing::error!("temp file write failed: {e}");
                    return Err(err(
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
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Field 'file' wajib disertakan pada multipart/form-data.",
        ));
    };

    if total_bytes == 0 {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(err(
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
        let bytes = match tokio::fs::read(&path).await {
            Ok(b) => b,
            Err(e) => {
                let _ = tokio::fs::remove_file(&path).await;
                tracing::error!("local upload read failed: {e}");
                return Err(err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Gagal membaca file sementara upload.",
                ));
            }
        };
        let _ = tokio::fs::remove_file(&path).await;
        let object_id = format!(
            "m{}{:x}",
            Utc::now().timestamp_millis(),
            rand::thread_rng().gen::<u64>()
        );
        if let Err((code, msg)) =
            crate::minio::put_object(minio, &object_id, &mime, bytes).await
        {
            return Err(err(code, &msg));
        }
        if let Err(e) = sqlx::query(
            "INSERT INTO media_objects (id, name, object_key, mime_type, size_bytes, is_public)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(&object_id)
        .bind(&final_name)
        .bind(&object_id)
        .bind(&mime)
        .bind(total_bytes as i64)
        .bind(make_public)
        .execute(&state.db)
        .await
        {
            tracing::error!("local media insert failed: {e}");
            let _ = crate::minio::delete_object(minio, &object_id).await;
            return Err(err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal mencatat metadata file lokal.",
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
        let ip = extract_client_ip(&headers);
        crate::logs::record_log(
            &state.db,
            "media.uploaded",
            &admin_user,
            &ip,
            &format!(
                "Upload '{}' ({}, {} bytes) ke MinIO lokal",
                item.name, item.mime_type, item.size
            ),
        )
        .await;
        return Ok((StatusCode::CREATED, Json(item)));
    }

    let Some(cfg) = drive_cfg else {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google Drive belum dikonfigurasi di server.",
        ));
    };

    let token = match get_access_token(&state).await {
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
            return Err(err(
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
            return Err(err(
                StatusCode::BAD_GATEWAY,
                "Gagal memulai sesi upload ke Google Drive.",
            ));
        }
    };

    if !init_resp.status().is_success() {
        let body = init_resp.text().await.unwrap_or_default();
        let _ = tokio::fs::remove_file(&path).await;
        tracing::error!("drive resumable init error: {body}");
        return Err(err(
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
            return Err(err(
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
            return Err(err(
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
        err(StatusCode::BAD_GATEWAY, "Gagal mengunggah file ke Google Drive.")
    })?;

    if !upload_resp.status().is_success() {
        let body = upload_resp.text().await.unwrap_or_default();
        tracing::error!("drive upload error: {body}");
        return Err(err(
            StatusCode::BAD_GATEWAY,
            "Google Drive menolak upload file. Pastikan kuota Drive mencukupi.",
        ));
    }

    let dto: DriveFileDto = upload_resp.json().await.map_err(|e| {
        tracing::error!("drive upload parse error: {e}");
        err(StatusCode::BAD_GATEWAY, "Respon upload Google Drive tidak valid.")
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
    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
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
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(file_id): Path<String>,
    Json(payload): Json<UpdateMediaPayload>,
) -> Result<Json<MediaItem>, (StatusCode, Json<MediaError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if !valid_drive_id(&file_id) {
        return Err(err(StatusCode::BAD_REQUEST, "ID file media tidak valid."));
    }

    if state.minio_config.is_some() {
        if payload.name.is_none() && payload.description.is_none() {
            return Err(err(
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
            sqlx::query(
                "UPDATE media_objects
                 SET name = $2, updated_at = NOW()
                 WHERE id = $1
                 RETURNING id, name, mime_type, size_bytes, created_at, updated_at",
            )
            .bind(&file_id)
            .bind(&name)
            .fetch_optional(&state.db)
            .await
        } else {
            sqlx::query(
                "SELECT id, name, mime_type, size_bytes, created_at, updated_at
                 FROM media_objects WHERE id = $1",
            )
            .bind(&file_id)
            .fetch_optional(&state.db)
            .await
        }
        .map_err(|e| {
            tracing::error!("update local media failed: {e}");
            err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui file lokal.")
        })?;
        let Some(row) = row else {
            return Err(err(StatusCode::NOT_FOUND, "File tidak ditemukan."));
        };
        let item = map_local_media_row(&row, &state.public_base_url);
        let ip = extract_client_ip(&headers);
        crate::logs::record_log(
            &state.db,
            "media.updated",
            &admin_user,
            &ip,
            &format!("Rename/update file lokal {} -> '{}'", item.id, item.name),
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
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Minimal satu field (name atau description) harus diisi.",
        ));
    }

    let token = get_access_token(&state).await?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init error"))?;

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
            err(StatusCode::BAD_GATEWAY, "Gagal memperbarui metadata file di Google Drive.")
        })?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        tracing::error!("drive update error ({status}): {body}");
        return Err(err(
            if status == reqwest::StatusCode::NOT_FOUND {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_GATEWAY
            },
            "Gagal memperbarui file di Google Drive.",
        ));
    }

    let dto: DriveFileDto = resp
        .json()
        .await
        .map_err(|_| err(StatusCode::BAD_GATEWAY, "Respon update Google Drive tidak valid."))?;

    let item = map_drive_file(dto, &state.public_base_url);
    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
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
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(file_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<MediaError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if !valid_drive_id(&file_id) {
        return Err(err(StatusCode::BAD_REQUEST, "ID file media tidak valid."));
    }

    if let Some(minio) = state.minio_config.as_ref() {
        let _ = sqlx::query("DELETE FROM media_objects WHERE id = $1")
            .bind(&file_id)
            .execute(&state.db)
            .await;
        if let Err(e) = crate::minio::delete_object(minio, &file_id).await {
            tracing::warn!("local media delete failed for {file_id}: {e}");
        }
        let ip = extract_client_ip(&headers);
        crate::logs::record_log(
            &state.db,
            "media.deleted",
            &admin_user,
            &ip,
            &format!("Menghapus file lokal ID: {file_id}"),
        )
        .await;
        return Ok(StatusCode::NO_CONTENT);
    }

    let token = get_access_token(&state).await?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init error"))?;

    let url = format!("https://www.googleapis.com/drive/v3/files/{file_id}");
    let resp = client
        .delete(&url)
        .bearer_auth(&token)
        .send()
        .await
        .map_err(|e| {
            tracing::error!("drive delete failed: {e}");
            err(StatusCode::BAD_GATEWAY, "Gagal menghapus file di Google Drive.")
        })?;

    if !resp.status().is_success() && resp.status() != reqwest::StatusCode::NOT_FOUND {
        let body = resp.text().await.unwrap_or_default();
        tracing::error!("drive delete error: {body}");
        return Err(err(
            StatusCode::BAD_GATEWAY,
            "Google Drive menolak penghapusan file.",
        ));
    }

    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "media.deleted",
        &admin_user,
        &ip,
        &format!("Menghapus file Google Drive ID: {file_id}"),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn serve_media(
    State(state): State<AppState>,
    Path(file_id): Path<String>,
) -> Result<Response, StatusCode> {
    if !valid_drive_id(&file_id) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let media_vis: Option<String> =
        sqlx::query_scalar("SELECT visibility FROM playground_media WHERE drive_file_id = $1")
            .bind(&file_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();

    if media_vis.as_deref() == Some("private") {
        return Err(StatusCode::FORBIDDEN);
    }

    stream_drive_file_response(&state, &file_id, "public, max-age=86400").await
}

pub(crate) async fn stream_drive_file_response(
    state: &AppState,
    file_id: &str,
    cache_control: &'static str,
) -> Result<Response, StatusCode> {
    if !valid_drive_id(file_id) {
        return Err(StatusCode::BAD_REQUEST);
    }

    if let Some(minio) = state.minio_config.as_ref() {
        return crate::minio::stream_object_response(minio, file_id, cache_control).await;
    }

    let Some(cfg) = state.drive_config.as_ref() else {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    };

    let token = get_access_token(state)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let url = format!("https://www.googleapis.com/drive/v3/files/{file_id}");

    // Verify file metadata first: must not be trashed, within size limit,
    // and strictly confined inside GDRIVE_FOLDER_ID when configured.
    let meta_resp = client
        .get(&url)
        .bearer_auth(&token)
        .query(&[("fields", "trashed,parents,size")])
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;

    if meta_resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(StatusCode::NOT_FOUND);
    }
    if !meta_resp.status().is_success() {
        return Err(StatusCode::BAD_GATEWAY);
    }

    let meta: DriveFileMetaCheck = meta_resp
        .json()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;

    if meta.trashed {
        return Err(StatusCode::NOT_FOUND);
    }
    let allowed_folders: Vec<&str> = [
        cfg.folder_id.as_deref(),
        cfg.playground_folder_id.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !allowed_folders.is_empty()
        && !meta
            .parents
            .iter()
            .any(|p| allowed_folders.iter().any(|f| f == p))
    {
        return Err(StatusCode::NOT_FOUND);
    }
    if let Some(sz) = meta.size.as_deref().and_then(|s| s.parse::<usize>().ok()) {
        if sz > cfg.max_upload_bytes {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
    }

    let resp = client
        .get(&url)
        .bearer_auth(&token)
        .query(&[("alt", "media")])
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(StatusCode::NOT_FOUND);
    }
    if !resp.status().is_success() {
        return Err(StatusCode::BAD_GATEWAY);
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'; sandbox",
        );

    if let Some(cl) = resp.headers().get(reqwest::header::CONTENT_LENGTH).cloned() {
        builder = builder.header(header::CONTENT_LENGTH, cl);
    }

    builder
        .body(Body::from_stream(resp.bytes_stream()))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

pub(crate) async fn upload_bytes_to_drive(
    state: &AppState,
    filename: &str,
    mime: &str,
    bytes: Vec<u8>,
    folder_id: Option<&str>,
    make_public: bool,
) -> Result<String, (StatusCode, String)> {
    let token = get_access_token(state)
        .await
        .map_err(|(code, Json(e))| (code, e.error))?;

    let total_bytes = bytes.len();
    let mut metadata = serde_json::json!({
        "name": sanitize_filename(filename),
    });
    if let Some(folder) = folder_id {
        metadata["parents"] = serde_json::json!([folder]);
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init error".to_string()))?;

    let init_resp = client
        .post("https://www.googleapis.com/upload/drive/v3/files")
        .bearer_auth(&token)
        .query(&[("uploadType", "resumable"), ("fields", "id")])
        .header("X-Upload-Content-Type", mime)
        .header("X-Upload-Content-Length", total_bytes.to_string())
        .json(&metadata)
        .send()
        .await
        .map_err(|e| {
            tracing::error!("playground drive init failed: {e}");
            (StatusCode::BAD_GATEWAY, "Gagal menghubungi Google Drive.".to_string())
        })?;

    if !init_resp.status().is_success() {
        let body = init_resp.text().await.unwrap_or_default();
        tracing::error!("playground drive init error: {body}");
        return Err((StatusCode::BAD_GATEWAY, "Google Drive menolak inisialisasi upload.".to_string()));
    }

    let upload_uri = init_resp
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .ok_or_else(|| {
            (StatusCode::BAD_GATEWAY, "Google Drive tidak mengembalikan Location URI.".to_string())
        })?;

    let upload_resp = client
        .put(&upload_uri)
        .header(reqwest::header::CONTENT_TYPE, mime)
        .header(reqwest::header::CONTENT_LENGTH, total_bytes)
        .body(bytes)
        .send()
        .await
        .map_err(|e| {
            tracing::error!("playground drive upload failed: {e}");
            (StatusCode::BAD_GATEWAY, "Gagal mengunggah gambar ke Google Drive.".to_string())
        })?;

    if !upload_resp.status().is_success() {
        let body = upload_resp.text().await.unwrap_or_default();
        tracing::error!("playground drive upload error: {body}");
        return Err((StatusCode::BAD_GATEWAY, "Google Drive menolak upload gambar.".to_string()));
    }

    #[derive(Deserialize)]
    struct CreatedId {
        id: String,
    }
    let created: CreatedId = upload_resp.json().await.map_err(|_| {
        (StatusCode::BAD_GATEWAY, "Respon upload Google Drive tidak valid.".to_string())
    })?;

    if make_public {
        let perm_url = format!("https://www.googleapis.com/drive/v3/files/{}/permissions", created.id);
        if let Err(e) = client
            .post(&perm_url)
            .bearer_auth(&token)
            .json(&serde_json::json!({ "role": "reader", "type": "anyone" }))
            .send()
            .await
        {
            tracing::warn!("failed to set public permission for {}: {e}", created.id);
        }
    }

    Ok(created.id)
}

pub(crate) async fn sync_drive_anyone_permission(
    state: &AppState,
    file_id: &str,
    make_public: bool,
) {
    if state.minio_config.is_some() {
        return;
    }
    if !valid_drive_id(file_id) {
        return;
    }
    let Ok(token) = get_access_token(state).await else {
        return;
    };
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
    else {
        return;
    };
    if make_public {
        let perm_url = format!("https://www.googleapis.com/drive/v3/files/{file_id}/permissions");
        let _ = client
            .post(&perm_url)
            .bearer_auth(&token)
            .json(&serde_json::json!({ "role": "reader", "type": "anyone" }))
            .send()
            .await;
    } else {
        let perm_url = format!("https://www.googleapis.com/drive/v3/files/{file_id}/permissions/anyoneWithLink");
        let _ = client.delete(&perm_url).bearer_auth(&token).send().await;
    }
}

pub(crate) async fn delete_drive_file_best_effort(state: &AppState, file_id: &str) {
    if !valid_drive_id(file_id) {
        return;
    }
    if let Some(minio) = state.minio_config.as_ref() {
        if let Err(e) = crate::minio::delete_object(minio, file_id).await {
            tracing::warn!("best-effort minio delete failed for {file_id}: {e}");
        }
        return;
    }
    let Ok(token) = get_access_token(state).await else {
        return;
    };
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
    else {
        return;
    };
    let url = format!("https://www.googleapis.com/drive/v3/files/{file_id}");
    if let Err(e) = client.delete(&url).bearer_auth(&token).send().await {
        tracing::warn!("best-effort drive delete failed for {file_id}: {e}");
    }
}
