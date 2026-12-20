use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    helper::pagination::{clamp_limit, parse_i64_cursor, PageMeta},
    model::logs::{ActivityLogItem, ListLogsQuery, ListLogsResponse},
    repository::logs as logs_repo,
    service::audit::record_log,
    AppState,
};

pub async fn list_logs(
    state: &AppState,
    headers: &HeaderMap,
    query: ListLogsQuery,
) -> Result<Json<ListLogsResponse>, StatusCode> {
    if crate::usecase::auth::verify_admin_request(state, headers).await.is_none() {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let limit = clamp_limit(query.limit, 100, 200);
    let cursor = parse_i64_cursor(query.cursor.as_deref());
    let prefix = query
        .prefix
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let pattern = prefix.map(|p| format!("{p}%"));

    let rows = logs_repo::list_logs(&state.db, pattern.as_deref(), cursor, limit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut logs = Vec::with_capacity(page_rows.len());
    for row in page_rows {
        logs.push(ActivityLogItem {
            id: row.id,
            event_type: row.event_type,
            actor: row.actor,
            remote_ip: row.remote_ip,
            detail: row.detail,
            created_at: row.created_at.to_rfc3339(),
        });
    }

    let next_cursor = if has_more {
        logs.last().map(|l| l.id.to_string())
    } else {
        None
    };
    let meta = PageMeta::new(logs.len(), limit, has_more, next_cursor);
    Ok(Json(ListLogsResponse { meta, logs }))
}

pub async fn clear_logs(state: &AppState, headers: &HeaderMap) -> StatusCode {
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        return StatusCode::UNAUTHORIZED;
    };

    if logs_repo::delete_all_logs(&state.db).await.is_err() {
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
