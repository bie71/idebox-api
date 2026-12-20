use axum::{
    body::Body,
    http::{header, StatusCode},
    response::Response,
    Json,
};
use serde::Deserialize;
use std::time::{Duration, Instant};

use crate::{
    model::error::{api_err, ApiError},
    AppState,
};

#[derive(Clone)]
pub struct DriveConfig {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
    pub folder_id: Option<String>,
    pub playground_folder_id: Option<String>,
    pub inbox_folder_id: Option<String>,
    pub max_upload_bytes: usize,
}

#[derive(Clone)]
pub struct CachedAccessToken {
    pub token: String,
    pub expires_at: Instant,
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
struct DriveFileMetaCheck {
    #[serde(default)]
    trashed: bool,
    #[serde(default)]
    parents: Vec<String>,
    #[serde(default)]
    size: Option<String>,
}

pub(crate) async fn get_access_token(
    state: &AppState,
) -> Result<String, (StatusCode, Json<ApiError>)> {
    let Some(cfg) = state.media_config.read().await.storage.drive.clone() else {
        return Err(api_err(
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
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init error"))?;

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
            api_err(
                StatusCode::BAD_GATEWAY,
                "Gagal menghubungi Google OAuth2 untuk refresh access token.",
            )
        })?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        tracing::error!("google oauth token error ({status}): {body}");
        return Err(api_err(
            StatusCode::BAD_GATEWAY,
            "Refresh token Google Drive tidak valid atau sudah dicabut. Cek GDRIVE_REFRESH_TOKEN di server.",
        ));
    }

    let parsed: OAuthTokenResponse = resp.json().await.map_err(|e| {
        tracing::error!("google oauth parse error: {e}");
        api_err(StatusCode::BAD_GATEWAY, "Respon OAuth2 Google tidak valid.")
    })?;

    let expires_in = parsed.expires_in.max(120);
    let mut guard = state.drive_token_cache.write().await;
    *guard = Some(CachedAccessToken {
        token: parsed.access_token.clone(),
        expires_at: Instant::now() + Duration::from_secs(expires_in),
    });

    Ok(parsed.access_token)
}

pub(crate) async fn stream_drive_file_response(
    state: &AppState,
    file_id: &str,
    cache_control: &'static str,
) -> Result<Response, StatusCode> {
    if !super::valid_media_id(file_id) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let Some(cfg) = state.media_config.read().await.storage.drive.clone() else {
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
        cfg.inbox_folder_id.as_deref(),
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

pub(crate) async fn download_drive_file_bytes(
    state: &AppState,
    file_id: &str,
) -> Result<Vec<u8>, StatusCode> {
    if !super::valid_media_id(file_id) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let Some(cfg) = state.media_config.read().await.storage.drive.clone() else {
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
    let meta: DriveFileMetaCheck = meta_resp.json().await.map_err(|_| StatusCode::BAD_GATEWAY)?;
    if meta.trashed {
        return Err(StatusCode::NOT_FOUND);
    }
    let allowed_folders: Vec<&str> = [
        cfg.folder_id.as_deref(),
        cfg.playground_folder_id.as_deref(),
        cfg.inbox_folder_id.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !allowed_folders.is_empty()
        && !meta.parents.iter().any(|p| allowed_folders.iter().any(|f| f == p))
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
    resp.bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|_| StatusCode::BAD_GATEWAY)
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
        "name": super::sanitize_filename(filename),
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
    if !super::valid_media_id(file_id) {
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
    if !super::valid_media_id(file_id) {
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
