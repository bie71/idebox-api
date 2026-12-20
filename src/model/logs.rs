use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct ListLogsQuery {
    pub prefix: Option<String>,
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct ActivityLogItem {
    pub id: i64,
    pub event_type: String,
    pub actor: String,
    pub remote_ip: String,
    pub detail: String,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct ListLogsResponse {
    #[serde(flatten)]
    pub meta: crate::helper::pagination::PageMeta,
    pub logs: Vec<ActivityLogItem>,
}
