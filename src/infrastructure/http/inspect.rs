use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::Arc,
    time::Instant,
};
use chrono::{DateTime, Utc};
use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::ServerName;
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::TlsConnector;
use url::Url;
use x509_parser::prelude::*;

use crate::{
    constant::inspect::{
        CONNECT_TIMEOUT, DEFAULT_HTTPS_PORT, DNS_INSPECT_PORT, HTTP_TIMEOUT, INSPECT_USER_AGENT,
        MAX_REDIRECT_HOPS, SECURITY_HEADERS, TLS_HANDSHAKE_TIMEOUT,
    },
    helper::ssrf::resolve_public_ips,
    model::inspect::RedirectHop,
};

pub enum InspectFailure {
    BadRequest(String),
    BadGateway(String),
}

pub struct DnsRecordSet {
    pub a_records: Vec<String>,
    pub aaaa_records: Vec<String>,
}

pub struct CertificateInfo {
    pub valid: bool,
    pub subject: String,
    pub issuer: String,
    pub san: Vec<String>,
    pub not_before: String,
    pub not_after: String,
    pub days_remaining: i64,
    pub chain_length: usize,
}

pub struct HttpTrace {
    pub final_url: String,
    pub status: u16,
    pub hops: Vec<RedirectHop>,
    pub headers: BTreeMap<String, String>,
}

pub async fn lookup_dns(clean_host: &str) -> Result<DnsRecordSet, InspectFailure> {
    let ips = resolve_public_ips(clean_host, DNS_INSPECT_PORT)
        .await
        .map_err(InspectFailure::BadRequest)?;

    let mut a_records = Vec::new();
    let mut aaaa_records = Vec::new();
    for ip in ips {
        match ip {
            std::net::IpAddr::V4(v4) => a_records.push(v4.to_string()),
            std::net::IpAddr::V6(v6) => aaaa_records.push(v6.to_string()),
        }
    }

    Ok(DnsRecordSet {
        a_records,
        aaaa_records,
    })
}

pub async fn fetch_certificate(
    clean_host: &str,
    port: u16,
) -> Result<CertificateInfo, InspectFailure> {
    let ips = resolve_public_ips(clean_host, port)
        .await
        .map_err(InspectFailure::BadRequest)?;

    let addr = SocketAddr::new(ips[0], port);
    let tcp = timeout(CONNECT_TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|_| InspectFailure::BadGateway("TCP connection timed out".to_string()))?
        .map_err(|e| InspectFailure::BadGateway(format!("TCP connect failed: {e}")))?;

    let mut root_store = RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    let config = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| InspectFailure::BadGateway(format!("TLS config error: {e}")))?
    .with_root_certificates(root_store)
    .with_no_client_auth();

    let connector = TlsConnector::from(Arc::new(config));
    let server_name = ServerName::try_from(clean_host.to_string())
        .map_err(|_| InspectFailure::BadRequest("Invalid TLS server name".to_string()))?;

    let tls = timeout(
        TLS_HANDSHAKE_TIMEOUT,
        connector.connect(server_name, tcp),
    )
    .await
    .map_err(|_| InspectFailure::BadGateway("TLS handshake timed out".to_string()))?
    .map_err(|e| InspectFailure::BadGateway(format!("TLS handshake/verification failed: {e}")))?;

    let (_, session) = tls.get_ref();
    let certs = session.peer_certificates().ok_or_else(|| {
        InspectFailure::BadGateway("No peer certificates presented".to_string())
    })?;

    let leaf_der = certs
        .first()
        .ok_or_else(|| InspectFailure::BadGateway("Empty certificate chain".to_string()))?;

    let (_, cert) = X509Certificate::from_der(leaf_der.as_ref())
        .map_err(|e| InspectFailure::BadGateway(format!("Failed to parse X.509 certificate: {e}")))?;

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

    Ok(CertificateInfo {
        valid: cert.validity().is_valid(),
        subject: cert.subject().to_string(),
        issuer: cert.issuer().to_string(),
        san,
        not_before,
        not_after,
        days_remaining,
        chain_length: certs.len(),
    })
}

pub async fn fetch_http_trace(mut current_url: Url) -> Result<HttpTrace, InspectFailure> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(HTTP_TIMEOUT)
        .user_agent(INSPECT_USER_AGENT)
        .build()
        .map_err(|e| InspectFailure::BadGateway(format!("HTTP client error: {e}")))?;

    let mut hops = Vec::new();
    let mut final_headers = BTreeMap::new();
    let mut final_status = 0u16;

    for _ in 0..MAX_REDIRECT_HOPS {
        let host = current_url
            .host_str()
            .ok_or_else(|| InspectFailure::BadRequest("URL missing host".to_string()))?;
        let port = current_url.port_or_known_default().unwrap_or(DEFAULT_HTTPS_PORT);
        resolve_public_ips(host, port)
            .await
            .map_err(InspectFailure::BadRequest)?;

        let hop_start = Instant::now();
        let resp = client
            .get(current_url.as_str())
            .send()
            .await
            .map_err(|e| InspectFailure::BadGateway(format!("HTTP request failed: {e}")))?;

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
                current_url = current_url.join(&loc).map_err(|e| {
                    InspectFailure::BadGateway(format!("Invalid redirect location: {e}"))
                })?;
                continue;
            }
        }
        break;
    }

    Ok(HttpTrace {
        final_url: current_url.to_string(),
        status: final_status,
        hops,
        headers: final_headers,
    })
}

pub fn security_header_presence(
    headers: &BTreeMap<String, String>,
) -> BTreeMap<String, bool> {
    let mut security_headers = BTreeMap::new();
    for h in SECURITY_HEADERS {
        security_headers.insert(h.to_string(), headers.contains_key(*h));
    }
    security_headers
}
