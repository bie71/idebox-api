use chrono::{DateTime, Utc};
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    constant::media::CONFIG_KEY,
    repository::media as media_repo,
    AppState,
};

use super::{minio::MinioConfig, DriveConfig};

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
pub(crate) struct StoredMinioConfig {
    pub(crate) endpoint: String,
    pub(crate) access_key: String,
    pub(crate) secret_key: String,
    pub(crate) bucket: String,
    pub(crate) region: String,
    #[serde(default)]
    pub(crate) inbox_prefix: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct StoredDriveConfig {
    pub(crate) client_id: String,
    pub(crate) client_secret: String,
    pub(crate) refresh_token: String,
    pub(crate) folder_id: Option<String>,
    pub(crate) playground_folder_id: Option<String>,
    #[serde(default)]
    pub(crate) inbox_folder_id: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct StoredMediaConfig {
    pub(crate) minio: Option<StoredMinioConfig>,
    pub(crate) google_drive: Option<StoredDriveConfig>,
}

impl StoredMediaConfig {
    pub(crate) fn into_storage(self, max_upload_bytes: usize) -> MediaStorageConfig {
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

pub(crate) fn encrypt_config(key: &[u8; 32], plaintext: &[u8]) -> Result<String, String> {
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

pub async fn init_runtime(state: &AppState) {
    let row = media_repo::get_media_config_row(&state.db, CONFIG_KEY).await;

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
    let cipher: String = row.value_cipher;
    let stored: StoredMediaConfig = match decrypt_config(key, &cipher)
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|e| format!("JSON tidak valid: {e}")))
    {
        Ok(stored) => stored,
        Err(e) => {
            tracing::error!("Konfigurasi media di database gagal didekripsi: {e}");
            return;
        }
    };
    let updated_by: Option<String> = row.updated_by;
    let updated_at: Option<DateTime<Utc>> = row.updated_at;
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
}
