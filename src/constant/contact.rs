use std::time::Duration;

pub const RATE_LIMIT_MAX_REQUESTS: usize = 5;
pub const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(15 * 60);
pub const TELEGRAM_TIMEOUT: Duration = Duration::from_secs(10);
