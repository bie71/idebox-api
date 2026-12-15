use axum::{extract::Query, http::StatusCode, Json};
use chrono::{DateTime, Utc};
use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::ServerName;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, net::SocketAddr, sync::Arc, time::Instant};
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::TlsConnector;
use url::Url;
use x509_parser::prelude::*;

use crate::ssrf::{resolve_public_ips, validate_hostname};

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

#[derive(Serialize)]
pub struct ApiError {
    pub error: String,
}

pub async fn inspect_dns(
    Query(q): Query<HostQuery>,
) -> Result<Json<DnsInspectResponse>, (StatusCode, Json<ApiError>)> {
    let start = Instant::now();
    let clean = validate_hostname(&q.host).map_err(bad_req)?;
    let ips = resolve_public_ips(&clean, 443).await.map_err(bad_req)?;

    let mut a_records = Vec::new();
    let mut aaaa_records = Vec::new();
    for ip in ips {
        match ip {
            std::net::IpAddr::V4(v4) => a_records.push(v4.to_string()),
            std::net::IpAddr::V6(v6) => aaaa_records.push(v6.to_string()),
        }
    }

    Ok(Json(DnsInspectResponse {
        host: clean,
        a_records,
        aaaa_records,
        latency_ms: start.elapsed().as_millis(),
    }))
}

pub async fn inspect_ssl(
    Query(q): Query<HostQuery>,
) -> Result<Json<SslInspectResponse>, (StatusCode, Json<ApiError>)> {
    let start = Instant::now();
    let clean = validate_hostname(&q.host).map_err(bad_req)?;
    let port = q.port.unwrap_or(443);
    let ips = resolve_public_ips(&clean, port).await.map_err(bad_req)?;

    let addr = SocketAddr::new(ips[0], port);
    let tcp = timeout(std::time::Duration::from_secs(8), TcpStream::connect(addr))
        .await
        .map_err(|_| bad_gateway("TCP connection timed out".to_string()))?
        .map_err(|e| bad_gateway(format!("TCP connect failed: {e}")))?;

    let mut root_store = RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    let config = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| bad_gateway(format!("TLS config error: {e}")))?
    .with_root_certificates(root_store)
    .with_no_client_auth();

    let connector = TlsConnector::from(Arc::new(config));
    let server_name = ServerName::try_from(clean.clone())
        .map_err(|_| bad_req("Invalid TLS server name".to_string()))?;

    let tls = timeout(
        std::time::Duration::from_secs(8),
        connector.connect(server_name, tcp),
    )
    .await
    .map_err(|_| bad_gateway("TLS handshake timed out".to_string()))?
    .map_err(|e| bad_gateway(format!("TLS handshake/verification failed: {e}")))?;

    let (_, session) = tls.get_ref();
    let certs = session
        .peer_certificates()
        .ok_or_else(|| bad_gateway("No peer certificates presented".to_string()))?;

    let leaf_der = certs
        .first()
        .ok_or_else(|| bad_gateway("Empty certificate chain".to_string()))?;

    let (_, cert) = X509Certificate::from_der(leaf_der.as_ref())
        .map_err(|e| bad_gateway(format!("Failed to parse X.509 certificate: {e}")))?;

    let not_before_ts = cert.validity().not_before.timestamp();
    let not_after_ts = cert.validity().not_after.timestamp();
    let not_before = DateTime::<Utc>::from_timestamp(not_before_ts, 0)
        .map(|d| d.to_rfc3339())
        .unwrap_or_default();
    let not_after_dt = DateTime::<Utc>::from_timestamp(not_after_ts, 0);
    let not_after = not_after_dt.map(|d| d.to_rfc3339()).unwrap_or_default();
    let now = Utc::now();
    let days_remaining = not_after_dt
        .map(|d| (d - now).num_days())
        .unwrap_or(0);

    let mut san = Vec::new();
    if let Ok(Some(ext)) = cert.subject_alternative_name() {
        for name in &ext.value.general_names {
            if let GeneralName::DNSName(dns) = name {
                san.push(dns.to_string());
            }
        }
    }

    Ok(Json(SslInspectResponse {
        host: clean,
        port,
        valid: cert.validity().is_valid(),
        subject: cert.subject().to_string(),
        issuer: cert.issuer().to_string(),
        san,
        not_before,
        not_after,
        days_remaining,
        chain_length: certs.len(),
        latency_ms: start.elapsed().as_millis(),
    }))
}

pub async fn inspect_http(
    Query(q): Query<UrlQuery>,
) -> Result<Json<HttpInspectResponse>, (StatusCode, Json<ApiError>)> {
    let total_start = Instant::now();
    let raw = q.url.trim();
    let normalized = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };

    let mut current_url = Url::parse(&normalized).map_err(|e| bad_req(format!("Invalid URL: {e}")))?;
    if !matches!(current_url.scheme(), "http" | "https") {
        return Err(bad_req("Only http and https URLs are allowed".to_string()));
    }

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(8))
        .user_agent("idebox-api-inspector/0.1")
        .build()
        .map_err(|e| bad_gateway(format!("HTTP client error: {e}")))?;

    let mut hops = Vec::new();
    let mut final_headers = BTreeMap::new();
    let mut final_status = 0u16;

    for _ in 0..6 {
        let host = current_url
            .host_str()
            .ok_or_else(|| bad_req("URL missing host".to_string()))?;
        let port = current_url.port_or_known_default().unwrap_or(443);
        let _ = resolve_public_ips(host, port).await.map_err(bad_req)?;

        let hop_start = Instant::now();
        let resp = client
            .get(current_url.as_str())
            .send()
            .await
            .map_err(|e| bad_gateway(format!("HTTP request failed: {e}")))?;

        let status = resp.status().as_u16();
        let location = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        hops.push(RedirectHop {
            url: current_url.to_string(),
            status,
            location: location.clone(),
            latency_ms: hop_start.elapsed().as_millis(),
        });

        final_status = status;
        final_headers.clear();
        for (k, v) in resp.headers() {
            if let Ok(val) = v.to_str() {
                final_headers.insert(k.as_str().to_lowercase(), val.to_string());
            }
        }

        if (300..400).contains(&status) {
            if let Some(loc) = location {
                current_url = current_url
                    .join(&loc)
                    .map_err(|e| bad_gateway(format!("Invalid redirect location: {e}")))?;
                continue;
            }
        }
        break;
    }

    let mut security_headers = BTreeMap::new();
    for h in [
        "strict-transport-security",
        "content-security-policy",
        "x-content-type-options",
        "x-frame-options",
        "referrer-policy",
        "permissions-policy",
    ] {
        security_headers.insert(h.to_string(), final_headers.contains_key(h));
    }

    Ok(Json(HttpInspectResponse {
        requested_url: normalized,
        final_url: current_url.to_string(),
        status: final_status,
        hops,
        headers: final_headers,
        security_headers,
        total_latency_ms: total_start.elapsed().as_millis(),
    }))
}

fn bad_req(msg: String) -> (StatusCode, Json<ApiError>) {
    (StatusCode::BAD_REQUEST, Json(ApiError { error: msg }))
}

fn bad_gateway(msg: String) -> (StatusCode, Json<ApiError>) {
    (StatusCode::BAD_GATEWAY, Json(ApiError { error: msg }))
}
