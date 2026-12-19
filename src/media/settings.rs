use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::Row;

use crate::{
    error::{api_err, ApiError},
    helpers::client_ip,
    AppState,
};

use super::{minio::MinioConfig, DriveConfig};

const CONFIG_KEY: &str = "media_storage";

#[derive(Clone, Default)]
pub struct MediaStorageConfig {
    pub drive: Option<DriveConfig>,
    pub minio: Option<MinioConfig>,
}

#[derive(Clone)]
pub struct RuntimeMediaConfig {
    pub storage: MediaStorageConfig,
    pub source: &'static str,
    pub updated_by: Option<String>,
    pub updated_at: Option<String>,
}

impl RuntimeMediaConfig {
    pub fn from_env(storage: MediaStorageConfig) -> Self {
        let source = if storage.drive.is_some() || storage.minio.is_some() {
            "env"
        } else {
            "none"
        };
        Self {
            storage,
            source,
            updated_by: None,
            updated_at: None,
        }
    }

    pub fn active_backend(&self) -> Option<&'static str> {
        if self.storage.minio.is_some() {
            Some("minio")
        } else if self.storage.drive.is_some() {
            Some("google_drive")
        } else {
            None
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredMinioConfig {
    endpoint: String,
    access_key: String,
    secret_key: String,
    bucket: String,
    region: String,
    #[serde(default)]
    inbox_prefix: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredDriveConfig {
    client_id: String,
    client_secret: String,
    refresh_token: String,
    folder_id: Option<String>,
    playground_folder_id: Option<String>,
    #[serde(default)]
    inbox_folder_id: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct StoredMediaConfig {
    minio: Option<StoredMinioConfig>,
    google_drive: Option<StoredDriveConfig>,
}

impl StoredMediaConfig {
    fn into_storage(self, max_upload_bytes: usize) -> MediaStorageConfig {
        MediaStorageConfig {
            minio: self.minio.map(|cfg| MinioConfig {
                endpoint: cfg.endpoint,
                access_key: cfg.access_key,
                secret_key: cfg.secret_key,
                bucket: cfg.bucket,
                region: cfg.region,
                inbox_prefix: super::normalize_inbox_prefix(
                    cfg.inbox_prefix.as_deref().unwrap_or("inbox/"),
                )
                .unwrap_or_else(|_| "inbox/".to_string()),
                max_upload_bytes,
            }),
            drive: self.google_drive.map(|cfg| DriveConfig {
                client_id: cfg.client_id,
                client_secret: cfg.client_secret,
                refresh_token: cfg.refresh_token,
                folder_id: cfg.folder_id,
                playground_folder_id: cfg.playground_folder_id,
                inbox_folder_id: cfg.inbox_folder_id,
                max_upload_bytes,
            }),
        }
    }
}

#[derive(Deserialize)]
pub struct MediaConfigPayload {
    #[serde(default)]
    pub minio: Option<MinioConfigPayload>,
    #[serde(default)]
    pub google_drive: Option<DriveConfigPayload>,
}

#[derive(Deserialize)]
pub struct MinioConfigPayload {
    #[serde(default)]
    pub enabled: bool,
    pub endpoint: Option<String>,
    pub access_key: Option<String>,
    pub secret_key: Option<String>,
    pub bucket: Option<String>,
    pub region: Option<String>,
    pub inbox_prefix: Option<String>,
}

#[derive(Deserialize)]
pub struct DriveConfigPayload {
    #[serde(default)]
    pub enabled: bool,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub refresh_token: Option<String>,
    pub folder_id: Option<String>,
    pub playground_folder_id: Option<String>,
    pub inbox_folder_id: Option<String>,
}

pub fn derive_key(secret: Option<&str>) -> Option<[u8; 32]> {
    let secret = secret?.trim();
    if secret.is_empty() {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(b"idebox-media-config-v1\0");
    hasher.update(secret.as_bytes());
    let digest = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&digest);
    Some(key)
}

fn encrypt_config(key: &[u8; 32], plaintext: &[u8]) -> Result<String, String> {
    let unbound = UnboundKey::new(&AES_256_GCM, key).map_err(|_| "Gagal membuat kunci enkripsi.".to_string())?;
    let sealing_key = LessSafeKey::new(unbound);
    let mut nonce_bytes = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce_bytes)
        .map_err(|_| "Gagal membuat nonce enkripsi.".to_string())?;
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let mut in_out = plaintext.to_vec();
    sealing_key
        .seal_in_place_append_tag(nonce, Aad::empty(), &mut in_out)
        .map_err(|_| "Gagal mengenkripsi konfigurasi media.".to_string())?;
    Ok(format!("v1:{}:{}", hex::encode(nonce_bytes), hex::encode(in_out)))
}

fn decrypt_config(key: &[u8; 32], encoded: &str) -> Result<Vec<u8>, String> {
    let mut parts = encoded.split(':');
    let (Some("v1"), Some(nonce_hex), Some(data_hex), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("Format ciphertext media config tidak valid.".to_string());
    };
    let nonce_vec = hex::decode(nonce_hex).map_err(|_| "Nonce media config tidak valid.".to_string())?;
    let mut data = hex::decode(data_hex).map_err(|_| "Data media config tidak valid.".to_string())?;
    if nonce_vec.len() != NONCE_LEN {
        return Err("Panjang nonce media config tidak valid.".to_string());
    }
    let mut nonce_bytes = [0u8; NONCE_LEN];
    nonce_bytes.copy_from_slice(&nonce_vec);
    let unbound = UnboundKey::new(&AES_256_GCM, key).map_err(|_| "Gagal membuat kunci dekripsi.".to_string())?;
    let opening_key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let plain = opening_key
        .open_in_place(nonce, Aad::empty(), &mut data)
        .map_err(|_| "Gagal mendekripsi konfigurasi media.".to_string())?;
    Ok(plain.to_vec())
}

fn keep_or_required(input: Option<String>, existing: Option<&str>, label: &str) -> Result<String, String> {
    let candidate = input.unwrap_or_default().trim().to_string();
    if candidate.is_empty() {
        if let Some(value) = existing {
            return Ok(value.to_string());
        }
        return Err(format!("{label} wajib diisi."));
    }
    validate_secret_value(&candidate, label)?;
    Ok(candidate)
}

fn validate_secret_value(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > 4096 {
        return Err(format!("{label} panjangnya harus 1-4096 karakter."));
    }
    if value.chars().any(|c| c.is_control()) {
        return Err(format!("{label} mengandung karakter kontrol yang tidak valid."));
    }
    Ok(())
}

fn validate_identifier(value: &str, label: &str, max_len: usize, allow_dot: bool) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > max_len {
        return Err(format!("{label} harus berupa string 1-{max_len} karakter."));
    }
    let valid = trimmed.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || (allow_dot && c == '.')
    });
    if !valid {
        return Err(format!("{label} hanya boleh berisi huruf, angka, '-', '_'{} .", if allow_dot { "," } else { "" }));
    }
    Ok(trimmed.to_string())
}

