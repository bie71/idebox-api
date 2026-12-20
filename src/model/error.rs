use axum::{http::StatusCode, response::{IntoResponse, Response}, Json};
use serde::Serialize;

/// Standard JSON error body for stateless/API endpoints: `{ "error": "..." }`.
#[derive(Debug, Serialize)]
pub struct ApiError {
    pub error: String,
}

/// JSON error body for action/UI endpoints: `{ "ok": false, "error": "..." }`.
#[derive(Debug, Serialize)]
pub struct ActionError {
    pub ok: bool,
    pub error: String,
}

pub fn api_err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<ApiError>) {
    (
        status,
        Json(ApiError {
            error: msg.into(),
        }),
    )
}

pub fn action_err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<ActionError>) {
    (
        status,
        Json(ActionError {
            ok: false,
            error: msg.into(),
        }),
    )
}

pub fn bad_request(msg: impl Into<String>) -> (StatusCode, Json<ApiError>) {
    api_err(StatusCode::BAD_REQUEST, msg)
}

pub fn bad_gateway(msg: impl Into<String>) -> (StatusCode, Json<ApiError>) {
    api_err(StatusCode::BAD_GATEWAY, msg)
}

/// Response with `Cache-Control: no-store` for action error shape.
pub fn action_error_response(status: StatusCode, msg: impl Into<String>) -> Response {
    (
        status,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(ActionError {
            ok: false,
            error: msg.into(),
        }),
    )
        .into_response()
}
