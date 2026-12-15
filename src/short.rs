use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Redirect,
    Json,
};
use chrono::Utc;
use rand::{distributions::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::AppState;

#[derive(Deserialize)]
pub struct CreateShortRequest {
    pub url: String,
    pub code: Option<String>,
}

#[derive(Serialize)]
pub struct ShortLinkResponse {
    pub code: String,
    pub short_url: String,
    pub target_url: String,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct ShortStatsResponse {
    pub code: String,
    pub target_url: String,
    pub clicks: i64,
    pub created_at: String,
    pub last_clicked_at: Option<String>,
}

#[derive(Serialize)]
pub struct ShortError {
    pub error: String,
}

fn gen_code() -> String {
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(6)
        .map(char::from)
        .collect()
}

pub async fn create_short(
    State(state): State<AppState>,
    Json(payload): Json<CreateShortRequest>,
) -> Result<(StatusCode, Json<ShortLinkResponse>), (StatusCode, Json<ShortError>)> {
    let parsed = Url::parse(payload.url.trim())
        .map_err(|_| err(StatusCode::BAD_REQUEST, "Invalid target URL"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(err(StatusCode::BAD_REQUEST, "URL must start with http:// or https://"));
    }

    let code = match payload.code {
        Some(c) if !c.trim().is_empty() => {
            let trimmed = c.trim().to_string();
            if trimmed.len() < 3
                || trimmed.len() > 32
                || !trimmed
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
            {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "Custom code must be 3-32 chars (alphanumeric, -, _)",
                ));
            }
            trimmed
        }
        _ => gen_code(),
    };

    let now = Utc::now().to_rfc3339();
    {
        let conn = state
            .db
            .lock()
            .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "DB lock error"))?;
        conn.execute(
            "INSERT INTO short_links (code, target_url, clicks, created_at) VALUES (?1, ?2, 0, ?3)",
            rusqlite::params![code, parsed.as_str(), now],
        )
        .map_err(|e| {
            if e.to_string().contains("UNIQUE") {
                err(StatusCode::CONFLICT, "Short code already exists")
            } else {
                err(StatusCode::INTERNAL_SERVER_ERROR, "Failed to save short link")
            }
        })?;
    }

    Ok((
        StatusCode::CREATED,
        Json(ShortLinkResponse {
            short_url: format!("{}/s/{code}", state.public_base_url),
            code,
            target_url: parsed.to_string(),
            created_at: now,
        }),
    ))
}

pub async fn redirect_short(
    State(state): State<AppState>,
    Path(code): Path<String>,
) -> Result<Redirect, StatusCode> {
    let now = Utc::now().to_rfc3339();
    let target: String = {
        let conn = state.db.lock().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let url: String = conn
            .query_row(
                "SELECT target_url FROM short_links WHERE code = ?1",
                rusqlite::params![code],
                |row| row.get(0),
            )
            .map_err(|_| StatusCode::NOT_FOUND)?;

        let _ = conn.execute(
            "UPDATE short_links SET clicks = clicks + 1, last_clicked_at = ?2 WHERE code = ?1",
            rusqlite::params![code, now],
        );
        url
    };

    Ok(Redirect::temporary(&target))
}

pub async fn short_stats(
    State(state): State<AppState>,
    Path(code): Path<String>,
) -> Result<Json<ShortStatsResponse>, StatusCode> {
    let conn = state.db.lock().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let stats = conn
        .query_row(
            "SELECT code, target_url, clicks, created_at, last_clicked_at FROM short_links WHERE code = ?1",
            rusqlite::params![code],
            |row| {
                Ok(ShortStatsResponse {
                    code: row.get(0)?,
                    target_url: row.get(1)?,
                    clicks: row.get(2)?,
                    created_at: row.get(3)?,
                    last_clicked_at: row.get(4)?,
                })
            },
        )
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok(Json(stats))
}

fn err(status: StatusCode, msg: &str) -> (StatusCode, Json<ShortError>) {
    (
        status,
        Json(ShortError {
            error: msg.to_string(),
        }),
    )
}