fn validate_optional_identifier(value: Option<String>, label: &str, max_len: usize) -> Result<Option<String>, String> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                validate_identifier(trimmed, label, max_len, true).map(Some)
            }
        }
    }
}

fn validate_minio_endpoint(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 512 {
        return Err("MINIO_ENDPOINT wajib diisi (maks 512 karakter).".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("MINIO_ENDPOINT tidak boleh mengandung spasi atau karakter kontrol.".to_string());
    }
    let url = url::Url::parse(trimmed).map_err(|e| format!("MINIO_ENDPOINT tidak valid: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("MINIO_ENDPOINT harus menggunakan http atau https.".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("MINIO_ENDPOINT tidak boleh berisi username/password.".to_string());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("MINIO_ENDPOINT tidak boleh memiliki query atau fragment.".to_string());
    }
    let host = url.host_str().ok_or_else(|| "MINIO_ENDPOINT tidak memiliki host.".to_string())?;
    let lowered = host
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if lowered.is_empty() || lowered.contains('%') {
        return Err("Host MINIO_ENDPOINT tidak valid.".to_string());
    }
    let blocked_hosts = [
        "metadata.google.internal",
        "metadata",
        "metadata.tencentyun.com",
        "metadata.azure.com",
        "169.254.169.254",
        "100.100.100.200",
        "fd00:ec2::254",
    ];
    if blocked_hosts.iter().any(|blocked| lowered == *blocked) {
        return Err("MINIO_ENDPOINT tidak boleh mengarah ke metadata/cloud metadata.".to_string());
    }
    if let Ok(ip) = lowered.parse::<std::net::IpAddr>() {
        let blocked_v4 = |v4: std::net::Ipv4Addr| {
            v4.is_link_local()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.octets()[0] == 0
                || v4 == std::net::Ipv4Addr::new(100, 100, 100, 200)
        };
        match ip {
            std::net::IpAddr::V4(v4) => {
                if blocked_v4(v4) {
                    return Err("IP MINIO_ENDPOINT tidak diizinkan.".to_string());
                }
            }
            std::net::IpAddr::V6(v6) => {
                let metadata_v6: std::net::Ipv6Addr = "fd00:ec2::254".parse().expect("valid IPv6");
                if v6.is_unspecified()
                    || v6.is_multicast()
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
                    || v6 == metadata_v6
                    || v6.to_ipv4_mapped().is_some_and(blocked_v4)
                {
                    return Err("IP MINIO_ENDPOINT tidak diizinkan.".to_string());
                }
            }
        }
    }
    Ok(trimmed.to_string())
}

fn validate_bucket(raw: &str) -> Result<String, String> {
    let bucket = raw.trim();
    let valid_len = (3..=63).contains(&bucket.len());
    let valid_chars = bucket
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.'));
    let starts_ends_alnum = bucket
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && bucket
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric());
    if !valid_len || !valid_chars || !starts_ends_alnum || bucket.contains("..") || bucket.contains(".-") || bucket.contains("-.") {
        return Err("MINIO_BUCKET harus 3-63 karakter lowercase/angka/titik/strip dan tidak diawali/diakhiri simbol.".to_string());
    }
    if bucket.parse::<std::net::Ipv4Addr>().is_ok() {
        return Err("MINIO_BUCKET tidak boleh berbentuk alamat IP.".to_string());
    }
    Ok(bucket.to_string())
}

fn validate_region(raw: &str) -> Result<String, String> {
    let region = raw.trim();
    if region.is_empty() || region.len() > 64 {
        return Err("MINIO_REGION harus 1-64 karakter.".to_string());
    }
    if !region
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err("MINIO_REGION mengandung karakter tidak valid.".to_string());
    }
    Ok(region.to_string())
}

