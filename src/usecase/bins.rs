use axum::{
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, Uri},
    Json,
};
use chrono::Utc;
use std::collections::BTreeMap;

use crate::{
    constant::bins::{MAX_BODY_BYTES, MAX_REQUESTS_PER_BIN},
    helper::{
        pagination::{clamp_limit, decode_ts_cursor, encode_ts_cursor, PageMeta},
        random_id,
    },
    model::bins::{
        CapturedRequest, CreateBinResponse, ListBinRequestsQuery, ListBinRequestsResponse,
        WebhookCaptureResponse,
    },
    repository::bins as bins_repo,
    AppState,
};

pub async fn create_bin(
    state: &AppState,
) -> Result<(StatusCode, Json<CreateBinResponse>), StatusCode> {
    let id = random_id(10);
    let now = Utc::now();

    bins_repo::insert_bin(&state.db, &id, now)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let base = &state.public_base_url;
    Ok((
        StatusCode::CREATED,
        Json(CreateBinResponse {
            hook_url: format!("{base}/v1/hook/{id}"),
            inspect_url: format!("{base}/v1/bins/{id}/requests"),
            id,
            created_at: now.to_rfc3339(),
        }),
    ))
}

pub async fn capture_hook(
    state: &AppState,
    bin_id: String,
    path: String,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<WebhookCaptureResponse>, StatusCode> {
    if !bin_id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || bin_id.len() > 32
    {
        return Err(StatusCode::BAD_REQUEST);
    }

    let now = Utc::now();
    let req_id = random_id(12);
    let query = uri.query().unwrap_or("").to_string();

    let mut hdr_map = BTreeMap::new();
    for (k, v) in &headers {
        if let Ok(val) = v.to_str() {
            hdr_map.insert(k.as_str().to_lowercase(), val.to_string());
        }
    }
    let remote_ip = hdr_map
        .get("x-forwarded-for")
        .and_then(|v| v.split(',').next())
        .map(|s| s.trim().to_string())
        .or_else(|| hdr_map.get("x-real-ip").cloned())
        .unwrap_or_else(|| "unknown".to_string());
    let headers_json = serde_json::to_string(&hdr_map).unwrap_or_else(|_| "{}".to_string());

    let truncated = if body.len() > MAX_BODY_BYTES {
        &body[..MAX_BODY_BYTES]
    } else {
        &body[..]
    };
    let body_str = String::from_utf8_lossy(truncated).to_string();

    bins_repo::ensure_bin(&state.db, &bin_id, now)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let new_req = bins_repo::NewWebhookRequest {
        id: &req_id,
        bin_id: &bin_id,
        method: method.as_str(),
        path: &path,
        query: &query,
        headers_json: &headers_json,
        body: &body_str,
        remote_ip: &remote_ip,
        created_at: now,
    };
    bins_repo::insert_request(&state.db, &new_req)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    bins_repo::prune_bin_requests(&state.db, &bin_id, MAX_REQUESTS_PER_BIN)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(WebhookCaptureResponse {
        ok: true,
        bin_id,
        request_id: req_id,
        captured_at: now.to_rfc3339(),
    }))
}

pub async fn list_bin_requests(
    state: &AppState,
    bin_id: String,
    query: ListBinRequestsQuery,
) -> Result<Json<ListBinRequestsResponse>, StatusCode> {
    let limit = clamp_limit(query.limit, 100, 200);
    let cursor = decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor.as_ref().map(|(_, id)| id.clone());

    let rows = bins_repo::list_requests(&state.db, &bin_id, cursor_ts, cursor_id, limit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut last_cursor: Option<String> = None;
    let mut requests = Vec::with_capacity(page_rows.len());
    for row in page_rows {
        let headers: BTreeMap<String, String> =
            serde_json::from_str(&row.headers_json).unwrap_or_default();
        last_cursor = Some(encode_ts_cursor(row.created_at.timestamp_micros(), &row.id));
        requests.push(CapturedRequest {
            id: row.id,
            method: row.method,
            path: row.path,
            query: row.query,
            headers,
            body: row.body,
            remote_ip: row.remote_ip,
            created_at: row.created_at.to_rfc3339(),
        });
    }

    let meta = PageMeta::new(
        requests.len(),
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );

    Ok(Json(ListBinRequestsResponse { bin_id, meta, requests }))
}

pub async fn clear_bin_requests(state: &AppState, bin_id: &str) -> Result<StatusCode, StatusCode> {
    bins_repo::clear_requests(&state.db, bin_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(StatusCode::NO_CONTENT)
}
