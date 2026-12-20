use sqlx::{PgPool, Row};

use crate::model::vps::DatabaseStats;

pub async fn fetch_database_stats(pool: &PgPool) -> DatabaseStats {
    let version: String = sqlx::query_scalar("SELECT split_part(version(), ' ', 1) || ' ' || split_part(version(), ' ', 2)")
        .fetch_one(pool)
        .await
        .unwrap_or_else(|_| "PostgreSQL".to_string());

    let row = sqlx::query(
        "SELECT
            COALESCE((SELECT pg_database_size('idebox')), 0)::bigint AS idebox_size,
            COALESCE((SELECT pg_database_size('umami')), 0)::bigint AS umami_size,
            COALESCE((SELECT COUNT(*) FROM pg_stat_activity), 0)::bigint AS conns",
    )
    .fetch_optional(pool)
    .await;

    match row {
        Ok(Some(r)) => DatabaseStats {
            status: "ok".to_string(),
            version,
            idebox_db_bytes: r.try_get("idebox_size").unwrap_or(0),
            umami_db_bytes: r.try_get("umami_size").unwrap_or(0),
            active_connections: r.try_get("conns").unwrap_or(0),
        },
        _ => DatabaseStats {
            status: "error".to_string(),
            version,
            idebox_db_bytes: 0,
            umami_db_bytes: 0,
            active_connections: 0,
        },
    }
}
