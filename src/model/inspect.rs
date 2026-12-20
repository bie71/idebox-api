use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub struct HostQuery {
    pub host: String,
    pub port: Option<u16>,
}

#[derive(Deserialize)]
pub struct UrlQuery {
    pub url: String,
}

#[derive(Serialize)]
pub struct DnsInspectResponse {
    pub host: String,
    pub a_records: Vec<String>,
    pub aaaa_records: Vec<String>,
    pub latency_ms: u128,
}

#[derive(Serialize)]
pub struct SslInspectResponse {
    pub host: String,
    pub port: u16,
    pub valid: bool,
    pub subject: String,
    pub issuer: String,
    pub san: Vec<String>,
    pub not_before: String,
    pub not_after: String,
    pub days_remaining: i64,
    pub chain_length: usize,
    pub latency_ms: u128,
}

#[derive(Serialize)]
pub struct RedirectHop {
    pub url: String,
    pub status: u16,
    pub location: Option<String>,
    pub latency_ms: u128,
}

#[derive(Serialize)]
pub struct HttpInspectResponse {
    pub requested_url: String,
    pub final_url: String,
    pub status: u16,
    pub hops: Vec<RedirectHop>,
    pub headers: BTreeMap<String, String>,
    pub security_headers: BTreeMap<String, bool>,
    pub total_latency_ms: u128,
}
