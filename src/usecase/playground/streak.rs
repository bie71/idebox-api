use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use chrono::{NaiveDate, Utc};

use crate::{
    model::{
        error::{action_err, ActionError},
        playground::streak::{AchievementItem, StreakResponse},
    },
    repository::playground::streak as streak_repo,
    usecase::playground::common::verify_playground_user,
    AppState,
};

type ActionErr = (StatusCode, Json<ActionError>);

/// Ensure today's activity is recorded for the user. Called by other flows
/// (post, comment, react, inbox send, arcade submit). Best-effort: never blocks.
pub async fn touch_streak(state: &AppState, user_id: i32) {
    let today = Utc::now().date_naive();
    if let Ok((current, _best, _touched, _inc)) =
        streak_repo::touch_streak(&state.db, user_id, today).await
    {
        if current >= 3 {
            streak_repo::unlock_achievement(&state.db, user_id, "streak_3").await;
        }
        if current >= 7 {
            streak_repo::unlock_achievement(&state.db, user_id, "streak_7").await;
        }
        if current >= 30 {
            streak_repo::unlock_achievement(&state.db, user_id, "streak_30").await;
        }
    }
}

/// Mark an activity achievement (first_post etc.). Idempotent.
pub async fn unlock(state: &AppState, user_id: i32, achievement_id: &str) {
    streak_repo::unlock_achievement(&state.db, user_id, achievement_id).await;
}

pub async fn get_streak(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Json<StreakResponse>, ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    touch_streak(state, user.id).await;

    let snapshot = streak_repo::get_streak(&state.db, user.id).await;
    let rows = streak_repo::list_achievements(&state.db, user.id).await;

    let unlocked: std::collections::HashMap<&str, String> = rows
        .iter()
        .map(|r| (r.achievement_id.as_str(), r.unlocked_at.to_rfc3339()))
        .collect();

    let mut achievements: Vec<AchievementItem> = Vec::new();
    for def in crate::model::playground::streak::ACHIEVEMENTS {
        if let Some(ts) = unlocked.get(def.id) {
            achievements.push(AchievementItem {
                id: def.id.to_string(),
                label: def.label.to_string(),
                description: def.description.to_string(),
                emoji: def.emoji.to_string(),
                unlocked_at: ts.clone(),
            });
        }
    }

    Ok(Json(StreakResponse {
        ok: true,
        current_streak: snapshot.as_ref().map(|s| s.current_streak).unwrap_or(0),
        best_streak: snapshot.as_ref().map(|s| s.best_streak).unwrap_or(0),
        total_days: snapshot.as_ref().map(|s| s.total_days).unwrap_or(0),
        achievements,
    }))
}

pub fn today_utc() -> NaiveDate {
    Utc::now().date_naive()
}