fn validate_drive_folder(value: Option<String>, label: &str) -> Result<Option<String>, String> {
    validate_optional_identifier(value, label, 128)
}

pub async fn init_runtime(state: &AppState) {
    let row = sqlx::query(
        "SELECT value_cipher, updated_by, updated_at FROM media_config WHERE key = $1",
    )
    .bind(CONFIG_KEY)
    .fetch_optional(&state.db)
    .await;

    let row = match row {
        Ok(row) => row,
        Err(e) => {
            tracing::error!("failed loading media_config: {e}");
            return;
        }
    };
    let Some(row) = row else {
        return;
    };
    let Some(key) = state.media_config_key.as_ref() else {
        tracing::warn!(
            "Konfigurasi media di database diabaikan: MEDIA_CONFIG_KEY/ADMIN_TOKEN tidak diset untuk dekripsi."
        );
        return;
    };
    let cipher: String = row.try_get("value_cipher").unwrap_or_default();
    let stored: StoredMediaConfig = match decrypt_config(key, &cipher)
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|e| format!("JSON tidak valid: {e}")))
    {
        Ok(stored) => stored,
        Err(e) => {
            tracing::error!("Konfigurasi media di database gagal didekripsi: {e}");
            return;
        }
    };
    let updated_by: Option<String> = row.try_get("updated_by").ok();
    let updated_at: Option<DateTime<Utc>> = row.try_get("updated_at").ok();
    let storage = stored.into_storage(state.max_upload_bytes);
    let runtime = RuntimeMediaConfig {
        storage,
        source: "dashboard",
        updated_by,
        updated_at: updated_at.map(|dt| dt.to_rfc3339()),
    };
    if let Some(backend) = runtime.active_backend() {
        tracing::info!("Media storage dari dashboard aktif: {backend}");
    }
    *state.media_config.write().await = runtime;
}

