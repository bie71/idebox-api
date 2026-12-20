use axum::{extract::State, http::StatusCode, Json};

use crate::{model::news::NewsResponse, usecase::news as news_usecase, AppState};

pub async fn get_news(
    State(state): State<AppState>,
) -> Result<Json<NewsResponse>, StatusCode> {
    news_usecase::get_news(&state).await
}
