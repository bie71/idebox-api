use axum::{http::StatusCode, Json};
use prost::Message;
use prost_reflect::{
    DescriptorPool, DynamicMessage, Kind, MessageDescriptor, SerializeOptions,
};
use serde_json::{Map, Value};
use std::time::Instant;

use crate::{
    constant::grpc::grpc_status_name,
    helper::client_ip,
    infrastructure::http::grpc as grpc_http,
    model::{
        error::{bad_gateway, bad_request, ApiError},
        grpc::{
            GrpcInvokeRequest, GrpcInvokeResponse, GrpcMethodInfo, GrpcReflectRequest,
            GrpcReflectResponse, GrpcServiceInfo,
        },
    },
    AppState,
};

fn sample_value_for_kind(kind: &Kind, depth: usize) -> Value {
    match kind {
        Kind::Double | Kind::Float => Value::from(0.0),
        Kind::Int32
        | Kind::Int64
        | Kind::Uint32
        | Kind::Uint64
        | Kind::Sint32
        | Kind::Sint64
        | Kind::Fixed32
        | Kind::Fixed64
        | Kind::Sfixed32
        | Kind::Sfixed64 => Value::from(0),
        Kind::Bool => Value::from(false),
        Kind::String => Value::from(""),
        Kind::Bytes => Value::from(""),
        Kind::Enum(e) => e
            .values()
            .next()
            .map(|v| Value::from(v.name()))
            .unwrap_or_else(|| Value::from(0)),
        Kind::Message(m) => {
            if depth >= 3 {
                Value::Object(Map::new())
            } else {
                sample_json_for_message(m, depth + 1)
            }
        }
    }
}

fn sample_json_for_message(desc: &MessageDescriptor, depth: usize) -> Value {
    let mut map = Map::new();
    for field in desc.fields() {
        let val = if field.is_map() {
            Value::Object(Map::new())
        } else if field.is_list() {
            Value::Array(vec![sample_value_for_kind(&field.kind(), depth)])
        } else {
            sample_value_for_kind(&field.kind(), depth)
        };
        map.insert(field.json_name().to_string(), val);
    }
    Value::Object(map)
}

fn list_services_from_pool(pool: &DescriptorPool) -> Vec<GrpcServiceInfo> {
    let mut services: Vec<GrpcServiceInfo> = pool
        .services()
        .filter(|s| !s.full_name().starts_with("grpc.reflection."))
        .map(|svc| {
            let methods = svc
                .methods()
                .map(|m| GrpcMethodInfo {
                    name: m.name().to_string(),
                    full_method: format!("/{}/{}", svc.full_name(), m.name()),
                    input_type: m.input().full_name().to_string(),
                    output_type: m.output().full_name().to_string(),
                    client_streaming: m.is_client_streaming(),
                    server_streaming: m.is_server_streaming(),
                    sample_request: sample_json_for_message(&m.input(), 0),
                })
                .collect();
            GrpcServiceInfo {
                name: svc.full_name().to_string(),
                methods,
            }
        })
        .collect();
    services.sort_by(|a, b| a.name.cmp(&b.name));
    services
}

pub async fn grpc_reflect(
    state: &AppState,
    req_headers: &axum::http::HeaderMap,
    payload: GrpcReflectRequest,
) -> Result<Json<GrpcReflectResponse>, (StatusCode, Json<ApiError>)> {
    let client_ip = client_ip(req_headers);
    crate::infrastructure::rate_limit::check_outbound(&state.proxy_rate_limiter, &client_ip)
        .await?;

    if let Some(ref proto_src) = payload.proto {
        if !proto_src.trim().is_empty() {
            let pool = grpc_http::compile_inline_proto(proto_src).map_err(bad_request)?;
            let services = list_services_from_pool(&pool);
            if services.is_empty() {
                return Err(bad_request(
                    "Tidak ada blok `service { ... }` ditemukan pada file .proto",
                ));
            }
            return Ok(Json(GrpcReflectResponse {
                source: "proto",
                services,
            }));
        }
    }

    let (host, port, tls) = grpc_http::parse_target(&payload.target, payload.tls)
        .map_err(bad_request)?;
    let metadata = grpc_http::sanitize_metadata(&payload.metadata).map_err(bad_request)?;
    let pool = grpc_http::fetch_reflection_pool(&host, port, tls, &metadata, None)
        .await
        .map_err(bad_gateway)?;

    let services = list_services_from_pool(&pool);
    Ok(Json(GrpcReflectResponse {
        source: "reflection",
        services,
    }))
}

