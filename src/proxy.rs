use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use reqwest::header::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use url::Url;

use crate::{ssrf::resolve_public_ips, AppState};

pub type ProxyRateLimiter = Arc<Mutex<HashMap<String, Vec<Instant>>>>;

const RATE_LIMIT_MAX_REQUESTS: usize = 30;
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_REDIRECTS: usize = 6;
const MAX_REQUEST_BODY_BYTES: usize = 10 * 1024 * 1024; // 10 MB
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024; // 2 MB

const BLOCKED_REQ_HEADERS: &[&str] = &[
    "host",
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailers",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "x-forwarded-for",
    "x-real-ip",
    "cf-connecting-ip",
];

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
pub struct ProxyRequest {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub body_base64: Option<String>,
    #[serde(default = "default_true")]
    pub follow_redirects: bool,
}

#[derive(Serialize)]
pub struct ProxyResponse {
    pub status: u16,
    pub status_text: String,
    pub final_url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub size_bytes: usize,
    pub truncated: bool,
    pub duration_ms: u128,
    pub redirects: usize,
}

#[derive(Serialize)]
pub struct ProxyError {
    pub error: String,
}

pub(crate) fn extract_client_ip(headers: &HeaderMap) -> String {
    headers
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(',').next())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

pub(crate) async fn check_rate_limit(limiter: &ProxyRateLimiter, ip: &str) -> Result<(), (StatusCode, Json<ProxyError>)> {
    let mut map = limiter.lock().await;
    let now = Instant::now();

    // Prune stale entries occasionally to bound memory
    if map.len() > 1000 {
        map.retain(|_, times| {
            times.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
            !times.is_empty()
        });
    }

    let entry = map.entry(ip.to_string()).or_default();
    entry.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);

    if entry.len() >= RATE_LIMIT_MAX_REQUESTS {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            Json(ProxyError {
                error: format!(
                    "Rate limit exceeded: max {RATE_LIMIT_MAX_REQUESTS} proxy requests per {}s.",
                    RATE_LIMIT_WINDOW.as_secs()
                ),
            }),
        ));
    }

    entry.push(now);
    Ok(())
}

fn parse_method(raw: &str) -> Result<reqwest::Method, (StatusCode, Json<ProxyError>)> {
    match raw.trim().to_uppercase().as_str() {
        "GET" => Ok(reqwest::Method::GET),
        "POST" => Ok(reqwest::Method::POST),
        "PUT" => Ok(reqwest::Method::PUT),
        "PATCH" => Ok(reqwest::Method::PATCH),
        "DELETE" => Ok(reqwest::Method::DELETE),
        "HEAD" => Ok(reqwest::Method::HEAD),
        "OPTIONS" => Ok(reqwest::Method::OPTIONS),
        other => Err(bad_req(format!("Unsupported HTTP method: {other}"))),
    }
}

fn bad_req(msg: String) -> (StatusCode, Json<ProxyError>) {
    (StatusCode::BAD_REQUEST, Json(ProxyError { error: msg }))
}

