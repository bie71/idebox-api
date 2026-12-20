use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone)]
pub struct AuthUser {
    pub id: i32,
    pub username: String,
    pub role: String,
    #[allow(dead_code)]
    pub permissions: Value,
}

pub fn default_mock_role() -> String {
    "mock_user".to_string()
}

pub fn default_permissions_for_role(role: &str) -> Value {
    if role == "admin" {
        serde_json::json!({
            "mock_read": true,
            "mock_edit": true,
            "mock_delete": true,
            "mock_restart": true,
            "mock_logs": true
        })
    } else {
        serde_json::json!({
            "mock_read": true,
            "mock_edit": true,
            "mock_delete": false,
            "mock_restart": false,
            "mock_logs": true
        })
    }
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct LoginResponse {
    pub ok: bool,
    pub token: String,
    pub username: String,
    pub role: String,
    pub permissions: Value,
    pub expires_at: String,
}

#[derive(Serialize)]
pub struct MeResponse {
    pub authenticated: bool,
    pub username: String,
    pub role: String,
    pub permissions: Value,
    pub expires_at: String,
}

#[derive(Serialize)]
pub struct UserItem {
    pub id: i32,
    pub username: String,
    pub role: String,
    pub permissions: Value,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct ListUsersQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct ListUsersResponse {
    #[serde(flatten)]
    pub meta: crate::helper::pagination::PageMeta,
    pub users: Vec<UserItem>,
}

#[derive(Deserialize)]
pub struct CreateUserRequest {
    pub username: String,
    pub password: String,
    #[serde(default = "default_mock_role")]
    pub role: String,
    #[serde(default)]
    pub permissions: Option<Value>,
}

#[derive(Deserialize)]
pub struct UpdateUserRequest {
    pub role: Option<String>,
    pub permissions: Option<Value>,
    pub password: Option<String>,
}
