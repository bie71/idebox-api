use axum::{extract::State, http::{HeaderMap, StatusCode}, Json};

use crate::{
    model::error::ActionError,
    model::playground::streak::StreakResponse,
    usecase::playground::streak as streak_usecase,
    AppState,
};

type ActionErr = (StatusCode, Json<ActionError>);

pub async fn get_streak(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<StreakResponse>, ActionErr> {
    streak_usecase::get_streak(&state, &headers).await
}
