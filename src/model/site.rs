use serde::Serialize;
use serde_json::Value;

#[derive(Serialize)]
pub struct SiteConfigResponse {
    pub configured: bool,
    pub data: Option<Value>,
    pub updated_by: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Serialize)]
pub struct SaveSiteConfigResponse {
    pub ok: bool,
    pub updated_by: String,
    pub updated_at: String,
}
