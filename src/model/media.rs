use axum::{http::header, Json};
use serde::{Deserialize, Serialize};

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
    pub meta: crate::helper::pagination::PageMeta,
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
pub(crate) struct DriveFileDto {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(rename = "mimeType", default)]
    pub(crate) mime_type: String,
    #[serde(default)]
    pub(crate) size: Option<String>,
    #[serde(rename = "createdTime", default)]
    pub(crate) created_time: Option<String>,
    #[serde(rename = "modifiedTime", default)]
    pub(crate) modified_time: Option<String>,
    #[serde(rename = "webViewLink", default)]
    pub(crate) web_view_link: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct DriveListDto {
    #[serde(default)]
    pub(crate) files: Vec<DriveFileDto>,
    #[serde(rename = "nextPageToken", default)]
    pub(crate) next_page_token: Option<String>,
}

#[derive(Deserialize)]
pub struct MediaConfigPayload {
    #[serde(default)]
    pub minio: Option<MinioConfigPayload>,
    #[serde(default)]
    pub google_drive: Option<DriveConfigPayload>,
}

#[derive(Deserialize)]
pub struct MinioConfigPayload {
    #[serde(default)]
    pub enabled: bool,
    pub endpoint: Option<String>,
    pub access_key: Option<String>,
    pub secret_key: Option<String>,
    pub bucket: Option<String>,
    pub region: Option<String>,
    pub inbox_prefix: Option<String>,
}

#[derive(Deserialize)]
pub struct DriveConfigPayload {
    #[serde(default)]
    pub enabled: bool,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub refresh_token: Option<String>,
    pub folder_id: Option<String>,
    pub playground_folder_id: Option<String>,
    pub inbox_folder_id: Option<String>,
}

pub type NoStoreJson<T> = ([(header::HeaderName, &'static str); 1], Json<T>);