fn plaintext_from_payload(
    payload: MediaConfigPayload,
    current: &MediaStorageConfig,
) -> Result<StoredMediaConfig, String> {
    let minio = match payload.minio {
        Some(input) if input.enabled => {
            let endpoint = validate_minio_endpoint(input.endpoint.as_deref().unwrap_or(""))?;
            let existing = current.minio.as_ref();
            let access_key = keep_or_required(
                input.access_key,
                existing.map(|c| c.access_key.as_str()),
                "MINIO_ACCESS_KEY",
            )?;
            let secret_key = keep_or_required(
                input.secret_key,
                existing.map(|c| c.secret_key.as_str()),
                "MINIO_SECRET_KEY",
            )?;
            let bucket = validate_bucket(input.bucket.as_deref().unwrap_or("idebox-media"))?;
            let region = validate_region(input.region.as_deref().unwrap_or("us-east-1"))?;
            let existing_prefix = existing.map(|c| c.inbox_prefix.as_str());
            let raw_prefix = input
                .inbox_prefix
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(existing_prefix)
                .unwrap_or("inbox/");
            let inbox_prefix = Some(super::normalize_inbox_prefix(raw_prefix)?);
            Some(StoredMinioConfig {
                endpoint,
                access_key,
                secret_key,
                bucket,
                region,
                inbox_prefix,
            })
        }
        _ => None,
    };

    let google_drive = match payload.google_drive {
        Some(input) if input.enabled => {
            let existing = current.drive.as_ref();
            let client_id = keep_or_required(
                input.client_id,
                existing.map(|c| c.client_id.as_str()),
                "GDRIVE_CLIENT_ID",
            )?;
            let client_secret = keep_or_required(
                input.client_secret,
                existing.map(|c| c.client_secret.as_str()),
                "GDRIVE_CLIENT_SECRET",
            )?;
            let refresh_token = keep_or_required(
                input.refresh_token,
                existing.map(|c| c.refresh_token.as_str()),
                "GDRIVE_REFRESH_TOKEN",
            )?;
            let folder_id = validate_drive_folder(input.folder_id, "GDRIVE_FOLDER_ID")?;
            let playground_folder_id =
                validate_drive_folder(input.playground_folder_id, "GDRIVE_PLAYGROUND_FOLDER_ID")?;
            let inbox_folder_id =
                validate_drive_folder(input.inbox_folder_id, "GDRIVE_INBOX_FOLDER_ID")?;
            Some(StoredDriveConfig {
                client_id,
                client_secret,
                refresh_token,
                folder_id,
                playground_folder_id,
                inbox_folder_id,
            })
        }
        _ => None,
    };

    Ok(StoredMediaConfig {
        minio,
        google_drive,
    })
}

pub async fn save_config(
    state: &AppState,
    headers: &HeaderMap,
    payload: MediaConfigPayload,
) -> Result<RuntimeMediaConfig, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(state, headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    let Some(key) = state.media_config_key.as_ref() else {
        return Err(api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Set MEDIA_CONFIG_KEY atau ADMIN_TOKEN di server sebelum menyimpan konfigurasi media dari dashboard.",
        ));
    };

    let current = state.media_config.read().await.storage.clone();
    let stored = plaintext_from_payload(payload, &current)
        .map_err(|msg| api_err(StatusCode::BAD_REQUEST, msg))?;
    let plaintext = serde_json::to_vec(&stored)
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyerialisasi konfigurasi media."))?;
    let cipher = encrypt_config(key, &plaintext)
        .map_err(|msg| api_err(StatusCode::INTERNAL_SERVER_ERROR, msg))?;
    let now = Utc::now();

    sqlx::query(
        "INSERT INTO media_config (key, value_cipher, updated_by, updated_at)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (key) DO UPDATE
         SET value_cipher = EXCLUDED.value_cipher,
             updated_by = EXCLUDED.updated_by,
             updated_at = EXCLUDED.updated_at",
    )
    .bind(CONFIG_KEY)
    .bind(&cipher)
    .bind(&admin_user)
    .bind(now)
    .execute(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("failed saving media_config: {e}");
        api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal menyimpan konfigurasi media ke PostgreSQL.",
        )
    })?;

    let storage = stored.into_storage(state.max_upload_bytes);
    let runtime = RuntimeMediaConfig {
        storage,
        source: "dashboard",
        updated_by: Some(admin_user.clone()),
        updated_at: Some(now.to_rfc3339()),
    };
    *state.media_config.write().await = runtime.clone();
    *state.drive_token_cache.write().await = None;

    if let Some(minio) = runtime.storage.minio.clone() {
        let ensure_result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            super::minio::ensure_bucket(&minio),
        )
        .await;
        match ensure_result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!("verifikasi bucket MinIO setelah simpan config gagal: {e}"),
            Err(_) => tracing::warn!("verifikasi bucket MinIO setelah simpan config timeout."),
        }
    }

    let backend = runtime.active_backend().unwrap_or("none");
    let ip = client_ip(headers);
    crate::logs::record_log(
        &state.db,
        "media.config.updated",
        &admin_user,
        &ip,
        &format!("Konfigurasi media diperbarui (backend aktif: {backend})"),
    )
    .await;

    Ok(runtime)
}

