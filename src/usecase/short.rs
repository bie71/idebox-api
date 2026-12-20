use axum::{
    http::StatusCode,
    response::Redirect,
    Json,
};
use chrono::Utc;
use url::Url;

use crate::{
    constant::short::{GENERATED_CODE_LEN, MAX_CODE_LEN, MIN_CODE_LEN},
    helper::random_alphanumeric,
    model::error::{api_err, ApiError},
    model::short::{CreateShortRequest, ShortLinkResponse, ShortStatsResponse},
    repository::short as short_repo,
    AppState,
};

pub async fn create_short(
    state: &AppState,
    payload: CreateShortRequest,
) -> Result<(StatusCode, Json<ShortLinkResponse>), (StatusCode, Json<ApiError>)> {
    let parsed = Url::parse(payload.url.trim())
        .map_err(|_| api_err(StatusCode::BAD_REQUEST, "Invalid target URL"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "URL must start with http:// or https://",
        ));
    }

    let code = match payload.code {
        Some(c) if !c.trim().is_empty() => {
            let trimmed = c.trim().to_string();
            if trimmed.len() < MIN_CODE_LEN
                || trimmed.len() > MAX_CODE_LEN
                || !trimmed
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
            {
                return Err(api_err(
                    StatusCode::BAD_REQUEST,
                    "Custom code must be 3-32 chars (alphanumeric, -, _)",
                ));
            }
            trimmed
        }
        _ => random_alphanumeric(GENERATED_CODE_LEN),
    };

    let now = Utc::now();
    short_repo::insert_short(&state.db, &code, parsed.as_str(), now)
        .await
        .map_err(|e| {
            if let sqlx::Error::Database(db_err) = &e {
                if db_err.code().as_deref() == Some("23505") {
                    return api_err(StatusCode::CONFLICT, "Short code already exists");
                }
            }
            api_err(StatusCode::INTERNAL_SERVER_ERROR, "Failed to save short link")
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
    state: &AppState,
    code: String,
) -> Result<Redirect, StatusCode> {
    let now = Utc::now();
    let target = short_repo::increment_click(&state.db, &code, now)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(target) = target else {
        return Err(StatusCode::NOT_FOUND);
    };

    Ok(Redirect::temporary(&target))
}

pub async fn short_stats(
    state: &AppState,
    code: String,
) -> Result<Json<ShortStatsResponse>, StatusCode> {
    let row = short_repo::find_short_stats(&state.db, &code)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(row) = row else {
        return Err(StatusCode::NOT_FOUND);
    };

    Ok(Json(ShortStatsResponse {
        code: row.code,
        target_url: row.target_url,
        clicks: row.clicks,
        created_at: row.created_at.to_rfc3339(),
        last_clicked_at: row.last_clicked_at.map(|dt| dt.to_rfc3339()),
    }))
}
