use std::time::Duration;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
pub const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(8);
pub const MAX_REDIRECT_HOPS: usize = 6;
pub const INSPECT_USER_AGENT: &str = "idebox-api-inspector/0.1";
pub const DNS_INSPECT_PORT: u16 = 443;
pub const DEFAULT_HTTPS_PORT: u16 = 443;

pub const SECURITY_HEADERS: &[&str] = &[
    "strict-transport-security",
    "content-security-policy",
    "x-content-type-options",
    "x-frame-options",
    "referrer-policy",
    "permissions-policy",
];
