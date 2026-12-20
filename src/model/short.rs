use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct CreateShortRequest {
    pub url: String,
    pub code: Option<String>,
}

#[derive(Serialize)]
pub struct ShortLinkResponse {
    pub code: String,
    pub short_url: String,
    pub target_url: String,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct ShortStatsResponse {
    pub code: String,
    pub target_url: String,
    pub clicks: i64,
    pub created_at: String,
    pub last_clicked_at: Option<String>,
}
