//! Arcade repository: scores, leaderboard, progress.

use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgPool, Row};

use crate::model::error::{action_err, ActionError};

type HandlerErr = (StatusCode, axum::Json<ActionError>);

#[derive(Serialize)]
pub struct LeaderboardEntry {
    pub user_id: i32,
    pub name: String,
    pub avatar_url: String,
    pub score: i64,
    pub created_at: String,
}

pub struct ProgressRow {
    pub state: Value,
    #[allow(dead_code)]
    pub updated_at: DateTime<Utc>,
}

pub async fn insert_score(
    pool: &PgPool,
    user_id: i32,
    game_id: &str,
    score: i64,
    meta: Option<&Value>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO arcade_scores (user_id, game_id, score, meta, created_at)
         VALUES ($1, $2, $3, $4, NOW())",
    )
    .bind(user_id)
    .bind(game_id)
    .bind(score)
    .bind(meta)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn personal_best(pool: &PgPool, user_id: i32) -> Option<i64> {
    sqlx::query("SELECT MAX(score) AS best FROM arcade_scores WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
        .ok()
        .and_then(|row| row.try_get::<Option<i64>, _>("best").ok().flatten())
}

pub async fn leaderboard(
    pool: &PgPool,
    game_id: &str,
    limit: i64,
) -> Result<Vec<LeaderboardEntry>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT s.user_id, u.name, u.avatar_url, s.score, s.created_at
         FROM arcade_scores s
         JOIN playground_users u ON u.id = s.user_id
         WHERE s.game_id = $1
         ORDER BY s.score DESC, s.created_at ASC
         LIMIT $2",
    )
    .bind(game_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .iter()
        .map(|row| LeaderboardEntry {
            user_id: row.try_get::<i32, _>("user_id").unwrap_or(0),
            name: row.try_get::<String, _>("name").unwrap_or_default(),
            avatar_url: row.try_get::<String, _>("avatar_url").unwrap_or_default(),
            score: row.try_get::<i64, _>("score").unwrap_or(0),
            created_at: row
                .try_get::<DateTime<Utc>, _>("created_at")
                .map(|t| t.to_rfc3339())
                .unwrap_or_default(),
        })
        .collect())
}

/// Cross-game ranking: each player's best score per game, summed.
pub async fn all_leaderboard(
    pool: &PgPool,
    limit: i64,
) -> Result<Vec<LeaderboardEntry>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT best.user_id, u.name, u.avatar_url, SUM(best.score)::bigint AS score, MAX(best.created_at) AS created_at
         FROM (
             SELECT user_id, game_id, MAX(score) AS score, MAX(created_at) AS created_at
             FROM arcade_scores
             GROUP BY user_id, game_id
         ) best
         JOIN playground_users u ON u.id = best.user_id
         WHERE u.status = 'active'
         GROUP BY best.user_id, u.name, u.avatar_url
         ORDER BY score DESC
         LIMIT $1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .iter()
        .map(|row| LeaderboardEntry {
            user_id: row.try_get::<i32, _>("user_id").unwrap_or(0),
            name: row.try_get::<String, _>("name").unwrap_or_default(),
            avatar_url: row.try_get::<String, _>("avatar_url").unwrap_or_default(),
            score: row.try_get::<i64, _>("score").unwrap_or(0),
            created_at: row
                .try_get::<DateTime<Utc>, _>("created_at")
                .map(|t| t.to_rfc3339())
                .unwrap_or_default(),
        })
        .collect())
}

pub async fn get_progress(pool: &PgPool, user_id: i32, game_id: &str) -> Option<ProgressRow> {
    let row = sqlx::query(
        "SELECT state, updated_at FROM arcade_progress WHERE user_id = $1 AND game_id = $2",
    )
    .bind(user_id)
    .bind(game_id)
    .fetch_optional(pool)
    .await
    .ok()??;

    Some(ProgressRow {
        state: row.try_get("state").ok()?,
        updated_at: row.try_get("updated_at").ok()?,
    })
}

pub async fn upsert_progress(
    pool: &PgPool,
    user_id: i32,
    game_id: &str,
    state: Value,
) -> Result<(), HandlerErr> {
    sqlx::query(
        "INSERT INTO arcade_progress (user_id, game_id, state, updated_at)
         VALUES ($1, $2, $3, NOW())
         ON CONFLICT (user_id, game_id)
         DO UPDATE SET state = EXCLUDED.state, updated_at = NOW()",
    )
    .bind(user_id)
    .bind(game_id)
    .bind(&state)
    .execute(pool)
    .await
    .map_err(|e| {
        tracing::error!("arcade upsert_progress failed: {e}");
        action_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal menyimpan progres.",
        )
    })?;

    Ok(())
}
