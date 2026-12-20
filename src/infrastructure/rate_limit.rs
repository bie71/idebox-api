use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

pub type RateLimiter = Arc<Mutex<HashMap<String, Vec<Instant>>>>;

pub fn new_limiter() -> RateLimiter {
    Arc::new(Mutex::new(HashMap::new()))
}

const CLEANUP_THRESHOLD: usize = 2000;
const CLEANUP_WINDOW: Duration = Duration::from_secs(3600);

/// Sliding-window rate limit. Returns `true` when request is allowed.
pub async fn allow(
    limiter: &RateLimiter,
    key: &str,
    window: Duration,
    max_requests: usize,
) -> bool {
    allow_with_cooldown(limiter, key, window, max_requests, None)
        .await
        .is_ok()
}

/// Sliding-window rate limit with optional minimum gap between requests.
/// Returns the user-facing error message when denied.
pub async fn allow_with_cooldown(
    limiter: &RateLimiter,
    key: &str,
    window: Duration,
    max_requests: usize,
    cooldown: Option<Duration>,
) -> Result<(), &'static str> {
    let mut map = limiter.lock().await;
    let now = Instant::now();

    if map.len() > CLEANUP_THRESHOLD {
        let cleanup_window = window.max(CLEANUP_WINDOW);
        map.retain(|_, ts| {
            ts.retain(|t| now.duration_since(*t) < cleanup_window);
            !ts.is_empty()
        });
    }

    let entry = map.entry(key.to_string()).or_default();
    entry.retain(|t| now.duration_since(*t) < window);

    if let (Some(cd), Some(last)) = (cooldown, entry.last()) {
        if now.duration_since(*last) < cd {
            return Err("Terlalu cepat! Mohon tunggu beberapa detik sebelum mengirim lagi.");
        }
    }

    if entry.len() >= max_requests {
        return Err("Batas aktivitas tercapai. Coba lagi beberapa saat lagi.");
    }

    entry.push(now);
    Ok(())
}

/// Sliding-window rate limit returning a standard `ApiError` tuple.
pub async fn check(
    limiter: &RateLimiter,
    key: &str,
    window: Duration,
    max_requests: usize,
    message: impl Into<String>,
) -> Result<(), (axum::http::StatusCode, axum::Json<crate::model::error::ApiError>)> {
    if allow(limiter, key, window, max_requests).await {
        Ok(())
    } else {
        Err(crate::model::error::api_err(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            message,
        ))
    }
}

pub const OUTBOUND_WINDOW: Duration = Duration::from_secs(60);
pub const OUTBOUND_MAX_REQUESTS: usize = 30;

/// Shared outbound HTTP/gRPC proxy rate limit (same limiter bucket).
pub async fn check_outbound(
    limiter: &RateLimiter,
    key: &str,
) -> Result<(), (axum::http::StatusCode, axum::Json<crate::model::error::ApiError>)> {
    check(
        limiter,
        key,
        OUTBOUND_WINDOW,
        OUTBOUND_MAX_REQUESTS,
        format!(
            "Rate limit exceeded: max {OUTBOUND_MAX_REQUESTS} proxy requests per {}s.",
            OUTBOUND_WINDOW.as_secs()
        ),
    )
    .await
}
