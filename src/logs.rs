use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};

use crate::AppState;

const MAX_RETAINED_LOGS: i64 = 500;

#[derive(Deserialize)]
pub struct ListLogsQuery {
    pub prefix: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Serialize)]
pub struct ActivityLogItem {
    pub id: i64,
    pub event_type: String,
    pub actor: String,
    pub remote_ip: String,
    pub detail: String,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct ListLogsResponse {
    pub count: usize,
    pub logs: Vec<ActivityLogItem>,
}

/// Best-effort async audit log writer. Never fails the parent request.
pub async fn record_log(
    pool: &PgPool,
    event_type: &str,
    actor: &str,
    remote_ip: &str,
    detail: &str,
) {
    let trimmed_detail: String = detail.chars().take(500).collect();
    if let Err(e) = sqlx::query(
        "INSERT INTO activity_logs (event_type, actor, remote_ip, detail)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(event_type)
    .bind(actor)
    .bind(remote_ip)
    .bind(&trimmed_detail)
    .execute(pool)
    .await
    {
        tracing::warn!("failed writing activity_log ({event_type}): {e}");
        return;
    }

    // Keep table bounded to latest MAX_RETAINED_LOGS rows
    let _ = sqlx::query(
        "DELETE FROM activity_logs
         WHERE id NOT IN (
           SELECT id FROM activity_logs ORDER BY created_at DESC, id DESC LIMIT $1
         )",
    )
    .bind(MAX_RETAINED_LOGS)
    .execute(pool)
    .await;
}

pub async fn list_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListLogsQuery>,
) -> Result<Json<ListLogsResponse>, StatusCode> {
    if crate::auth::verify_admin_request(&state, &headers)
        .await
        .is_none()
    {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let limit = query.limit.unwrap_or(100).clamp(1, 200);
    let prefix = query
        .prefix
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let rows = if let Some(p) = prefix {
        let pattern = format!("{p}%");
        sqlx::query(
            "SELECT id, event_type, actor, remote_ip, detail, created_at
             FROM activity_logs
             WHERE event_type LIKE $1
             ORDER BY created_at DESC, id DESC
             LIMIT $2",
        )
        .bind(pattern)
        .bind(limit)
        .fetch_all(&state.db)
        .await
    } else {
        sqlx::query(
            "SELECT id, event_type, actor, remote_ip, detail, created_at
             FROM activity_logs
             ORDER BY created_at DESC, id DESC
             LIMIT $1",
        )
        .bind(limit)
        .fetch_all(&state.db)
        .await
    }
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let mut logs = Vec::with_capacity(rows.len());
    for row in rows {
        let created_at: DateTime<Utc> = row
            .try_get("created_at")
            .unwrap_or_else(|_| Utc::now());
        logs.push(ActivityLogItem {
            id: row.try_get("id").unwrap_or(0),
            event_type: row.try_get("event_type").unwrap_or_default(),
            actor: row.try_get("actor").unwrap_or_default(),
            remote_ip: row.try_get("remote_ip").unwrap_or_default(),
            detail: row.try_get("detail").unwrap_or_default(),
            created_at: created_at.to_rfc3339(),
        });
    }

    Ok(Json(ListLogsResponse {
        count: logs.len(),
        logs,
    }))
}

pub async fn clear_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> StatusCode {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return StatusCode::UNAUTHORIZED;
    };

    if sqlx::query("DELETE FROM activity_logs")
        .execute(&state.db)
        .await
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR;
    }

    record_log(
        &state.db,
        "logs.cleared",
        &admin_user,
        "admin",
        "Seluruh riwayat activity log dibersihkan",
    )
    .await;

    StatusCode::NO_CONTENT
}
