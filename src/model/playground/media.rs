use serde::Serialize;

#[derive(Serialize)]
pub struct UploadPlaygroundMediaResponse {
    pub file_id: String,
    pub mime_type: String,
    pub size_bytes: usize,
    pub visibility: String,
    pub url: String,
}

#[derive(Serialize)]
pub struct UploadProfileAvatarResponse {
    pub ok: bool,
    pub user: crate::model::playground::common::PlaygroundUserInfo,
}
