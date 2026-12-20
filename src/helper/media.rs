//! Media key, filename, and object-key validation helpers.

pub fn sanitize_filename(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(200)
        .collect();
    let trimmed = cleaned.trim_matches('.').trim();
    if trimmed.is_empty() {
        format!("upload-{}", chrono::Utc::now().timestamp())
    } else {
        trimmed.to_string()
    }
}

pub fn valid_media_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Stored object key (MinIO keys may contain a server-controlled prefix like `inbox/`).
pub fn valid_object_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 200
        && !key.starts_with('/')
        && !key.ends_with('/')
        && !key.contains("..")
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

/// Normalize MinIO inbox folder prefix to a safe trailing-slash key prefix.
pub fn normalize_inbox_prefix(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Ok("inbox/".to_string());
    }
    if trimmed.len() > 96 {
        return Err("MINIO_INBOX_PREFIX maksimal 96 karakter.".to_string());
    }
    let valid = trimmed.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    });
    if !valid {
        return Err("MINIO_INBOX_PREFIX hanya boleh huruf, angka, '-', '_', '.', dan '/'.".to_string());
    }
    Ok(format!("{trimmed}/"))
}
