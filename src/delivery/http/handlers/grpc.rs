use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        error::ApiError,
        grpc::{GrpcInvokeRequest, GrpcInvokeResponse, GrpcReflectRequest, GrpcReflectResponse},
    },
    usecase::grpc as grpc_usecase,
    AppState,
};

pub async fn grpc_reflect(
    State(state): State<AppState>,
    req_headers: HeaderMap,
    Json(payload): Json<GrpcReflectRequest>,
) -> Result<Json<GrpcReflectResponse>, (StatusCode, Json<ApiError>)> {
    grpc_usecase::grpc_reflect(&state, &req_headers, payload).await
}

pub async fn grpc_invoke(
    State(state): State<AppState>,
    req_headers: HeaderMap,
    Json(payload): Json<GrpcInvokeRequest>,
) -> Result<Json<GrpcInvokeResponse>, (StatusCode, Json<ApiError>)> {
    grpc_usecase::grpc_invoke(&state, &req_headers, payload).await
}
