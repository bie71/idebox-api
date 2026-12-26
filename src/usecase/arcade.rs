//! Arcade use cases: submit score, leaderboard, save/load progress.

use axum::http::StatusCode;
use serde_json::Value;

use crate::{
    model::error::{action_err, ActionError},
    repository::arcade as arcade_repo,
    AppState,
};

type HandlerErr = (StatusCode, axum::Json<ActionError>);

const MAX_SCORE: i64 = 100_000_000_000;
const MAX_META_BYTES: usize = 4096;
const MAX_STATE_BYTES: usize = 32 * 1024;

pub async fn submit_score(
    state: &AppState,
    user_id: i32,
    game_id: &str,
    score: i64,
    meta: Option<Value>,
) -> Result<i64, HandlerErr> {
    if !(0..=MAX_SCORE).contains(&score) {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Skor harus angka antara 0 dan 100 miliar.",
        ));
    }

    if let Some(meta) = &meta {
        let bytes = serde_json::to_vec(meta)
            .map_err(|_| action_err(StatusCode::BAD_REQUEST, "Meta tidak valid."))?;
        if bytes.len() > MAX_META_BYTES {
            return Err(action_err(
                StatusCode::BAD_REQUEST,
                "Meta terlalu besar (maks 4 KB).",
            ));
        }
    }

    let previous_best = arcade_repo::personal_best(&state.db, user_id)
        .await
        .unwrap_or(0);

    arcade_repo::insert_score(&state.db, user_id, game_id, score, meta.as_ref())
        .await
        .map_err(|e| {
            tracing::error!("arcade insert_score failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan skor.")
        })?;

    Ok(previous_best)
}

pub async fn leaderboard(
    state: &AppState,
    game_id: &str,
    limit: i64,
) -> Result<Vec<arcade_repo::LeaderboardEntry>, HandlerErr> {
    arcade_repo::leaderboard(&state.db, game_id, limit)
        .await
        .map_err(|e| {
            tracing::error!("arcade leaderboard failed: {e}");
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal memuat leaderboard.",
            )
        })
}

/// Cross-game ranking: sum of each player's best score per game.
pub async fn all_leaderboard(
    state: &AppState,
    limit: i64,
) -> Result<Vec<arcade_repo::LeaderboardEntry>, HandlerErr> {
    arcade_repo::all_leaderboard(&state.db, limit)
        .await
        .map_err(|e| {
            tracing::error!("arcade all-leaderboard failed: {e}");
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal memuat leaderboard.",
            )
        })
}

pub async fn get_progress(
    state: &AppState,
    user_id: i32,
    game_id: &str,
) -> Result<Value, HandlerErr> {
    let row = arcade_repo::get_progress(&state.db, user_id, game_id).await;

    Ok(row.map(|r| r.state).unwrap_or(Value::Null))
}

pub async fn save_progress(
    state: &AppState,
    user_id: i32,
    game_id: &str,
    state_json: Value,
) -> Result<(), HandlerErr> {
    let bytes = serde_json::to_vec(&state_json)
        .map_err(|_| action_err(StatusCode::BAD_REQUEST, "State tidak valid."))?;
    if bytes.len() > MAX_STATE_BYTES {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "State progres terlalu besar (maks 32 KB).",
        ));
    }

    if let Err(e) = arcade_repo::upsert_progress(&state.db, user_id, game_id, state_json).await {
        tracing::error!("arcade upsert_progress failed: {e:?}");
        return Err(action_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal menyimpan progres.",
        ));
    }

    Ok(())
}
