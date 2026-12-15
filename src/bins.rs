use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    Json,
};
use chrono::Utc;
use rand::{distributions::Alphanumeric, Rng};
use serde::Serialize;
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

#[derive(Serialize)]
pub struct ListBinRequestsResponse {
    pub bin_id: String,
    pub count: usize,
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
    let now = Utc::now().to_rfc3339();
    {
        let conn = state.db.lock().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        conn.execute(
            "INSERT INTO webhook_bins (id, created_at) VALUES (?1, ?2)",
            rusqlite::params![id, now],
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    let base = &state.public_base_url;
    Ok((
        StatusCode::CREATED,
        Json(CreateBinResponse {
            hook_url: format!("{base}/v1/hook/{id}"),
            inspect_url: format!("{base}/v1/bins/{id}/requests"),
            id,
            created_at: now,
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
    capture_inner(state, bin_id, "/".to_string(), method, uri, headers, body)
}

pub async fn capture_hook_subpath(
    State(state): State<AppState>,
    Path((bin_id, subpath)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<WebhookCaptureResponse>, StatusCode> {
    capture_inner(state, bin_id, format!("/{subpath}"), method, uri, headers, body)
}

fn capture_inner(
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

    let now = Utc::now().to_rfc3339();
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
        .cloned()
        .unwrap_or_else(|| "unknown".to_string());
    let headers_json = serde_json::to_string(&hdr_map).unwrap_or_else(|_| "{}".to_string());

    let truncated = if body.len() > MAX_BODY_BYTES {
        &body[..MAX_BODY_BYTES]
    } else {
        &body[..]
    };
    let body_str = String::from_utf8_lossy(truncated).to_string();

    {
        let conn = state.db.lock().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        // Auto-create bin if it does not exist yet
        conn.execute(
            "INSERT OR IGNORE INTO webhook_bins (id, created_at) VALUES (?1, ?2)",
            rusqlite::params![bin_id, now],
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

        conn.execute(
            "INSERT INTO webhook_requests (id, bin_id, method, path, query, headers_json, body, remote_ip, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                req_id,
                bin_id,
                method.as_str(),
                path,
                query,
                headers_json,
                body_str,
                remote_ip,
                now
            ],
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

        // Keep only the latest MAX_REQUESTS_PER_BIN requests per bin
        conn.execute(
            "DELETE FROM webhook_requests WHERE bin_id = ?1 AND id NOT IN (
                SELECT id FROM webhook_requests WHERE bin_id = ?1 ORDER BY created_at DESC LIMIT ?2
             )",
            rusqlite::params![bin_id, MAX_REQUESTS_PER_BIN],
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }

    Ok(Json(WebhookCaptureResponse {
        ok: true,
        bin_id,
        request_id: req_id,
        captured_at: now,
    }))
}

pub async fn list_bin_requests(
    State(state): State<AppState>,
    Path(bin_id): Path<String>,
) -> Result<Json<ListBinRequestsResponse>, StatusCode> {
    let conn = state.db.lock().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, method, path, query, headers_json, body, remote_ip, created_at
             FROM webhook_requests WHERE bin_id = ?1 ORDER BY created_at DESC LIMIT 100",
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let rows = stmt
        .query_map(rusqlite::params![bin_id], |row| {
            let headers_str: String = row.get(4)?;
            let headers: BTreeMap<String, String> =
                serde_json::from_str(&headers_str).unwrap_or_default();
            Ok(CapturedRequest {
                id: row.get(0)?,
                method: row.get(1)?,
                path: row.get(2)?,
                query: row.get(3)?,
                headers,
                body: row.get(5)?,
                remote_ip: row.get(6)?,
                created_at: row.get(7)?,
            })
        })
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let mut requests = Vec::new();
    for r in rows.flatten() {
        requests.push(r);
    }

    Ok(Json(ListBinRequestsResponse {
        bin_id,
        count: requests.len(),
        requests,
    }))
}

pub async fn clear_bin_requests(
    State(state): State<AppState>,
    Path(bin_id): Path<String>,
) -> Result<StatusCode, StatusCode> {
    let conn = state.db.lock().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    conn.execute(
        "DELETE FROM webhook_requests WHERE bin_id = ?1",
        rusqlite::params![bin_id],
    )
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(StatusCode::NO_CONTENT)
}
