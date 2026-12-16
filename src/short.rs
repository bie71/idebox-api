use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Redirect,
    Json,
};
use chrono::{DateTime, Utc};
use rand::{distributions::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};
use sqlx::Row;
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
        return Err(err(
            StatusCode::BAD_REQUEST,
            "URL must start with http:// or https://",
        ));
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

    let now = Utc::now();
    sqlx::query(
        "INSERT INTO short_links (code, target_url, clicks, created_at) VALUES ($1, $2, 0, $3)",
    )
    .bind(&code)
    .bind(parsed.as_str())
    .bind(now)
    .execute(&state.db)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(db_err) = &e {
            if db_err.code().as_deref() == Some("23505") {
                return err(StatusCode::CONFLICT, "Short code already exists");
            }
        }
        err(StatusCode::INTERNAL_SERVER_ERROR, "Failed to save short link")
    })?;

    Ok((
        StatusCode::CREATED,
        Json(ShortLinkResponse {
            short_url: format!("{}/s/{code}", state.public_base_url),
            code,
            target_url: parsed.to_string(),
            created_at: now.to_rfc3339(),
        }),
    ))
}

pub async fn redirect_short(
    State(state): State<AppState>,
    Path(code): Path<String>,
) -> Result<Redirect, StatusCode> {
    let now = Utc::now();
    let row = sqlx::query(
        "UPDATE short_links
         SET clicks = clicks + 1, last_clicked_at = $2
         WHERE code = $1
         RETURNING target_url",
    )
    .bind(&code)
    .bind(now)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(row) = row else {
        return Err(StatusCode::NOT_FOUND);
    };

    let target: String = row
        .try_get("target_url")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Redirect::temporary(&target))
}

pub async fn short_stats(
    State(state): State<AppState>,
    Path(code): Path<String>,
) -> Result<Json<ShortStatsResponse>, StatusCode> {
    let row = sqlx::query(
        "SELECT code, target_url, clicks, created_at, last_clicked_at
         FROM short_links
         WHERE code = $1",
    )
    .bind(&code)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(row) = row else {
        return Err(StatusCode::NOT_FOUND);
    };

    let created_at: DateTime<Utc> = row
        .try_get("created_at")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let last_clicked_at: Option<DateTime<Utc>> = row
        .try_get("last_clicked_at")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(ShortStatsResponse {
        code: row.try_get("code").unwrap_or_default(),
        target_url: row.try_get("target_url").unwrap_or_default(),
        clicks: row.try_get("clicks").unwrap_or(0),
        created_at: created_at.to_rfc3339(),
        last_clicked_at: last_clicked_at.map(|dt| dt.to_rfc3339()),
    }))
}

fn err(status: StatusCode, msg: &str) -> (StatusCode, Json<ShortError>) {
    (
        status,
        Json(ShortError {
            error: msg.to_string(),
        }),
    )
}
