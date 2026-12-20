use std::time::Duration;

pub const SESSION_TTL_DAYS: i64 = 7;
pub const LOGIN_RATE_LIMIT_MAX: usize = 10;
pub const LOGIN_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(15 * 60);

pub const USERNAME_MIN_LEN: usize = 3;
pub const USERNAME_MAX_LEN: usize = 32;
pub const PASSWORD_MIN_LEN: usize = 6;
pub const PASSWORD_MAX_LEN: usize = 128;

pub const LIST_USERS_DEFAULT_LIMIT: i64 = 50;
pub const LIST_USERS_MAX_LIMIT: i64 = 100;
