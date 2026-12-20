use serde::Serialize;

#[derive(Clone, Serialize)]
pub struct PlaygroundUserInfo {
    pub id: i32,
    pub email: String,
    pub email_visibility: String,
    pub name: String,
    pub avatar_url: String,
    pub status: String,
    pub created_at: String,
}

#[derive(Clone, Serialize)]
pub struct PublicAuthor {
    pub id: i32,
    pub name: String,
    pub avatar_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}