pub async fn grpc_invoke(
    state: &AppState,
    req_headers: &axum::http::HeaderMap,
    payload: GrpcInvokeRequest,
) -> Result<Json<GrpcInvokeResponse>, (StatusCode, Json<ApiError>)> {
    let client_ip = client_ip(req_headers);
    crate::infrastructure::rate_limit::check_outbound(&state.proxy_rate_limiter, &client_ip)
        .await?;

    let (host, port, tls) = grpc_http::parse_target(&payload.target, payload.tls)
        .map_err(bad_request)?;
    let service_name = payload.service.trim().trim_start_matches('/');
    let method_name = payload.method.trim().trim_start_matches('/');
    if service_name.is_empty() || method_name.is_empty() {
        return Err(bad_request("Service dan Method gRPC wajib dipilih".to_string()));
    }

    let metadata = grpc_http::sanitize_metadata(&payload.metadata).map_err(bad_request)?;

    let pool = if let Some(ref proto_src) = payload.proto {
        if !proto_src.trim().is_empty() {
            grpc_http::compile_inline_proto(proto_src).map_err(bad_request)?
        } else {
            grpc_http::fetch_reflection_pool(&host, port, tls, &metadata, Some(service_name))
                .await
                .map_err(bad_gateway)?
        }
    } else {
        grpc_http::fetch_reflection_pool(&host, port, tls, &metadata, Some(service_name))
            .await
            .map_err(bad_gateway)?
    };

    let svc = pool
        .get_service_by_name(service_name)
        .ok_or_else(|| bad_request(format!("Service '{service_name}' tidak ditemukan di schema")))?;
    let method = svc
        .methods()
        .find(|m| m.name() == method_name)
        .ok_or_else(|| {
            bad_request(format!(
                "Method '{method_name}' tidak ditemukan di service '{service_name}'"
            ))
        })?;

    if method.is_client_streaming() || method.is_server_streaming() {
        return Err(bad_request(format!(
            "Method '{method_name}' adalah streaming RPC. Saat ini gRPC client mendukung Unary RPC."
        )));
    }

    let body_val = match &payload.body {
        Value::Null => Value::Object(Map::new()),
        Value::String(s) if s.trim().is_empty() => Value::Object(Map::new()),
        Value::String(s) => serde_json::from_str::<Value>(s)
            .map_err(|e| bad_request(format!("Request body bukan JSON valid: {e}")))?,
        other => other.clone(),
    };

    let body_json = body_val.to_string();
    let mut deserializer = serde_json::Deserializer::from_str(&body_json);
    let dynamic_req = DynamicMessage::deserialize(method.input(), &mut deserializer)
        .map_err(|e| bad_request(format!("Request JSON tidak cocok dengan schema {}: {e}", method.input().full_name())))?;

    let encoded_req = dynamic_req.encode_to_vec();
    let path = format!("/{}/{}", svc.full_name(), method.name());

    let start = Instant::now();
    let reply =
        grpc_http::send_grpc_unary(&host, port, tls, &path, &metadata, &encoded_req)
            .await
            .map_err(bad_gateway)?;
    let duration_ms = start.elapsed().as_millis();

    let size_bytes = reply.payload.len();
    let decoded_body = if reply.payload.is_empty() {
        Value::Object(Map::new())
    } else {
        match DynamicMessage::decode(method.output(), reply.payload.as_slice()) {
            Ok(msg) => {
                let opts = SerializeOptions::new()
                    .stringify_64_bit_integers(false)
                    .skip_default_fields(false);
                let ser = serde_json::value::Serializer;
                msg.serialize_with_options(ser, &opts)
                    .unwrap_or_else(|_| Value::Object(Map::new()))
            }
            Err(e) => Value::String(format!("Gagal decode response protobuf: {e}")),
        }
    };

    Ok(Json(GrpcInvokeResponse {
        grpc_status: reply.grpc_status,
        grpc_status_name: grpc_status_name(reply.grpc_status).to_string(),
        grpc_message: reply.grpc_message,
        http_status: reply.http_status,
        headers: reply.headers,
        trailers: reply.trailers,
        body: decoded_body,
        size_bytes,
        duration_ms,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_inline_proto_and_generates_sample() {
        let src = r#"
            syntax = "proto3";
            package demo;
            service Greeter {
              rpc SayHello (HelloReq) returns (HelloRes);
            }
            message HelloReq {
              string name = 1;
              int32 age = 2;
            }
            message HelloRes {
              string message = 1;
            }
        "#;
        let pool = crate::infrastructure::http::grpc::compile_inline_proto(src).unwrap();
        let svcs = list_services_from_pool(&pool);
        assert_eq!(svcs.len(), 1);
        assert_eq!(svcs[0].name, "demo.Greeter");
        assert_eq!(svcs[0].methods.len(), 1);
        assert_eq!(svcs[0].methods[0].full_method, "/demo.Greeter/SayHello");
        assert_eq!(svcs[0].methods[0].sample_request["name"], "");
        assert_eq!(svcs[0].methods[0].sample_request["age"], 0);
    }
}
