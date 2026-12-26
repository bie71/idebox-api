//! Arcade module (scores, leaderboard, progress) for Idebox Arcade.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use serde::{Deserialize, Serialize};

use crate::{
    model::{
        error::{action_err, ActionError},
        playground::common::PlaygroundUserInfo,
    },
    repository::arcade::LeaderboardEntry as RepoLeaderboardEntry,
    usecase::{arcade as arcade_usecase, playground::common::verify_playground_user},
    AppState,
};

#[derive(Deserialize)]
pub struct SubmitScoreRequest {
    pub game_id: String,
    pub score: i64,
    #[serde(default)]
    pub meta: Option<serde_json::Value>,
}

#[derive(Serialize)]
pub struct SubmitScoreResponse {
    pub ok: bool,
    pub score: i64,
    pub best: bool,
    pub personal_best: i64,
}

#[derive(Serialize)]
pub struct LeaderboardEntry {
    pub user_id: i32,
    pub name: String,
    pub avatar_url: String,
    pub score: i64,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct LeaderboardResponse {
    pub ok: bool,
    pub game_id: String,
    pub entries: Vec<LeaderboardEntry>,
}

#[derive(Serialize)]
pub struct ProgressResponse {
    pub ok: bool,
    pub game_id: String,
    pub progress: serde_json::Value,
}

fn game_id_from_path(raw: &str) -> Result<String, (StatusCode, Json<ActionError>)> {
    let id = raw.trim();
    if id.is_empty()
        || id.len() > 64
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(action_err(StatusCode::BAD_REQUEST, "Game ID tidak valid."));
    }
    Ok(id.to_string())
}

pub async fn submit_score(
    state: State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<SubmitScoreRequest>,
) -> Result<Json<SubmitScoreResponse>, (StatusCode, Json<ActionError>)> {
    let user: PlaygroundUserInfo =
        verify_playground_user(&state, &headers)
            .await
            .ok_or_else(|| {
                action_err(
                    StatusCode::UNAUTHORIZED,
                    "Sesi tidak valid. Silakan login ulang.",
                )
            })?;
    let game_id = game_id_from_path(&payload.game_id)?;

    let personal_best =
        arcade_usecase::submit_score(&state, user.id, &game_id, payload.score, payload.meta)
            .await?;

    // Best-effort gamification hooks: daily streak + first-score achievement.
    crate::usecase::playground::streak::touch_streak(&state, user.id).await;
    crate::usecase::playground::streak::unlock(&state, user.id, "arcade_record").await;

    Ok(Json(SubmitScoreResponse {
        ok: true,
        score: payload.score,
        best: payload.score > personal_best,
        personal_best: personal_best.max(payload.score),
    }))
}

pub async fn leaderboard(
    state: State<AppState>,
    Path(game_id): Path<String>,
) -> Result<Json<LeaderboardResponse>, (StatusCode, Json<ActionError>)> {
    let game_id = game_id_from_path(&game_id)?;

    let entries = arcade_usecase::leaderboard(&state, &game_id, 10)
        .await?
        .into_iter()
        .map(|e: RepoLeaderboardEntry| LeaderboardEntry {
            user_id: e.user_id,
            name: e.name,
            avatar_url: e.avatar_url,
            score: e.score,
            created_at: e.created_at,
        })
        .collect();

    Ok(Json(LeaderboardResponse {
        ok: true,
        game_id,
        entries,
    }))
}

/// Cross-game leaderboard: sum of every player's best per game, ranked.
pub async fn all_leaderboard(
    state: State<AppState>,
) -> Result<Json<LeaderboardResponse>, (StatusCode, Json<ActionError>)> {
    let entries = arcade_usecase::all_leaderboard(&state, 10)
        .await?
        .into_iter()
        .map(|e: RepoLeaderboardEntry| LeaderboardEntry {
            user_id: e.user_id,
            name: e.name,
            avatar_url: e.avatar_url,
            score: e.score,
            created_at: e.created_at,
        })
        .collect();

    Ok(Json(LeaderboardResponse {
        ok: true,
        game_id: "all".to_string(),
        entries,
    }))
}

pub async fn get_progress(
    state: State<AppState>,
    headers: HeaderMap,
    Path(game_id): Path<String>,
) -> Result<Json<ProgressResponse>, (StatusCode, Json<ActionError>)> {
    let user: PlaygroundUserInfo =
        verify_playground_user(&state, &headers)
            .await
            .ok_or_else(|| {
                action_err(
                    StatusCode::UNAUTHORIZED,
                    "Sesi tidak valid. Silakan login ulang.",
                )
            })?;
    let game_id = game_id_from_path(&game_id)?;

    let progress = arcade_usecase::get_progress(&state, user.id, &game_id).await?;

    Ok(Json(ProgressResponse {
        ok: true,
        game_id,
        progress,
    }))
}

pub async fn put_progress(
    state: State<AppState>,
    headers: HeaderMap,
    Path(game_id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Result<Json<ProgressResponse>, (StatusCode, Json<ActionError>)> {
    let user: PlaygroundUserInfo =
        verify_playground_user(&state, &headers)
            .await
            .ok_or_else(|| {
                action_err(
                    StatusCode::UNAUTHORIZED,
                    "Sesi tidak valid. Silakan login ulang.",
                )
            })?;
    let game_id = game_id_from_path(&game_id)?;

    if !payload.is_object() {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "State progres harus berupa objek JSON.",
        ));
    }

    arcade_usecase::save_progress(&state, user.id, &game_id, payload).await?;

    Ok(Json(ProgressResponse {
        ok: true,
        game_id,
        progress: serde_json::Value::Null,
    }))
}
