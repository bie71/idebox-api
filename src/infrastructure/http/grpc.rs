use bytes::{BufMut, Bytes, BytesMut};
use flate2::read::GzDecoder;
use http_body_util::{BodyExt, Full};
use hyper::{
    header::{HeaderName, HeaderValue},
    Method, Request,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use prost::Message;
use prost_reflect::DescriptorPool;
use protox::file::{File, FileResolver, GoogleFileResolver};
use rustls::pki_types::ServerName;
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    net::SocketAddr,
    sync::Arc,
};
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::TlsConnector;

use crate::{
    constant::grpc::{
        BLOCKED_METADATA, CONNECT_TIMEOUT, GRPC_USER_AGENT, MAX_PROTO_BYTES,
        MAX_REFLECT_FILES, MAX_RESPONSE_BYTES, REFLECTION_V1ALPHA_PATH, REFLECTION_V1_PATH,
        REQUEST_TIMEOUT,
    },
    helper::ssrf::resolve_public_ips,
};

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

pub fn percent_decode(input: &str) -> String {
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

pub fn parse_target(raw: &str, tls_flag: bool) -> Result<(String, u16, bool), String> {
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

pub fn sanitize_metadata(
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

pub struct RawGrpcReply {
    pub http_status: u16,
    pub grpc_status: i32,
    pub grpc_message: String,
    pub headers: Vec<(String, String)>,
    pub trailers: Vec<(String, String)>,
    pub payload: Vec<u8>,
}

pub async fn send_grpc_unary(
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
        .header("user-agent", GRPC_USER_AGENT);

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
        REFLECTION_V1ALPHA_PATH
    } else {
        REFLECTION_V1_PATH
    };

    let mut reply = send_grpc_unary(host, port, tls, path, metadata, &encoded).await?;
    if !*use_alpha && reply.grpc_status == 12 {
        // Fallback to v1alpha reflection
        *use_alpha = true;
        reply = send_grpc_unary(
            host,
            port,
            tls,
            REFLECTION_V1ALPHA_PATH,
            metadata,
            &encoded,
        )
        .await?;
    }

    if reply.grpc_status != 0 {
        return Err(format!(
            "gRPC Server Reflection error ({} {}): {}",
            reply.grpc_status,
            crate::constant::grpc::grpc_status_name(reply.grpc_status),
            if reply.grpc_message.is_empty() {
                "Server mungkin tidak mengaktifkan gRPC Server Reflection — coba paste file .proto secara manual."
            } else {
                reply.grpc_message.as_str()
            }
        ));
    }

    let decoded = ServerReflectionResponse::decode(reply.payload.as_slice())
        .map_err(|e| format!("Failed decoding reflection response: {e}"))?;
    if let Some(reflection_response::MessageResponse::ErrorResponse(err)) =
        &decoded.message_response
    {
        return Err(format!(
            "Reflection error ({}): {}",
            err.error_code, err.error_message
        ));
    }
    Ok(decoded)
}

pub async fn fetch_reflection_pool(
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

pub fn compile_inline_proto(proto_src: &str) -> Result<DescriptorPool, String> {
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
