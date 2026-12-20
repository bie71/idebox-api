use axum::Json;
use std::time::Instant;
use url::Url;

use crate::{
    helper::ssrf::validate_hostname,
    infrastructure::http::inspect::{
        fetch_certificate, fetch_http_trace, lookup_dns, security_header_presence,
        InspectFailure,
    },
    model::{
        error::{bad_gateway, bad_request, ApiError},
        inspect::{
            DnsInspectResponse, HostQuery, HttpInspectResponse, SslInspectResponse, UrlQuery,
        },
    },
    AppState,
};

fn map_inspect_error(err: InspectFailure) -> (axum::http::StatusCode, Json<ApiError>) {
    match err {
        InspectFailure::BadRequest(msg) => bad_request(msg),
        InspectFailure::BadGateway(msg) => bad_gateway(msg),
    }
}

pub async fn inspect_dns(
    _state: &AppState,
    q: HostQuery,
) -> Result<Json<DnsInspectResponse>, (axum::http::StatusCode, Json<ApiError>)> {
    let start = Instant::now();
    let clean = validate_hostname(&q.host).map_err(bad_request)?;
    let records = lookup_dns(&clean)
        .await
        .map_err(map_inspect_error)?;

    Ok(Json(DnsInspectResponse {
        host: clean,
        a_records: records.a_records,
        aaaa_records: records.aaaa_records,
        latency_ms: start.elapsed().as_millis(),
    }))
}

pub async fn inspect_ssl(
    _state: &AppState,
    q: HostQuery,
) -> Result<Json<SslInspectResponse>, (axum::http::StatusCode, Json<ApiError>)> {
    let start = Instant::now();
    let clean = validate_hostname(&q.host).map_err(bad_request)?;
    let port = q.port.unwrap_or(443);
    let cert = fetch_certificate(&clean, port)
        .await
        .map_err(map_inspect_error)?;

    Ok(Json(SslInspectResponse {
        host: clean,
        port,
        valid: cert.valid,
        subject: cert.subject,
        issuer: cert.issuer,
        san: cert.san,
        not_before: cert.not_before,
        not_after: cert.not_after,
        days_remaining: cert.days_remaining,
        chain_length: cert.chain_length,
        latency_ms: start.elapsed().as_millis(),
    }))
}

pub async fn inspect_http(
    _state: &AppState,
    q: UrlQuery,
) -> Result<Json<HttpInspectResponse>, (axum::http::StatusCode, Json<ApiError>)> {
    let total_start = Instant::now();
    let raw = q.url.trim();
    let normalized = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };

    let current_url =
        Url::parse(&normalized).map_err(|e| bad_request(format!("Invalid URL: {e}")))?;
    if !matches!(current_url.scheme(), "http" | "https") {
        return Err(bad_request(
            "Only http and https URLs are allowed".to_string(),
        ));
    }

    let trace = fetch_http_trace(current_url)
        .await
        .map_err(map_inspect_error)?;
    let security_headers = security_header_presence(&trace.headers);

    Ok(Json(HttpInspectResponse {
        requested_url: normalized,
        final_url: trace.final_url,
        status: trace.status,
        hops: trace.hops,
        headers: trace.headers,
        security_headers,
        total_latency_ms: total_start.elapsed().as_millis(),
    }))
}