fn bad_gateway(msg: String) -> (StatusCode, Json<ProxyError>) {
    (StatusCode::BAD_GATEWAY, Json(ProxyError { error: msg }))
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();

    if cleaned.is_empty() {
        return Ok(Vec::new());
    }
    if cleaned.len() % 4 != 0 {
        return Err("Invalid base64 length".to_string());
    }

    let estimated = (cleaned.len() / 4) * 3;
    if estimated > MAX_REQUEST_BODY_BYTES + 3 {
        return Err(format!(
            "Request body too large (max {} MB)",
            MAX_REQUEST_BODY_BYTES / (1024 * 1024)
        ));
    }

    let mut out = Vec::with_capacity(estimated);
    for (chunk_idx, chunk) in cleaned.chunks_exact(4).enumerate() {
        let is_last = (chunk_idx + 1) * 4 == cleaned.len();
        let a = val(chunk[0]).ok_or_else(|| "Invalid base64 character".to_string())?;
        let b = val(chunk[1]).ok_or_else(|| "Invalid base64 character".to_string())?;

        if chunk[2] == b'=' {
            if !is_last || chunk[3] != b'=' {
                return Err("Invalid base64 padding".to_string());
            }
            out.push((a << 2) | (b >> 4));
        } else if chunk[3] == b'=' {
            if !is_last {
                return Err("Invalid base64 padding".to_string());
            }
            let c = val(chunk[2]).ok_or_else(|| "Invalid base64 character".to_string())?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        } else {
            let c = val(chunk[2]).ok_or_else(|| "Invalid base64 character".to_string())?;
            let d = val(chunk[3]).ok_or_else(|| "Invalid base64 character".to_string())?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            out.push((c << 6) | d);
        }
    }

    if out.len() > MAX_REQUEST_BODY_BYTES {
        return Err(format!(
            "Request body too large (max {} MB)",
            MAX_REQUEST_BODY_BYTES / (1024 * 1024)
        ));
    }

    Ok(out)
}

