use axum::{
    body::Body,
    http::{header, StatusCode},
    response::Response,
};
use chrono::Utc;
use hmac::{Hmac, Mac};
use reqwest::Method;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncReadExt;

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct MinioConfig {
    pub endpoint: String,
    pub access_key: String,
    pub secret_key: String,
    pub bucket: String,
    pub region: String,
    pub inbox_prefix: String,
    pub max_upload_bytes: usize,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

async fn sha256_file(path: &Path) -> Result<String, std::io::Error> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn uri_encode(input: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved || (!encode_slash && b == b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn endpoint_parts(cfg: &MinioConfig) -> Result<(String, String), String> {
    let url = url::Url::parse(&cfg.endpoint).map_err(|e| format!("MINIO_ENDPOINT tidak valid: {e}"))?;
    let host = url
        .host_str()
        .ok_or_else(|| "MINIO_ENDPOINT tidak memiliki host".to_string())?;
    let host = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    };
    let base_path = url.path().trim_end_matches('/').to_string();
    let scheme = url.scheme();
    let prefixed_host = if base_path.is_empty() {
        host.clone()
    } else {
        format!("{host}{base_path}")
    };
    Ok((format!("{scheme}://{prefixed_host}"), host))
}

fn object_path(cfg: &MinioConfig, key: Option<&str>) -> String {
    let bucket = uri_encode(&cfg.bucket, true);
    match key {
        Some(k) => format!("/{}/{}", bucket, uri_encode(k, false)),
        None => format!("/{bucket}"),
    }
}

async fn send_signed(
    cfg: &MinioConfig,
    method: Method,
    key: Option<&str>,
    body: Option<reqwest::Body>,
    content_length: Option<u64>,
    payload_hash: &str,
    content_type: Option<&str>,
) -> Result<reqwest::Response, String> {
    let (scheme_host, host) = endpoint_parts(cfg)?;
    let path = object_path(cfg, key);
    let now = Utc::now();
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date = now.format("%Y%m%d").to_string();
    let canonical_headers = format!(
        "host:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n"
    );
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_request = format!(
        "{}\n{}\n\n{}\n{}\n{}",
        method.as_str(),
        path,
        canonical_headers,
        signed_headers,
        payload_hash
    );
    let scope = format!("{date}/{}/s3/aws4_request", cfg.region);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let k_secret = format!("AWS4{}", cfg.secret_key);
    let k_date = hmac_sha256(k_secret.as_bytes(), date.as_bytes());
    let k_region = hmac_sha256(&k_date, cfg.region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes()));
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
        cfg.access_key
    );

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| format!("MinIO HTTP client error: {e}"))?;
    let url = format!("{scheme_host}{path}");
    let mut req = client
        .request(method, &url)
        .header(header::HOST, &host)
        .header("x-amz-date", &amz_date)
        .header("x-amz-content-sha256", payload_hash)
        .header(header::AUTHORIZATION, authorization);
    if let Some(ct) = content_type {
        req = req.header(header::CONTENT_TYPE, ct);
    }
    if let Some(len) = content_length {
        req = req.header(header::CONTENT_LENGTH, len);
    }
    if let Some(body) = body {
        req = req.body(body);
    }
    req.send()
        .await
        .map_err(|e| format!("Gagal menghubungi MinIO: {e}"))
}

pub async fn ensure_bucket(cfg: &MinioConfig) -> Result<(), String> {
    let resp = send_signed(
        cfg,
        Method::PUT,
        None,
        None,
        None,
        &sha256_hex(b""),
        None,
    )
    .await?;
    if resp.status().is_success() || resp.status().as_u16() == 409 {
        return Ok(());
    }
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    Err(format!(
        "MinIO bucket '{}' error ({status}): {body}",
        cfg.bucket
    ))
}

pub async fn put_object(
    cfg: &MinioConfig,
    key: &str,
    mime: &str,
    bytes: Vec<u8>,
) -> Result<(), (StatusCode, String)> {
    let payload_hash = sha256_hex(&bytes);
    let len = bytes.len() as u64;
    let resp = send_signed(
        cfg,
        Method::PUT,
        Some(key),
        Some(bytes.into()),
        Some(len),
        &payload_hash,
        Some(mime),
    )
    .await
    .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
    check_put_response(resp).await
}

pub async fn put_file(
    cfg: &MinioConfig,
    key: &str,
    mime: &str,
    path: &Path,
    size: u64,
) -> Result<(), (StatusCode, String)> {
    let payload_hash = sha256_file(path)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Gagal membaca file sementara upload: {e}")))?;
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Gagal membuka file sementara upload: {e}")))?;
    let resp = send_signed(
        cfg,
        Method::PUT,
        Some(key),
        Some(reqwest::Body::from(file)),
        Some(size),
        &payload_hash,
        Some(mime),
    )
    .await
    .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
    check_put_response(resp).await
}

async fn check_put_response(resp: reqwest::Response) -> Result<(), (StatusCode, String)> {
    if resp.status().is_success() {
        return Ok(());
    }
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    tracing::error!("minio put error ({status}): {body}");
    Err((
        StatusCode::BAD_GATEWAY,
        "MinIO menolak upload file.".to_string(),
    ))
}

pub async fn stream_object_response(
    cfg: &MinioConfig,
    key: &str,
    cache_control: &'static str,
) -> Result<Response, StatusCode> {
    let resp = send_signed(
        cfg,
        Method::GET,
        Some(key),
        None,
        None,
        &sha256_hex(b""),
        None,
    )
    .await
    .map_err(|e| {
        tracing::error!("minio get failed for {key}: {e}");
        StatusCode::BAD_GATEWAY
    })?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(StatusCode::NOT_FOUND);
    }
    if !resp.status().is_success() {
        tracing::error!("minio get error for {key}: {}", resp.status());
        return Err(StatusCode::BAD_GATEWAY);
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();
    let content_length = resp.headers().get(reqwest::header::CONTENT_LENGTH).cloned();

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'; sandbox",
        );
    if let Some(cl) = content_length {
        builder = builder.header(header::CONTENT_LENGTH, cl);
    }
    builder
        .body(Body::from_stream(resp.bytes_stream()))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

pub async fn get_object_bytes(cfg: &MinioConfig, key: &str) -> Result<Vec<u8>, StatusCode> {
    let resp = send_signed(
        cfg,
        Method::GET,
        Some(key),
        None,
        None,
        &sha256_hex(b""),
        None,
    )
    .await
    .map_err(|e| {
        tracing::error!("minio download failed for {key}: {e}");
        StatusCode::BAD_GATEWAY
    })?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(StatusCode::NOT_FOUND);
    }
    if !resp.status().is_success() {
        tracing::error!("minio download error for {key}: {}", resp.status());
        return Err(StatusCode::BAD_GATEWAY);
    }
    resp.bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|_| StatusCode::BAD_GATEWAY)
}

pub async fn delete_object(cfg: &MinioConfig, key: &str) -> Result<(), String> {
    let resp = send_signed(
        cfg,
        Method::DELETE,
        Some(key),
        None,
        None,
        &sha256_hex(b""),
        None,
    )
    .await?;
    if resp.status().is_success() || resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(());
    }
    Err(format!("MinIO delete error: {}", resp.status()))
}
