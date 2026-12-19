use axum::{
    extract::{Multipart, Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

use crate::{
    error::{api_err, ApiError},
    helpers::{client_ip, random_id},
    AppState,
};

mod drive;
pub(crate) mod minio;
pub(crate) mod settings;

pub use drive::{CachedAccessToken, DriveConfig};
use settings::{MediaConfigPayload, RuntimeMediaConfig};

#[derive(Serialize)]
pub struct MinioStatusResponse {
    pub configured: bool,
    pub endpoint: Option<String>,
    pub bucket: Option<String>,
    pub region: Option<String>,
    pub inbox_prefix: Option<String>,
    pub access_key_set: bool,
    pub secret_key_set: bool,
}

#[derive(Serialize)]
pub struct DriveStatusResponse {
    pub configured: bool,
    pub client_id: Option<String>,
    pub folder_id: Option<String>,
    pub playground_folder_id: Option<String>,
    pub inbox_folder_id: Option<String>,
    pub client_secret_set: bool,
    pub refresh_token_set: bool,
}

#[derive(Serialize)]
pub struct MediaStatusResponse {
    pub configured: bool,
    pub storage: Option<&'static str>,
    pub source: &'static str,
    pub folder_id: Option<String>,
    pub max_upload_mb: usize,
    pub updated_by: Option<String>,
    pub updated_at: Option<String>,
    pub minio: MinioStatusResponse,
    pub google_drive: DriveStatusResponse,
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
    pub storage: Option<&'static str>,
    pub max_upload_mb: usize,
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<MediaItem>,
    pub next_page_token: Option<String>,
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

pub(crate) fn valid_media_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Stored object key (MinIO keys may contain a server-controlled prefix like `inbox/`).
pub(crate) fn valid_object_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 200
        && !key.starts_with('/')
        && !key.ends_with('/')
        && !key.contains("..")
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

/// Normalize MinIO inbox folder prefix to a safe trailing-slash key prefix.
pub(crate) fn normalize_inbox_prefix(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Ok("inbox/".to_string());
    }
    if trimmed.len() > 96 {
        return Err("MINIO_INBOX_PREFIX maksimal 96 karakter.".to_string());
    }
    let valid = trimmed.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    });
    if !valid {
        return Err("MINIO_INBOX_PREFIX hanya boleh huruf, angka, '-', '_', '.', dan '/'.".to_string());
    }
    Ok(format!("{trimmed}/"))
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

pub async fn media_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<NoStoreJson<MediaStatusResponse>, (StatusCode, Json<ApiError>)> {
    if crate::auth::verify_admin_request(&state, &headers)
        .await
        .is_none()
    {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    }
    let runtime = state.media_config.read().await.clone();
    Ok(no_store_json(build_media_status(&state, &runtime)))
}

pub async fn save_media_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<MediaConfigPayload>,
) -> Result<NoStoreJson<MediaStatusResponse>, (StatusCode, Json<ApiError>)> {
    let runtime = settings::save_config(&state, &headers, payload).await?;
    Ok(no_store_json(build_media_status(&state, &runtime)))
}

pub async fn reset_media_config(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<NoStoreJson<MediaStatusResponse>, (StatusCode, Json<ApiError>)> {
    let runtime = settings::reset_config(&state, &headers).await?;
    Ok(no_store_json(build_media_status(&state, &runtime)))
}

type NoStoreJson<T> = ([(header::HeaderName, &'static str); 1], Json<T>);

fn no_store_json<T>(body: T) -> NoStoreJson<T> {
    ([(header::CACHE_CONTROL, "no-store")], Json(body))
}

pub async fn list_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListMediaQuery>,
) -> Result<Json<ListMediaResponse>, (StatusCode, Json<ApiError>)> {
    if crate::auth::verify_admin_request(&state, &headers)
        .await
        .is_none()
    {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    }

    let limit = crate::pagination::clamp_limit(
        query.limit.map(|v| v as i64),
        50,
        100,
    );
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
            api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat daftar file MinIO.")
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
            meta: crate::pagination::PageMeta::new(0, limit, false, None),
            items: vec![],
            next_page_token: None,
        }));
    };

    let token = drive::get_access_token(&state).await?;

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
    let meta = crate::pagination::PageMeta::new(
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
    State(state): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<MediaItem>), (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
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
        let ip = client_ip(&headers);
        crate::logs::record_log(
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

    let token = match drive::get_access_token(&state).await {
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

    let dto: DriveFileDto = upload_resp.json().await.map_err(|e| {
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
    let ip = client_ip(&headers);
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
) -> Result<Json<MediaItem>, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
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
            tracing::error!("minio media update failed: {e}");
            api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui file MinIO.")
        })?;
        let Some(row) = row else {
            return Err(api_err(StatusCode::NOT_FOUND, "File tidak ditemukan."));
        };
        let item = map_local_media_row(&row, &state.public_base_url);
        let ip = client_ip(&headers);
        crate::logs::record_log(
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

    let token = drive::get_access_token(&state).await?;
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

    let dto: DriveFileDto = resp
        .json()
        .await
        .map_err(|_| api_err(StatusCode::BAD_GATEWAY, "Respon update Google Drive tidak valid."))?;

    let item = map_drive_file(dto, &state.public_base_url);
    let ip = client_ip(&headers);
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
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if !valid_media_id(&file_id) {
        return Err(api_err(StatusCode::BAD_REQUEST, "ID file media tidak valid."));
    }

    let runtime = state.media_config.read().await.clone();
    if let Some(minio) = runtime.storage.minio.as_ref() {
        let _ = sqlx::query("DELETE FROM media_objects WHERE id = $1")
            .bind(&file_id)
            .execute(&state.db)
            .await;
        if let Err(e) = minio::delete_object(minio, &file_id).await {
            tracing::warn!("minio media delete failed for {file_id}: {e}");
        }
        let ip = client_ip(&headers);
        crate::logs::record_log(
            &state.db,
            "media.deleted",
            &admin_user,
            &ip,
            &format!("Menghapus file MinIO ID: {file_id}"),
        )
        .await;
        return Ok(StatusCode::NO_CONTENT);
    }

    let token = drive::get_access_token(&state).await?;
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

    let ip = client_ip(&headers);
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
    if !valid_media_id(&file_id) {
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

    stream_file_response(&state, &file_id, "public, max-age=86400").await
}



/// Storage-backed media serving: MinIO when configured, otherwise Google Drive.
pub(crate) async fn stream_file_response(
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
pub(crate) async fn download_object_bytes(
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
pub(crate) async fn upload_object(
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
pub(crate) async fn sync_public_access(state: &AppState, file_id: &str, make_public: bool) {
    if state.media_config.read().await.storage.minio.is_some() {
        return;
    }
    drive::sync_drive_anyone_permission(state, file_id, make_public).await;
}

/// Best-effort storage delete across MinIO or Google Drive.
pub(crate) async fn delete_object_best_effort(state: &AppState, file_id: &str) {
    let runtime = state.media_config.read().await.clone();
    if let Some(minio) = runtime.storage.minio.as_ref() {
        if let Err(e) = minio::delete_object(minio, file_id).await {
            tracing::warn!("best-effort minio delete failed for {file_id}: {e}");
        }
        return;
    }
    drive::delete_drive_file_best_effort(state, file_id).await;
}
