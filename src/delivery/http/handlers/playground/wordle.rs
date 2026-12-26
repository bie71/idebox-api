use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        error::ActionError,
        playground::wordle::{WordleGuessRequest, WordleGuessResponse, WordleStateResponse},
    },
    usecase::playground::wordle as wordle_usecase,
    AppState,
};

type ActionErr = (StatusCode, Json<ActionError>);

pub async fn get_wordle_state(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<WordleStateResponse>, ActionErr> {
    wordle_usecase::get_state(&state, &headers).await
}

pub async fn submit_wordle_guess(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<WordleGuessRequest>,
) -> Result<Json<WordleGuessResponse>, ActionErr> {
    wordle_usecase::submit_guess(&state, &headers, payload).await
}
