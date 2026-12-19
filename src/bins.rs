use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    Json,
};
use chrono::{DateTime, Utc};
use rand::{distributions::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::collections::BTreeMap;

use crate::AppState;

const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_REQUESTS_PER_BIN: i64 = 100;

#[derive(Serialize)]
pub struct CreateBinResponse {
    pub id: String,
    pub hook_url: String,
    pub inspect_url: String,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct WebhookCaptureResponse {
    pub ok: bool,
    pub bin_id: String,
    pub request_id: String,
    pub captured_at: String,
}

#[derive(Serialize)]
pub struct CapturedRequest {
    pub id: String,
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    pub remote_ip: String,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct ListBinRequestsQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct ListBinRequestsResponse {
    pub bin_id: String,
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub requests: Vec<CapturedRequest>,
}

fn gen_id(len: usize) -> String {
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(len)
        .map(char::from)
        .collect::<String>()
        .to_lowercase()
}

pub async fn create_bin(
    State(state): State<AppState>,
) -> Result<(StatusCode, Json<CreateBinResponse>), StatusCode> {
    let id = gen_id(10);
    let now = Utc::now();

    sqlx::query("INSERT INTO webhook_bins (id, created_at) VALUES ($1, $2)")
        .bind(&id)
        .bind(now)
        .execute(&state.db)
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

pub async fn capture_hook_root(
    State(state): State<AppState>,
    Path(bin_id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<WebhookCaptureResponse>, StatusCode> {
    capture_inner(state, bin_id, "/".to_string(), method, uri, headers, body).await
}

pub async fn capture_hook_subpath(
    State(state): State<AppState>,
    Path((bin_id, subpath)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<WebhookCaptureResponse>, StatusCode> {
    capture_inner(state, bin_id, format!("/{subpath}"), method, uri, headers, body).await
}

async fn capture_inner(
    state: AppState,
    bin_id: String,
    path: String,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<WebhookCaptureResponse>, StatusCode> {
    if !bin_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || bin_id.len() > 32
    {
        return Err(StatusCode::BAD_REQUEST);
    }

    let now = Utc::now();
    let req_id = gen_id(12);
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

    // Auto-create bin if it does not exist yet
    sqlx::query("INSERT INTO webhook_bins (id, created_at) VALUES ($1, $2) ON CONFLICT (id) DO NOTHING")
        .bind(&bin_id)
        .bind(now)
        .execute(&state.db)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    sqlx::query(
        "INSERT INTO webhook_requests (id, bin_id, method, path, query, headers_json, body, remote_ip, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(&req_id)
    .bind(&bin_id)
    .bind(method.as_str())
    .bind(&path)
    .bind(&query)
    .bind(&headers_json)
    .bind(&body_str)
    .bind(&remote_ip)
    .bind(now)
    .execute(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    // Keep only the latest MAX_REQUESTS_PER_BIN requests per bin
    sqlx::query(
        "DELETE FROM webhook_requests
         WHERE bin_id = $1
           AND id NOT IN (
             SELECT id FROM webhook_requests
             WHERE bin_id = $1
             ORDER BY created_at DESC
             LIMIT $2
           )",
    )
    .bind(&bin_id)
    .bind(MAX_REQUESTS_PER_BIN)
    .execute(&state.db)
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
    State(state): State<AppState>,
    Path(bin_id): Path<String>,
    Query(query): Query<ListBinRequestsQuery>,
) -> Result<Json<ListBinRequestsResponse>, StatusCode> {
    let limit = crate::pagination::clamp_limit(query.limit, 100, 200);
    let cursor = crate::pagination::decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor.as_ref().map(|(_, id)| id.clone());

    let rows = sqlx::query(
        "SELECT id, method, path, query, headers_json, body, remote_ip, created_at
         FROM webhook_requests
         WHERE bin_id = $1
           AND ($2::bigint IS NULL OR (created_at, id) < (to_timestamp($2::double precision / 1000000.0), $3::text))
         ORDER BY created_at DESC, id DESC
         LIMIT $4",
    )
    .bind(&bin_id)
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut last_cursor: Option<String> = None;
    let mut requests = Vec::with_capacity(page_rows.len());
    for row in page_rows {
        let headers_str: String = row.try_get("headers_json").unwrap_or_default();
        let headers: BTreeMap<String, String> =
            serde_json::from_str(&headers_str).unwrap_or_default();
        let created_at: DateTime<Utc> = row
            .try_get("created_at")
            .unwrap_or_else(|_| Utc::now());
        let id: String = row.try_get("id").unwrap_or_default();
        last_cursor = Some(crate::pagination::encode_ts_cursor(
            created_at.timestamp_micros(),
            &id,
        ));

        requests.push(CapturedRequest {
            id,
            method: row.try_get("method").unwrap_or_default(),
            path: row.try_get("path").unwrap_or_default(),
            query: row.try_get("query").unwrap_or_default(),
            headers,
            body: row.try_get("body").unwrap_or_default(),
            remote_ip: row.try_get("remote_ip").unwrap_or_default(),
            created_at: created_at.to_rfc3339(),
        });
    }

    let meta = crate::pagination::PageMeta::new(
        requests.len(),
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );

    Ok(Json(ListBinRequestsResponse {
        bin_id,
        meta,
        requests,
    }))
}

pub async fn clear_bin_requests(
    State(state): State<AppState>,
    Path(bin_id): Path<String>,
) -> Result<StatusCode, StatusCode> {
    sqlx::query("DELETE FROM webhook_requests WHERE bin_id = $1")
        .bind(&bin_id)
        .execute(&state.db)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(StatusCode::NO_CONTENT)
}
