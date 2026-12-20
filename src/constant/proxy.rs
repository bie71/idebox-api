use std::time::Duration;

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
pub const MAX_REDIRECTS: usize = 6;
pub const MAX_REQUEST_BODY_BYTES: usize = 10 * 1024 * 1024; // 10 MB
pub const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024; // 2 MB
pub const DEFAULT_USER_AGENT: &str = "idebox-http-client/1.0";

pub const BLOCKED_REQ_HEADERS: &[&str] = &[
    "host",
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailers",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "x-forwarded-for",
    "x-real-ip",
    "cf-connecting-ip",
];

pub const REDIRECT_STATUS_CODES: &[u16] = &[301, 302, 303, 307, 308];
