use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct ContactRequest {
    pub nama: String,
    pub email: String,
    #[serde(default)]
    pub telepon: String,
    pub pesan: String,
    /// Honeypot field — bots tend to fill this; real users leave it empty.
    #[serde(default)]
    pub website: String,
}

#[derive(Serialize)]
pub struct ContactResponse {
    pub ok: bool,
    pub id: String,
    pub message: String,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct ContactMessageItem {
    pub id: String,
    pub nama: String,
    pub email: String,
    #[serde(default)]
    pub telepon: String,
    pub pesan: String,
    pub remote_ip: String,
    pub telegram_sent: bool,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct ListContactMessagesQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct ListContactMessagesResponse {
    #[serde(flatten)]
    pub meta: crate::helper::pagination::PageMeta,
    pub messages: Vec<ContactMessageItem>,
}
