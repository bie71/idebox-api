use serde::{Deserialize, Serialize};

use crate::model::playground::common::PlaygroundUserInfo;

#[derive(Serialize)]
pub struct GoogleAuthConfigResponse {
    pub configured: bool,
    pub client_id: Option<String>,
    pub local_enabled: bool,
}

#[derive(Deserialize)]
pub struct GoogleAuthRequest {
    pub id_token: String,
}

#[derive(Deserialize)]
pub struct LocalRegisterRequest {
    pub name: String,
    pub email: String,
    pub password: String,
}

#[derive(Deserialize)]
pub struct LocalLoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct GoogleAuthResponse {
    pub ok: bool,
    pub token: String,
    pub expires_at: String,
    pub user: PlaygroundUserInfo,
}

#[derive(Serialize)]
pub struct GoogleMeResponse {
    pub authenticated: bool,
    pub user: PlaygroundUserInfo,
}
