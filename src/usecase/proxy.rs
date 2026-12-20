use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use std::{
    net::SocketAddr,
    time::{Instant},
};
use url::Url;

use crate::{
    constant::proxy::{MAX_REDIRECTS, MAX_REQUEST_BODY_BYTES, REDIRECT_STATUS_CODES},
    helper::{client_ip, ssrf::resolve_public_ips},
    infrastructure::http::proxy as proxy_http_client,
    model::{
        error::{bad_gateway, bad_request, ApiError},
        proxy::{ProxyRequest, ProxyResponse},
    },
    AppState,
};

pub async fn proxy_http(
    state: &AppState,
    req_headers: &HeaderMap,
    payload: ProxyRequest,
) -> Result<Json<ProxyResponse>, (StatusCode, Json<ApiError>)> {
    let client_ip = client_ip(req_headers);
    crate::infrastructure::rate_limit::check_outbound(
        &state.proxy_rate_limiter,
        &client_ip,
    )
    .await?;

    let mut current_method =
        proxy_http_client::parse_method(&payload.method).map_err(bad_request)?;
    let raw_url = payload.url.trim();
    if raw_url.is_empty() {
        return Err(bad_request("URL is required".to_string()));
    }

    let mut current_url =
        Url::parse(raw_url).map_err(|e| bad_request(format!("Invalid URL: {e}")))?;
    if !matches!(current_url.scheme(), "http" | "https") {
        return Err(bad_request("Only http and https URLs are allowed".to_string()));
    }

    let (custom_headers, has_user_agent) =
        proxy_http_client::sanitize_headers(&payload.headers).map_err(bad_request)?;

    let initial_origin = current_url.origin();
    let mut current_body: Option<Vec<u8>> = if let Some(ref b64) = payload.body_base64 {
        if b64.trim().is_empty() {
            None
        } else {
            let bytes = proxy_http_client::decode_base64(b64).map_err(bad_request)?;
            if bytes.is_empty() {
                None
            } else {
                Some(bytes)
            }
        }
    } else if let Some(ref b) = payload.body {
        if b.len() > MAX_REQUEST_BODY_BYTES {
            return Err(bad_request(format!(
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
            .ok_or_else(|| bad_request("URL missing host".to_string()))?
            .to_string();
        let port = current_url.port_or_known_default().unwrap_or(443);

        // SSRF check + DNS pin to prevent DNS rebinding
        let ips = resolve_public_ips(&host, port)
            .await
            .map_err(bad_request)?;
        let pinned_addr = SocketAddr::new(ips[0], port);

        let client = proxy_http_client::build_client(&host, pinned_addr, has_user_agent)
            .map_err(bad_gateway)?;

        let same_origin = current_url.origin() == initial_origin;
        let resp = proxy_http_client::send_upstream(
            &client,
            &current_method,
            current_url.as_str(),
            &custom_headers,
            same_origin,
            current_body.as_deref(),
        )
        .await
        .map_err(bad_gateway)?;

        let status = resp.status();
        let status_code = status.as_u16();

        if payload.follow_redirects
            && redirects < max_hops
            && REDIRECT_STATUS_CODES.contains(&status_code)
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
                    return Err(bad_gateway(
                        "Redirected to unsupported URL scheme".to_string(),
                    ));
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

        let (buf, truncated) = proxy_http_client::read_body_capped(resp)
            .await
            .map_err(bad_gateway)?;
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
