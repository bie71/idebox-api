use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
pub struct GrpcReflectRequest {
    #[serde(default)]
    pub target: String,
    #[serde(default = "default_true")]
    pub tls: bool,
    #[serde(default)]
    pub proto: Option<String>,
    #[serde(default)]
    pub metadata: HashMap<String, String>,
}

#[derive(Serialize)]
pub struct GrpcReflectResponse {
    pub source: &'static str,
    pub services: Vec<GrpcServiceInfo>,
}

#[derive(Serialize)]
pub struct GrpcServiceInfo {
    pub name: String,
    pub methods: Vec<GrpcMethodInfo>,
}

#[derive(Serialize)]
pub struct GrpcMethodInfo {
    pub name: String,
    pub full_method: String,
    pub input_type: String,
    pub output_type: String,
    pub client_streaming: bool,
    pub server_streaming: bool,
    pub sample_request: Value,
}

#[derive(Deserialize)]
pub struct GrpcInvokeRequest {
    pub target: String,
    #[serde(default = "default_true")]
    pub tls: bool,
    pub service: String,
    pub method: String,
    #[serde(default)]
    pub proto: Option<String>,
    #[serde(default)]
    pub metadata: HashMap<String, String>,
    #[serde(default)]
    pub body: Value,
}

#[derive(Serialize)]
pub struct GrpcInvokeResponse {
    pub grpc_status: i32,
    pub grpc_status_name: String,
    pub grpc_message: String,
    pub http_status: u16,
    pub headers: Vec<(String, String)>,
    pub trailers: Vec<(String, String)>,
    pub body: Value,
    pub size_bytes: usize,
    pub duration_ms: u128,
}
