use sqlx::PgPool;

use crate::{constant::logs::MAX_RETAINED_LOGS, repository::logs};

/// Best-effort async audit log writer. Never fails the parent request.
pub async fn record_log(
    pool: &PgPool,
    event_type: &str,
    actor: &str,
    remote_ip: &str,
    detail: &str,
) {
    let trimmed_detail: String = detail
        .chars()
        .take(crate::constant::logs::MAX_LOG_DETAIL_CHARS)
        .collect();
    if let Err(e) = logs::insert_log(pool, event_type, actor, remote_ip, &trimmed_detail).await {
        tracing::warn!("failed writing activity_log ({event_type}): {e}");
        return;
    }
    logs::prune_logs(pool, MAX_RETAINED_LOGS).await;
}
