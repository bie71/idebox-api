use serde::Serialize;

#[derive(Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
    pub service: &'static str,
    pub version: &'static str,
    pub database: &'static str,
    pub uptime_seconds: u64,
}

#[derive(Serialize)]
pub struct IndexResponse {
    pub service: &'static str,
    pub status: &'static str,
}