pub async fn proxy_http(
    State(state): State<AppState>,
    req_headers: HeaderMap,
    Json(payload): Json<ProxyRequest>,
) -> Result<Json<ProxyResponse>, (StatusCode, Json<ProxyError>)> {
    let client_ip = extract_client_ip(&req_headers);
    check_rate_limit(&state.proxy_rate_limiter, &client_ip).await?;

    let mut current_method = parse_method(&payload.method)?;
    let raw_url = payload.url.trim();
    if raw_url.is_empty() {
        return Err(bad_req("URL is required".to_string()));
    }

    let mut current_url =
        Url::parse(raw_url).map_err(|e| bad_req(format!("Invalid URL: {e}")))?;
    if !matches!(current_url.scheme(), "http" | "https") {
        return Err(bad_req("Only http and https URLs are allowed".to_string()));
    }

    // Build sanitized custom headers
    let mut custom_headers: Vec<(HeaderName, HeaderValue)> = Vec::new();
    let mut has_user_agent = false;
    for (k, v) in &payload.headers {
        let key_trimmed = k.trim();
        if key_trimmed.is_empty() {
            continue;
        }
        let lower = key_trimmed.to_ascii_lowercase();
        if BLOCKED_REQ_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if lower == "user-agent" {
            has_user_agent = true;
        }
        let name = HeaderName::from_bytes(key_trimmed.as_bytes())
            .map_err(|e| bad_req(format!("Invalid header name '{key_trimmed}': {e}")))?;
        let val = HeaderValue::from_str(v.trim())
            .map_err(|e| bad_req(format!("Invalid header value for '{key_trimmed}': {e}")))?;
        custom_headers.push((name, val));
    }

    let initial_origin = current_url.origin();
    let mut current_body: Option<Vec<u8>> = if let Some(ref b64) = payload.body_base64 {
        if b64.trim().is_empty() {
            None
        } else {
            let bytes = decode_base64(b64).map_err(bad_req)?;
            if bytes.is_empty() {
                None
            } else {
                Some(bytes)
            }
        }
    } else if let Some(ref b) = payload.body {
        if b.len() > MAX_REQUEST_BODY_BYTES {
            return Err(bad_req(format!(
                "Request body too large (max {} MB)",
                MAX_REQUEST_BODY_BYTES / (1024 * 1024)
            )));
        }
        if b.is_empty() {
            None
        } else {
            Some(b.as_bytes().to_vec())
        }
    } else {
        None
    };
    let start = Instant::now();
    let max_hops = if payload.follow_redirects {
        MAX_REDIRECTS
    } else {
        0
    };

    let mut redirects = 0usize;

    loop {
        let host = current_url
            .host_str()
            .ok_or_else(|| bad_req("URL missing host".to_string()))?
            .to_string();
        let port = current_url.port_or_known_default().unwrap_or(443);

        // SSRF check + DNS pin to prevent DNS rebinding
        let ips = resolve_public_ips(&host, port).await.map_err(bad_req)?;
        let pinned_addr = SocketAddr::new(ips[0], port);

        let mut client_builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .resolve(&host, pinned_addr);

        if !has_user_agent {
            client_builder = client_builder.user_agent("idebox-http-client/1.0");
        }

        let client = client_builder
            .build()
            .map_err(|e| bad_gateway(format!("HTTP client error: {e}")))?;

        let mut req_builder = client.request(current_method.clone(), current_url.as_str());

        let same_origin = current_url.origin() == initial_origin;
        for (name, val) in &custom_headers {
            // Strip sensitive auth/cookie headers if redirected cross-origin
            if !same_origin {
                let n = name.as_str();
                if n.eq_ignore_ascii_case("authorization")
                    || n.eq_ignore_ascii_case("cookie")
                    || n.eq_ignore_ascii_case("x-api-key")
                {
                    continue;
                }
            }
            req_builder = req_builder.header(name, val);
        }

        if !matches!(current_method, reqwest::Method::GET | reqwest::Method::HEAD) {
            if let Some(ref b) = current_body {
                if !b.is_empty() {
                    req_builder = req_builder.body(b.clone());
                }
            }
        }

        let mut resp = req_builder
            .send()
            .await
            .map_err(|e| bad_gateway(format!("Upstream request failed: {e}")))?;

        let status = resp.status();
        let status_code = status.as_u16();

        if payload.follow_redirects
            && redirects < max_hops
            && matches!(status_code, 301 | 302 | 303 | 307 | 308)
        {
            if let Some(loc) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
            {
                let next_url = current_url
                    .join(loc)
                    .map_err(|e| bad_gateway(format!("Invalid redirect location: {e}")))?;
                if !matches!(next_url.scheme(), "http" | "https") {
                    return Err(bad_gateway("Redirected to unsupported URL scheme".to_string()));
                }
                if status_code == 303
                    || ((status_code == 301 || status_code == 302)
                        && current_method == reqwest::Method::POST)
                {
                    current_method = reqwest::Method::GET;
                    current_body = None;
                }
                current_url = next_url;
                redirects += 1;
                continue;
            }
        }

        let mut res_headers = Vec::new();
        for (k, v) in resp.headers() {
            if let Ok(val) = v.to_str() {
                res_headers.push((k.as_str().to_string(), val.to_string()));
            }
        }

        // Stream response body with size cap
        let mut buf: Vec<u8> = Vec::new();
        let mut truncated = false;
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| bad_gateway(format!("Failed reading response body: {e}")))?
        {
            if buf.len() + chunk.len() > MAX_RESPONSE_BYTES {
                let remaining = MAX_RESPONSE_BYTES.saturating_sub(buf.len());
                buf.extend_from_slice(&chunk[..remaining]);
                truncated = true;
                break;
            }
            buf.extend_from_slice(&chunk);
        }

        let size_bytes = buf.len();
        let body = String::from_utf8_lossy(&buf).into_owned();

        return Ok(Json(ProxyResponse {
            status: status_code,
            status_text: status.canonical_reason().unwrap_or("").to_string(),
            final_url: current_url.to_string(),
            headers: res_headers,
            body,
            size_bytes,
            truncated,
            duration_ms: start.elapsed().as_millis(),
            redirects,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::decode_base64;

    #[test]
    fn decodes_standard_and_binary_base64() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("SGVsbG8=").unwrap(), b"Hello");
        assert_eq!(decode_base64("SGVsbG8gV29ybGQh").unwrap(), b"Hello World!");
        assert_eq!(decode_base64("AAEC/f7/").unwrap(), vec![0, 1, 2, 253, 254, 255]);
        assert!(decode_base64("not!valid").is_err());
        assert!(decode_base64("abc").is_err());
    }
}
