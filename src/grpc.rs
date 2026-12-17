use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use bytes::{BufMut, Bytes, BytesMut};
use flate2::read::GzDecoder;
use http_body_util::{BodyExt, Full};
use hyper::{
    header::{HeaderName, HeaderValue},
    Method, Request,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use prost::Message;
use prost_reflect::{
    DescriptorPool, DynamicMessage, Kind, MessageDescriptor, SerializeOptions,
};
use protox::file::{File, FileResolver, GoogleFileResolver};
use rustls::pki_types::ServerName;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::TlsConnector;

use crate::{
    proxy::{check_rate_limit, extract_client_ip, ProxyError},
    ssrf::resolve_public_ips,
    AppState,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_PROTO_BYTES: usize = 512 * 1024; // 512 KB
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024; // 2 MB
const MAX_REFLECT_FILES: usize = 64;

const BLOCKED_METADATA: &[&str] = &[
    "host",
    "connection",
    "keep-alive",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "content-type",
    "te",
    ":authority",
    ":method",
    ":path",
    ":scheme",
];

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

/* ---- Minimal gRPC Server Reflection Protobuf Messages (compatible with v1 & v1alpha) ---- */

#[derive(Clone, PartialEq, Message)]
struct ServerReflectionRequest {
    #[prost(string, tag = "1")]
    host: String,
    #[prost(oneof = "reflection_request::MessageRequest", tags = "3, 4, 7")]
    message_request: Option<reflection_request::MessageRequest>,
}

mod reflection_request {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum MessageRequest {
        #[prost(string, tag = "3")]
        FileByFilename(String),
        #[prost(string, tag = "4")]
        FileContainingSymbol(String),
        #[prost(string, tag = "7")]
        ListServices(String),
    }
}

#[derive(Clone, PartialEq, Message)]
struct ServerReflectionResponse {
    #[prost(string, tag = "1")]
    valid_host: String,
    #[prost(oneof = "reflection_response::MessageResponse", tags = "4, 6, 7")]
    message_response: Option<reflection_response::MessageResponse>,
}

mod reflection_response {
    use prost::Message;

    #[derive(Clone, PartialEq, Message)]
    pub struct FileDescriptorResponse {
        #[prost(bytes = "vec", repeated, tag = "1")]
        pub file_descriptor_proto: Vec<Vec<u8>>,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct ServiceResponse {
        #[prost(string, tag = "1")]
        pub name: String,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct ListServiceResponse {
        #[prost(message, repeated, tag = "1")]
        pub service: Vec<ServiceResponse>,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct ErrorResponse {
        #[prost(int32, tag = "1")]
        pub error_code: i32,
        #[prost(string, tag = "2")]
        pub error_message: String,
    }

    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum MessageResponse {
        #[prost(message, tag = "4")]
        FileDescriptorResponse(FileDescriptorResponse),
        #[prost(message, tag = "6")]
        ListServicesResponse(ListServiceResponse),
        #[prost(message, tag = "7")]
        ErrorResponse(ErrorResponse),
    }
}

/* ---- In-memory Protox FileResolver ---- */

struct InlineProtoResolver {
    source: String,
    google: GoogleFileResolver,
}

impl FileResolver for InlineProtoResolver {
    fn resolve_path(&self, path: &std::path::Path) -> Option<String> {
        let s = path.to_string_lossy();
        if s == "input.proto" {
            Some("input.proto".to_string())
        } else {
            self.google.resolve_path(path)
        }
    }

    fn open_file(&self, name: &str) -> Result<File, protox::Error> {
        if name == "input.proto" {
            File::from_source(name, &self.source)
        } else {
            self.google.open_file(name)
        }
    }
}

fn bad_req(msg: impl Into<String>) -> (StatusCode, Json<ProxyError>) {
    (StatusCode::BAD_REQUEST, Json(ProxyError { error: msg.into() }))
}

fn bad_gateway(msg: impl Into<String>) -> (StatusCode, Json<ProxyError>) {
    (StatusCode::BAD_GATEWAY, Json(ProxyError { error: msg.into() }))
}

fn grpc_status_name(code: i32) -> &'static str {
    match code {
        0 => "OK",
        1 => "CANCELLED",
        2 => "UNKNOWN",
        3 => "INVALID_ARGUMENT",
        4 => "DEADLINE_EXCEEDED",
        5 => "NOT_FOUND",
        6 => "ALREADY_EXISTS",
        7 => "PERMISSION_DENIED",
        8 => "RESOURCE_EXHAUSTED",
        9 => "FAILED_PRECONDITION",
        10 => "ABORTED",
        11 => "OUT_OF_RANGE",
        12 => "UNIMPLEMENTED",
        13 => "INTERNAL",
        14 => "UNAVAILABLE",
        15 => "DATA_LOSS",
        16 => "UNAUTHENTICATED",
        _ => "UNKNOWN",
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_target(raw: &str, tls_flag: bool) -> Result<(String, u16, bool), String> {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return Err("Target gRPC host:port wajib diisi (contoh: grpcb.in:9001)".to_string());
    }
    let mut tls = tls_flag;
    if let Some(rest) = s.strip_prefix("https://") {
        tls = true;
        s = rest.to_string();
    } else if let Some(rest) = s.strip_prefix("http://") {
        tls = false;
        s = rest.to_string();
    } else if let Some(rest) = s.strip_prefix("grpcs://") {
        tls = true;
        s = rest.to_string();
    } else if let Some(rest) = s.strip_prefix("grpc://") {
        tls = false;
        s = rest.to_string();
    }
    // Strip trailing path if any
    if let Some(slash) = s.find('/') {
        s.truncate(slash);
    }
    let (host, port) = if let Some(colon) = s.rfind(':') {
        let h = &s[..colon];
        let p_str = &s[colon + 1..];
        let p = p_str
            .parse::<u16>()
            .map_err(|_| format!("Port tidak valid: '{p_str}'"))?;
        (h.trim().to_string(), p)
    } else {
        (s.trim().to_string(), if tls { 443 } else { 80 })
    };
    if host.is_empty() {
        return Err("Hostname gRPC tidak boleh kosong".to_string());
    }
    Ok((host, port, tls))
}

fn sanitize_metadata(
    meta: &HashMap<String, String>,
) -> Result<Vec<(HeaderName, HeaderValue)>, String> {
    let mut out = Vec::new();
    for (k, v) in meta {
        let key_trimmed = k.trim();
        if key_trimmed.is_empty() {
            continue;
        }
        let lower = key_trimmed.to_ascii_lowercase();
        if BLOCKED_METADATA.contains(&lower.as_str()) {
            continue;
        }
        let name = HeaderName::from_bytes(lower.as_bytes())
            .map_err(|e| format!("Invalid metadata key '{key_trimmed}': {e}"))?;
        let val = HeaderValue::from_str(v.trim())
            .map_err(|e| format!("Invalid metadata value for '{key_trimmed}': {e}"))?;
        out.push((name, val));
    }
    Ok(out)
}

fn encode_grpc_frame(msg: &[u8]) -> Bytes {
    let mut buf = BytesMut::with_capacity(5 + msg.len());
    buf.put_u8(0); // uncompressed
    buf.put_u32(msg.len() as u32);
    buf.put_slice(msg);
    buf.freeze()
}

fn decode_grpc_frame(raw: &[u8]) -> Result<Vec<u8>, String> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if raw.len() < 5 {
        return Err("Invalid gRPC frame: truncated header".to_string());
    }
    let compressed = raw[0];
    let len = u32::from_be_bytes([raw[1], raw[2], raw[3], raw[4]]) as usize;
    if raw.len() < 5 + len {
        return Err(format!(
            "Invalid gRPC frame: expected {len} bytes, got {}",
            raw.len() - 5
        ));
    }
    let payload = &raw[5..5 + len];
    match compressed {
        0 => Ok(payload.to_vec()),
        1 => {
            let decoder = GzDecoder::new(payload);
            let mut out = Vec::new();
            decoder
                .take((MAX_RESPONSE_BYTES + 1) as u64)
                .read_to_end(&mut out)
                .map_err(|e| format!("Failed to decompress gzip gRPC response: {e}"))?;
            if out.len() > MAX_RESPONSE_BYTES {
                return Err("Decompressed gRPC response exceeds 2 MB limit".to_string());
            }
            Ok(out)
        }
        other => Err(format!("Unsupported gRPC compression flag: {other}")),
    }
}

struct RawGrpcReply {
    http_status: u16,
    grpc_status: i32,
    grpc_message: String,
    headers: Vec<(String, String)>,
    trailers: Vec<(String, String)>,
    payload: Vec<u8>,
}

async fn send_grpc_unary(
    host: &str,
    port: u16,
    tls: bool,
    path: &str,
    metadata: &[(HeaderName, HeaderValue)],
    proto_bytes: &[u8],
) -> Result<RawGrpcReply, String> {
    let ips = resolve_public_ips(host, port).await?;
    let pinned_addr = SocketAddr::new(ips[0], port);

    let tcp = timeout(CONNECT_TIMEOUT, TcpStream::connect(pinned_addr))
        .await
        .map_err(|_| format!("Connection timeout to {host}:{port}"))?
        .map_err(|e| format!("TCP connection failed to {host}:{port}: {e}"))?;

    let scheme = if tls { "https" } else { "http" };
    let authority = if (tls && port == 443) || (!tls && port == 80) {
        host.to_string()
    } else {
        format!("{host}:{port}")
    };
    let uri = format!("{scheme}://{authority}{path}");

    let mut req_builder = Request::builder()
        .method(Method::POST)
        .uri(&uri)
        .header("content-type", "application/grpc")
        .header("te", "trailers")
        .header("grpc-accept-encoding", "identity,gzip")
        .header("user-agent", "idebox-grpc-client/1.0");

    for (k, v) in metadata {
        req_builder = req_builder.header(k, v);
    }

    let req = req_builder
        .body(Full::new(encode_grpc_frame(proto_bytes)))
        .map_err(|e| format!("Failed building gRPC HTTP/2 request: {e}"))?;

    let resp = if tls {
        let mut root_store = rustls::RootCertStore::empty();
        root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS config error: {e}"))?
        .with_root_certificates(root_store)
        .with_no_client_auth();
        config.alpn_protocols = vec![b"h2".to_vec()];

        let connector = TlsConnector::from(Arc::new(config));
        let server_name = ServerName::try_from(host.to_string())
            .map_err(|_| format!("Invalid TLS server name: {host}"))?;

        let tls_stream = timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
            .await
            .map_err(|_| format!("TLS handshake timeout to {host}:{port}"))?
            .map_err(|e| format!("TLS handshake failed to {host}:{port}: {e}"))?;

        let io = TokioIo::new(tls_stream);
        let (mut sender, conn) = hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
            .await
            .map_err(|e| format!("HTTP/2 handshake failed: {e}"))?;

        tokio::spawn(async move {
            let _ = conn.await;
        });

        timeout(REQUEST_TIMEOUT, sender.send_request(req))
            .await
            .map_err(|_| "gRPC request timed out".to_string())?
            .map_err(|e| format!("gRPC HTTP/2 request failed: {e}"))?
    } else {
        let io = TokioIo::new(tcp);
        let (mut sender, conn) = hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
            .await
            .map_err(|e| format!("HTTP/2 (h2c) handshake failed: {e}"))?;

        tokio::spawn(async move {
            let _ = conn.await;
        });

        timeout(REQUEST_TIMEOUT, sender.send_request(req))
            .await
            .map_err(|_| "gRPC request timed out".to_string())?
            .map_err(|e| format!("gRPC HTTP/2 request failed: {e}"))?
    };

    let http_status = resp.status().as_u16();
    let mut headers = Vec::new();
    for (k, v) in resp.headers() {
        if let Ok(val) = v.to_str() {
            headers.push((k.as_str().to_string(), val.to_string()));
        }
    }

    let collected = timeout(REQUEST_TIMEOUT, resp.into_body().collect())
        .await
        .map_err(|_| "Reading gRPC response timed out".to_string())?
        .map_err(|e| format!("Failed reading gRPC response: {e}"))?;

    let mut trailers = Vec::new();
    if let Some(tmap) = collected.trailers() {
        for (k, v) in tmap {
            if let Ok(val) = v.to_str() {
                trailers.push((k.as_str().to_string(), val.to_string()));
            }
        }
    }

    let find_meta = |key: &str| -> Option<String> {
        trailers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .or_else(|| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)))
            .map(|(_, v)| v.clone())
    };

    let grpc_status = find_meta("grpc-status")
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(if http_status == 200 { 0 } else { 2 });
    let grpc_message = find_meta("grpc-message")
        .map(|s| percent_decode(&s))
        .unwrap_or_default();

    let raw_bytes = collected.to_bytes();
    if raw_bytes.len() > MAX_RESPONSE_BYTES {
        return Err("gRPC response exceeds 2 MB limit".to_string());
    }
    let payload = if raw_bytes.is_empty() {
        Vec::new()
    } else {
        decode_grpc_frame(&raw_bytes)?
    };

    Ok(RawGrpcReply {
        http_status,
        grpc_status,
        grpc_message,
        headers,
        trailers,
        payload,
    })
}

async fn call_reflection(
    host: &str,
    port: u16,
    tls: bool,
    metadata: &[(HeaderName, HeaderValue)],
    req_msg: ServerReflectionRequest,
    use_alpha: &mut bool,
) -> Result<ServerReflectionResponse, String> {
    let encoded = req_msg.encode_to_vec();
    let path = if *use_alpha {
        "/grpc.reflection.v1alpha.ServerReflection/ServerReflectionInfo"
    } else {
        "/grpc.reflection.v1.ServerReflection/ServerReflectionInfo"
    };

    let mut reply = send_grpc_unary(host, port, tls, path, metadata, &encoded).await?;
    if !*use_alpha && reply.grpc_status == 12 {
        // Fallback to v1alpha reflection
        *use_alpha = true;
        reply = send_grpc_unary(
            host,
            port,
            tls,
            "/grpc.reflection.v1alpha.ServerReflection/ServerReflectionInfo",
            metadata,
            &encoded,
        )
        .await?;
    }

    if reply.grpc_status != 0 {
        return Err(format!(
            "gRPC Server Reflection error ({} {}): {}",
            reply.grpc_status,
            grpc_status_name(reply.grpc_status),
            if reply.grpc_message.is_empty() {
                "Server mungkin tidak mengaktifkan gRPC Server Reflection — coba paste file .proto secara manual."
            } else {
                reply.grpc_message.as_str()
            }
        ));
    }

    let decoded = ServerReflectionResponse::decode(reply.payload.as_slice())
        .map_err(|e| format!("Failed decoding reflection response: {e}"))?;
    if let Some(reflection_response::MessageResponse::ErrorResponse(err)) = &decoded.message_response
    {
        return Err(format!(
            "Reflection error ({}): {}",
            err.error_code, err.error_message
        ));
    }
    Ok(decoded)
}

async fn fetch_reflection_pool(
    host: &str,
    port: u16,
    tls: bool,
    metadata: &[(HeaderName, HeaderValue)],
    target_symbol: Option<&str>,
) -> Result<DescriptorPool, String> {
    let mut use_alpha = false;
    let symbols: Vec<String> = if let Some(sym) = target_symbol {
        vec![sym.to_string()]
    } else {
        let list_req = ServerReflectionRequest {
            host: host.to_string(),
            message_request: Some(reflection_request::MessageRequest::ListServices(
                String::new(),
            )),
        };
        let list_resp = call_reflection(host, port, tls, metadata, list_req, &mut use_alpha).await?;
        match list_resp.message_response {
            Some(reflection_response::MessageResponse::ListServicesResponse(r)) => r
                .service
                .into_iter()
                .map(|s| s.name)
                .filter(|n| !n.starts_with("grpc.reflection."))
                .collect(),
            _ => return Err("Server Reflection tidak mengembalikan daftar service".to_string()),
        }
    };

    if symbols.is_empty() {
        return Err("Tidak ada gRPC service ditemukan melalui Server Reflection".to_string());
    }

    let mut raw_files: HashMap<String, prost_reflect::prost_types::FileDescriptorProto> =
        HashMap::new();
    let mut pending_files: Vec<String> = Vec::new();
    let mut fetched_files: HashSet<String> = HashSet::new();

    for sym in symbols {
        let req = ServerReflectionRequest {
            host: host.to_string(),
            message_request: Some(reflection_request::MessageRequest::FileContainingSymbol(sym)),
        };
        if let Ok(resp) = call_reflection(host, port, tls, metadata, req, &mut use_alpha).await {
            if let Some(reflection_response::MessageResponse::FileDescriptorResponse(fdr)) =
                resp.message_response
            {
                for bytes in fdr.file_descriptor_proto {
                    if let Ok(fdp) =
                        prost_reflect::prost_types::FileDescriptorProto::decode(bytes.as_slice())
                    {
                        let name = fdp.name.clone().unwrap_or_default();
                        for dep in &fdp.dependency {
                            if !fetched_files.contains(dep) && !raw_files.contains_key(dep) {
                                pending_files.push(dep.clone());
                            }
                        }
                        if !name.is_empty() {
                            fetched_files.insert(name.clone());
                            raw_files.insert(name, fdp);
                        }
                    }
                }
            }
        }
        if raw_files.len() >= MAX_REFLECT_FILES {
            break;
        }
    }

    // Resolve transitive dependencies
    while let Some(dep_name) = pending_files.pop() {
        if raw_files.len() >= MAX_REFLECT_FILES {
            break;
        }
        if fetched_files.contains(&dep_name) {
            continue;
        }
        fetched_files.insert(dep_name.clone());
        let req = ServerReflectionRequest {
            host: host.to_string(),
            message_request: Some(reflection_request::MessageRequest::FileByFilename(dep_name)),
        };
        if let Ok(resp) = call_reflection(host, port, tls, metadata, req, &mut use_alpha).await {
            if let Some(reflection_response::MessageResponse::FileDescriptorResponse(fdr)) =
                resp.message_response
            {
                for bytes in fdr.file_descriptor_proto {
                    if let Ok(fdp) =
                        prost_reflect::prost_types::FileDescriptorProto::decode(bytes.as_slice())
                    {
                        let name = fdp.name.clone().unwrap_or_default();
                        for sub_dep in &fdp.dependency {
                            if !fetched_files.contains(sub_dep) && !raw_files.contains_key(sub_dep)
                            {
                                pending_files.push(sub_dep.clone());
                            }
                        }
                        if !name.is_empty() {
                            raw_files.insert(name, fdp);
                        }
                    }
                }
            }
        }
    }

    let fds = prost_reflect::prost_types::FileDescriptorSet {
        file: raw_files.into_values().collect(),
    };
    DescriptorPool::from_file_descriptor_set(fds)
        .map_err(|e| format!("Gagal membangun DescriptorPool dari Reflection: {e}"))
}

fn compile_inline_proto(proto_src: &str) -> Result<DescriptorPool, String> {
    if proto_src.len() > MAX_PROTO_BYTES {
        return Err("File .proto terlalu besar (maks 512 KB)".to_string());
    }
    let resolver = InlineProtoResolver {
        source: proto_src.to_string(),
        google: GoogleFileResolver::new(),
    };
    let mut compiler = protox::Compiler::with_file_resolver(resolver);
    compiler.include_source_info(false);
    compiler
        .open_file("input.proto")
        .map_err(|e| format!("Gagal compile .proto: {e}"))?;
    let fds = compiler.file_descriptor_set();
    let encoded = fds.encode_to_vec();
    DescriptorPool::decode(encoded.as_slice())
        .map_err(|e| format!("Gagal memuat DescriptorPool: {e}"))
}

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
    State(state): State<AppState>,
    req_headers: HeaderMap,
    Json(payload): Json<GrpcReflectRequest>,
) -> Result<Json<GrpcReflectResponse>, (StatusCode, Json<ProxyError>)> {
    let client_ip = extract_client_ip(&req_headers);
    check_rate_limit(&state.proxy_rate_limiter, &client_ip).await?;

    if let Some(ref proto_src) = payload.proto {
        if !proto_src.trim().is_empty() {
            let pool = compile_inline_proto(proto_src).map_err(bad_req)?;
            let services = list_services_from_pool(&pool);
            if services.is_empty() {
                return Err(bad_req(
                    "Tidak ada blok `service { ... }` ditemukan pada file .proto",
                ));
            }
            return Ok(Json(GrpcReflectResponse {
                source: "proto",
                services,
            }));
        }
    }

    let (host, port, tls) = parse_target(&payload.target, payload.tls).map_err(bad_req)?;
    let metadata = sanitize_metadata(&payload.metadata).map_err(bad_req)?;
    let pool = fetch_reflection_pool(&host, port, tls, &metadata, None)
        .await
        .map_err(bad_gateway)?;

    let services = list_services_from_pool(&pool);
    Ok(Json(GrpcReflectResponse {
        source: "reflection",
        services,
    }))
}

pub async fn grpc_invoke(
    State(state): State<AppState>,
    req_headers: HeaderMap,
    Json(payload): Json<GrpcInvokeRequest>,
) -> Result<Json<GrpcInvokeResponse>, (StatusCode, Json<ProxyError>)> {
    let client_ip = extract_client_ip(&req_headers);
    check_rate_limit(&state.proxy_rate_limiter, &client_ip).await?;

    let (host, port, tls) = parse_target(&payload.target, payload.tls).map_err(bad_req)?;
    let service_name = payload.service.trim().trim_start_matches('/');
    let method_name = payload.method.trim().trim_start_matches('/');
    if service_name.is_empty() || method_name.is_empty() {
        return Err(bad_req("Service dan Method gRPC wajib dipilih".to_string()));
    }

    let metadata = sanitize_metadata(&payload.metadata).map_err(bad_req)?;

    let pool = if let Some(ref proto_src) = payload.proto {
        if !proto_src.trim().is_empty() {
            compile_inline_proto(proto_src).map_err(bad_req)?
        } else {
            fetch_reflection_pool(&host, port, tls, &metadata, Some(service_name))
                .await
                .map_err(bad_gateway)?
        }
    } else {
        fetch_reflection_pool(&host, port, tls, &metadata, Some(service_name))
            .await
            .map_err(bad_gateway)?
    };

    let svc = pool
        .get_service_by_name(service_name)
        .ok_or_else(|| bad_req(format!("Service '{service_name}' tidak ditemukan di schema")))?;
    let method = svc
        .methods()
        .find(|m| m.name() == method_name)
        .ok_or_else(|| {
            bad_req(format!(
                "Method '{method_name}' tidak ditemukan di service '{service_name}'"
            ))
        })?;

    if method.is_client_streaming() || method.is_server_streaming() {
        return Err(bad_req(format!(
            "Method '{method_name}' adalah streaming RPC. Saat ini gRPC client mendukung Unary RPC."
        )));
    }

    let body_val = match &payload.body {
        Value::Null => Value::Object(Map::new()),
        Value::String(s) if s.trim().is_empty() => Value::Object(Map::new()),
        Value::String(s) => serde_json::from_str::<Value>(s)
            .map_err(|e| bad_req(format!("Request body bukan JSON valid: {e}")))?,
        other => other.clone(),
    };

    let body_json = body_val.to_string();
    let mut deserializer = serde_json::Deserializer::from_str(&body_json);
    let dynamic_req = DynamicMessage::deserialize(method.input(), &mut deserializer)
        .map_err(|e| bad_req(format!("Request JSON tidak cocok dengan schema {}: {e}", method.input().full_name())))?;

    let encoded_req = dynamic_req.encode_to_vec();
    let path = format!("/{}/{}", svc.full_name(), method.name());

    let start = Instant::now();
    let reply = send_grpc_unary(&host, port, tls, &path, &metadata, &encoded_req)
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
        let pool = compile_inline_proto(src).unwrap();
        let svcs = list_services_from_pool(&pool);
        assert_eq!(svcs.len(), 1);
        assert_eq!(svcs[0].name, "demo.Greeter");
        assert_eq!(svcs[0].methods.len(), 1);
        assert_eq!(svcs[0].methods[0].full_method, "/demo.Greeter/SayHello");
        assert_eq!(svcs[0].methods[0].sample_request["name"], "");
        assert_eq!(svcs[0].methods[0].sample_request["age"], 0);
    }
}
