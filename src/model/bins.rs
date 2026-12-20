use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize)]
pub struct CreateBinResponse {
    pub id: String,
    pub hook_url: String,
    pub inspect_url: String,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct WebhookCaptureResponse {
    pub ok: bool,
    pub bin_id: String,
    pub request_id: String,
    pub captured_at: String,
}

#[derive(Serialize)]
pub struct CapturedRequest {
    pub id: String,
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    pub remote_ip: String,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct ListBinRequestsQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct ListBinRequestsResponse {
    pub bin_id: String,
    #[serde(flatten)]
    pub meta: crate::helper::pagination::PageMeta,
    pub requests: Vec<CapturedRequest>,
}