pub async fn reset_config(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<RuntimeMediaConfig, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(state, headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    sqlx::query("DELETE FROM media_config WHERE key = $1")
        .bind(CONFIG_KEY)
        .execute(&state.db)
        .await
        .map_err(|e| {
            tracing::error!("failed deleting media_config: {e}");
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal mereset konfigurasi media.",
            )
        })?;

    let runtime = RuntimeMediaConfig::from_env(state.media_env_config.clone());
    *state.media_config.write().await = runtime.clone();
    *state.drive_token_cache.write().await = None;

    if let Some(minio) = runtime.storage.minio.clone() {
        let ensure_result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            super::minio::ensure_bucket(&minio),
        )
        .await;
        match ensure_result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!("verifikasi bucket MinIO setelah reset config gagal: {e}"),
            Err(_) => tracing::warn!("verifikasi bucket MinIO setelah reset config timeout."),
        }
    }

    let backend = runtime.active_backend().unwrap_or("none");
    let ip = client_ip(headers);
    crate::logs::record_log(
        &state.db,
        "media.config.reset",
        &admin_user,
        &ip,
        &format!("Konfigurasi media direset ke env (backend aktif: {backend})"),
    )
    .await;

    Ok(runtime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_roundtrip_and_rejects_wrong_key() {
        let key = derive_key(Some("secret-key-123")).unwrap();
        let other = derive_key(Some("other-key-456")).unwrap();
        let data = br#"{"minio":null,"google_drive":null}"#;
        let cipher = encrypt_config(&key, data).unwrap();
        assert_eq!(decrypt_config(&key, &cipher).unwrap(), data);
        assert!(decrypt_config(&other, &cipher).is_err());
    }

    #[test]
    fn validates_minio_endpoint_and_bucket() {
        assert!(validate_minio_endpoint("http://minio-local:9000").is_ok());
        assert!(validate_minio_endpoint("https://minio.internal.example/").is_ok());
        assert!(validate_minio_endpoint("ftp://minio.example").is_err());
        assert!(validate_minio_endpoint("http://169.254.169.254/latest").is_err());
        assert!(validate_minio_endpoint("http://metadata.google.internal./").is_err());
        assert!(validate_minio_endpoint("http://[::ffff:169.254.169.254]/").is_err());
        assert!(validate_minio_endpoint("http://[fd00:0ec2::0254]/").is_err());
        assert!(validate_minio_endpoint("http://100.100.100.200/").is_err());
        assert!(validate_minio_endpoint("http://user:pass@minio.example:9000").is_err());
        assert!(validate_bucket("idebox-media").is_ok());
        assert!(validate_bucket("Bad_Bucket").is_err());
        assert!(validate_bucket("ab").is_err());
    }

    #[test]
    fn blank_secret_keeps_existing_value() {
        let current = MediaStorageConfig {
            drive: None,
            minio: Some(MinioConfig {
                endpoint: "http://minio:9000".to_string(),
                access_key: "admin".to_string(),
                secret_key: "secret".to_string(),
                bucket: "idebox-media".to_string(),
                region: "us-east-1".to_string(),
                max_upload_bytes: 1024,
            }),
        };
        let stored = plaintext_from_payload(
            MediaConfigPayload {
                minio: Some(MinioConfigPayload {
                    enabled: true,
                    endpoint: Some("http://minio:9000".to_string()),
                    access_key: None,
                    secret_key: None,
                    bucket: Some("idebox-media".to_string()),
                    region: Some("us-east-1".to_string()),
                }),
                google_drive: None,
            },
            &current,
        )
        .unwrap();
        assert_eq!(stored.minio.unwrap().secret_key, "secret");
    }
}
