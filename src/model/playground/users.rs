use serde::{Deserialize, Serialize};

use crate::model::playground::common::PlaygroundUserInfo;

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
