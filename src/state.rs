use std::{
    sync::Arc,
    time::Instant,
};
use tokio::sync::RwLock;

use crate::{
    config::AppConfig,
    infrastructure::database::DbPool,
    infrastructure::storage::{settings::{MediaStorageConfig, RuntimeMediaConfig}, CachedAccessToken},
    model::news::NewsCacheEntry,
    infrastructure::rate_limit::{self, RateLimiter},
};

#[derive(Clone)]
pub struct AppState {
    pub db: DbPool,
    pub started_at: Instant,
    pub public_base_url: String,
    pub max_upload_bytes: usize,
    pub max_image_bytes: usize,
    pub max_daily_uploads_per_user: i64,
    pub news_cache: Arc<RwLock<Option<NewsCacheEntry>>>,
    pub contact_rate_limiter: RateLimiter,
    pub login_rate_limiter: RateLimiter,
    pub proxy_rate_limiter: RateLimiter,
    pub playground_rate_limiter: RateLimiter,
    pub vps_rate_limiter: RateLimiter,
    pub telegram_bot_token: Option<String>,
    pub telegram_chat_id: Option<String>,
    pub admin_token: Option<String>,
    pub admin_allowed_origins: Vec<String>,
    pub app_allowed_origins: Vec<String>,
    pub google_oauth_client_id: Option<String>,
    pub local_auth_enabled: bool,
    pub media_config: Arc<RwLock<RuntimeMediaConfig>>,
    pub media_env_config: MediaStorageConfig,
    pub media_config_key: Option<[u8; 32]>,
    pub drive_token_cache: Arc<RwLock<Option<CachedAccessToken>>>,
    pub vps_snapshot_path: String,
}

impl AppState {
    pub fn from_config(db: DbPool, config: AppConfig) -> Self {
        let media_env_config = MediaStorageConfig {
            drive: config.drive_config.clone(),
            minio: config.minio_config.clone(),
        };
        let media_config = RuntimeMediaConfig::from_env(media_env_config.clone());
        Self {
            db,
            started_at: Instant::now(),
            public_base_url: config.public_base_url,
            max_upload_bytes: config.max_upload_bytes,
            max_image_bytes: config.max_image_bytes,
            max_daily_uploads_per_user: config.max_daily_uploads_per_user,
            news_cache: Arc::new(RwLock::new(None)),
            contact_rate_limiter: rate_limit::new_limiter(),
            login_rate_limiter: rate_limit::new_limiter(),
            proxy_rate_limiter: rate_limit::new_limiter(),
            playground_rate_limiter: rate_limit::new_limiter(),
            vps_rate_limiter: rate_limit::new_limiter(),
            telegram_bot_token: config.telegram_bot_token,
            telegram_chat_id: config.telegram_chat_id,
            admin_token: config.admin_token,
            admin_allowed_origins: config.admin_allowed_origins,
            app_allowed_origins: config.app_allowed_origins,
            google_oauth_client_id: config.google_oauth_client_id,
            local_auth_enabled: config.local_auth_enabled,
            media_config: Arc::new(RwLock::new(media_config)),
            media_env_config,
            media_config_key: config.media_config_key,
            drive_token_cache: Arc::new(RwLock::new(None)),
            vps_snapshot_path: config.vps_snapshot_path,
        }
    }
}
