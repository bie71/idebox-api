use axum::{
    extract::State,
    http::HeaderMap,
    response::Response,
};

use crate::{usecase::vps as vps_usecase, AppState};

pub async fn get_vps_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    vps_usecase::get_vps_status(&state, &headers).await
}
