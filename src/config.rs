use axum::http::HeaderValue;

use crate::media::{minio::MinioConfig, settings::derive_key, DriveConfig};

#[derive(Clone)]
pub struct AppConfig {
    pub port: u16,
    pub database_url: String,
    pub public_base_url: String,
    pub max_upload_bytes: usize,
    pub max_image_bytes: usize,
    pub max_daily_uploads_per_user: i64,
    pub admin_username: Option<String>,
    pub admin_password: Option<String>,
    pub telegram_bot_token: Option<String>,
    pub telegram_chat_id: Option<String>,
    pub admin_token: Option<String>,
    pub admin_allowed_origins: Vec<String>,
    pub app_allowed_origins: Vec<String>,
    pub google_oauth_client_id: Option<String>,
    pub local_auth_enabled: bool,
    pub drive_config: Option<DriveConfig>,
    pub minio_config: Option<MinioConfig>,
    pub media_config_key: Option<[u8; 32]>,
    pub vps_snapshot_path: String,
}

impl AppConfig {
    pub fn from_env() -> Self {
        let port: u16 = std::env::var("PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3100);
        let database_url = std::env::var("DATABASE_URL")
            .expect("DATABASE_URL environment variable must be set (e.g. postgres://user:pass@host:5432/idebox)");
        let public_base_url = std::env::var("PUBLIC_BASE_URL")
            .unwrap_or_else(|_| "https://api.idebox.my.id".to_string())
            .trim_end_matches('/')
            .to_string();

        let max_upload_mb: usize = non_empty_env("MAX_UPLOAD_MB")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(25)
            .clamp(1, 1024);
        let max_upload_bytes = max_upload_mb * 1024 * 1024;
        let max_image_bytes: usize = non_empty_env("MAX_IMAGE_BYTES")
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(5 * 1024 * 1024);
        let max_daily_uploads_per_user: i64 = non_empty_env("MAX_DAILY_UPLOADS_PER_USER")
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(20);

        let drive_config = match (
            non_empty_env("GDRIVE_CLIENT_ID"),
            non_empty_env("GDRIVE_CLIENT_SECRET"),
            non_empty_env("GDRIVE_REFRESH_TOKEN"),
        ) {
            (Some(client_id), Some(client_secret), Some(refresh_token)) => {
                tracing::info!(
                    "Google Drive media storage enabled (max upload: {} MB)",
                    max_upload_mb
                );
                Some(DriveConfig {
                    client_id,
                    client_secret,
                    refresh_token,
                    folder_id: non_empty_env("GDRIVE_FOLDER_ID"),
                    playground_folder_id: non_empty_env("GDRIVE_PLAYGROUND_FOLDER_ID"),
                    inbox_folder_id: non_empty_env("GDRIVE_INBOX_FOLDER_ID"),
                    max_upload_bytes,
                })
            }
            _ => None,
        };

        let minio_endpoint = non_empty_env("MINIO_ENDPOINT");
        let minio_access_key = non_empty_env("MINIO_ACCESS_KEY");
        let minio_secret_key = non_empty_env("MINIO_SECRET_KEY");
        let minio_partial = minio_endpoint.is_some()
            || minio_access_key.is_some()
            || minio_secret_key.is_some();
        let minio_config = match (
            minio_endpoint,
            minio_access_key,
            minio_secret_key,
        ) {
            (Some(endpoint), Some(access_key), Some(secret_key)) => {
                let bucket =
                    non_empty_env("MINIO_BUCKET").unwrap_or_else(|| "idebox-media".to_string());
                let region =
                    non_empty_env("MINIO_REGION").unwrap_or_else(|| "us-east-1".to_string());
                tracing::info!(
                    "MinIO media storage enabled (endpoint: {}, bucket: {}, max upload: {} MB)",
                    endpoint,
                    bucket,
                    max_upload_mb
                );
                if drive_config.is_some() {
                    tracing::warn!(
                        "MinIO dan Google Drive sama-sama dikonfigurasi: MinIO dipakai untuk upload, daftar, dan streaming media."
                    );
                }
                let inbox_prefix = crate::media::normalize_inbox_prefix(
                    non_empty_env("MINIO_INBOX_PREFIX").as_deref().unwrap_or("inbox/"),
                )
                .unwrap_or_else(|e| {
                    tracing::warn!("MINIO_INBOX_PREFIX tidak valid ({}), memakai 'inbox/'", e);
                    "inbox/".to_string()
                });
                Some(MinioConfig {
                    endpoint,
                    access_key,
                    secret_key,
                    bucket,
                    region,
                    inbox_prefix,
                    max_upload_bytes,
                })
            }
            _ => {
                if minio_partial {
                    tracing::warn!(
                        "Konfigurasi MinIO tidak lengkap: isi MINIO_ENDPOINT, MINIO_ACCESS_KEY, dan MINIO_SECRET_KEY. MinIO dinonaktifkan."
                    );
                }
                None
            }
        };

        let admin_token = non_empty_env("ADMIN_TOKEN");
        let media_config_key = derive_key(
            non_empty_env("MEDIA_CONFIG_KEY").as_deref().or(admin_token.as_deref()),
        );

        let local_auth_enabled = non_empty_env("LOCAL_AUTH_ENABLED")
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
            .unwrap_or(false);
        if local_auth_enabled {
            tracing::warn!(
                "LOCAL_AUTH_ENABLED aktif: registrasi/login email+password tanpa Google tersedia. Jangan aktifkan di production."
            );
        }

        Self {
            port,
            database_url,
            public_base_url,
            max_upload_bytes,
            max_image_bytes,
            max_daily_uploads_per_user,
            admin_username: non_empty_env("ADMIN_USERNAME"),
            admin_password: non_empty_env("ADMIN_PASSWORD"),
            telegram_bot_token: non_empty_env("TELEGRAM_BOT_TOKEN"),
            telegram_chat_id: non_empty_env("TELEGRAM_CHAT_ID"),
            admin_token,
            admin_allowed_origins: parse_origin_list(
                "ADMIN_ALLOWED_ORIGINS",
                &["https://www.idebox.my.id", "https://idebox.my.id"],
            ),
            app_allowed_origins: parse_origin_list(
                "ALLOWED_ORIGINS",
                &[
                    "https://www.idebox.my.id",
                    "https://idebox.my.id",
                    "https://playground.idebox.my.id",
                    "https://mock.idebox.my.id",
                ],
            ),
            google_oauth_client_id: non_empty_env("GOOGLE_OAUTH_CLIENT_ID")
                .or_else(|| non_empty_env("GDRIVE_CLIENT_ID")),
            local_auth_enabled,
            drive_config,
            minio_config,
            media_config_key,
            vps_snapshot_path: non_empty_env("VPS_SNAPSHOT_PATH")
                .unwrap_or_else(|| "/etc/idebox-metrics/vps-snapshot.json".to_string()),
        }
    }

    pub fn cors_header_values(&self) -> Vec<HeaderValue> {
        self.app_allowed_origins
            .iter()
            .chain(self.admin_allowed_origins.iter())
            .filter_map(|o| HeaderValue::from_str(o).ok())
            .collect()
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn parse_origin_list(env_key: &str, defaults: &[&str]) -> Vec<String> {
    let mut items: Vec<String> = defaults.iter().map(|s| (*s).to_string()).collect();
    if let Some(extra) = non_empty_env(env_key) {
        for raw in extra.split(',') {
            let trimmed = raw.trim().trim_end_matches('/').to_string();
            if !trimmed.is_empty() && !items.iter().any(|x| x.eq_ignore_ascii_case(&trimmed)) {
                items.push(trimmed);
            }
        }
    }
    items
}
