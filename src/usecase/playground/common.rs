use axum::http::HeaderMap;
use sqlx::PgPool;
use std::collections::HashSet;

use crate::{
    constant::playground::{ALLOWED_TEXT_ALIGNS, ALLOWED_TEXT_STYLES, ALLOWED_VISIBILITIES},
    model::playground::common::PlaygroundUserInfo,
    repository::playground::common as common_repo,
    AppState,
};

pub fn normalize_visibility(raw: &str) -> Option<&'static str> {
    let v = raw.trim().to_lowercase();
    if v.is_empty() {
        return Some("public");
    }
    ALLOWED_VISIBILITIES
        .iter()
        .copied()
        .find(|allowed| *allowed == v)
}

pub fn normalize_email_visibility(raw: &str) -> Option<&'static str> {
    let v = raw.trim().to_lowercase();
    ALLOWED_VISIBILITIES
        .iter()
        .copied()
        .find(|allowed| *allowed == v)
}

pub fn normalize_text_style(raw: &str) -> Option<&'static str> {
    let v = raw.trim().to_lowercase();
    if v.is_empty() {
        return Some("classic");
    }
    ALLOWED_TEXT_STYLES
        .iter()
        .copied()
        .find(|allowed| *allowed == v)
}

pub fn normalize_text_align(raw: &str) -> Option<&'static str> {
    let v = raw.trim().to_lowercase();
    if v.is_empty() {
        return Some("center");
    }
    ALLOWED_TEXT_ALIGNS
        .iter()
        .copied()
        .find(|allowed| *allowed == v)
}

pub fn build_playground_media_url(
    base_url: &str,
    media_file_id: &str,
    visibility: &str,
) -> Option<String> {
    if media_file_id.is_empty() {
        None
    } else if visibility == "private" {
        Some(format!("{base_url}/v1/playground/media/{media_file_id}"))
    } else {
        Some(format!("{base_url}/v1/media/{media_file_id}"))
    }
}

pub async fn are_mutual_friends(pool: &PgPool, user_a: i32, user_b: i32) -> bool {
    common_repo::are_mutual_friends(pool, user_a, user_b).await
}

pub async fn can_view_post(
    pool: &PgPool,
    author_id: i32,
    visibility: &str,
    viewer_id: Option<i32>,
) -> bool {
    match visibility {
        "public" => true,
        "private" => viewer_id == Some(author_id),
        "friends" => match viewer_id {
            Some(vid) if vid == author_id => true,
            Some(vid) => are_mutual_friends(pool, author_id, vid).await,
            None => false,
        },
        _ => false,
    }
}

pub async fn load_accepted_friend_ids(pool: &PgPool, viewer_id: i32) -> HashSet<i32> {
    common_repo::load_accepted_friend_ids(pool, viewer_id).await
}

pub fn can_view_email(
    author_id: i32,
    author_visibility: &str,
    viewer_id: Option<i32>,
    viewer_friend_ids: &HashSet<i32>,
) -> bool {
    match author_visibility {
        "public" => true,
        "friends" => match viewer_id {
            Some(vid) if vid == author_id => true,
            Some(_) => viewer_friend_ids.contains(&author_id),
            None => false,
        },
        "private" => viewer_id == Some(author_id),
        _ => false,
    }
}

pub fn gen_session_token() -> String {
    format!("pg_{}", crate::helper::random_alphanumeric(64))
}

pub fn sanitize_avatar_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("https://") && trimmed.len() <= 512 {
        trimmed.to_string()
    } else {
        String::new()
    }
}

/// Normalizes user-supplied text: rejects null bytes, strips unsafe control chars,
/// collapses excessive blank lines, and enforces max character count.
pub fn sanitize_plain_text(
    raw: &str,
    max_chars: usize,
    allow_empty: bool,
) -> Result<String, &'static str> {
    if raw.contains('\0') {
        return Err("Teks mengandung karakter tidak valid.");
    }

    let cleaned: String = raw
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect();

    let mut collapsed = String::with_capacity(cleaned.len());
    let mut consecutive_newlines = 0usize;
    for ch in cleaned.trim().chars() {
        if ch == '\n' {
            consecutive_newlines += 1;
            if consecutive_newlines <= 2 {
                collapsed.push(ch);
            }
        } else {
            consecutive_newlines = 0;
            collapsed.push(ch);
        }
    }

    let char_count = collapsed.chars().count();
    if !allow_empty && char_count == 0 {
        return Err("Konten teks tidak boleh kosong.");
    }
    if char_count > max_chars {
        return Err("Panjang teks melebihi batas maksimal yang diizinkan.");
    }

    Ok(collapsed)
}

pub fn normalize_display_name(raw: &str) -> Result<String, &'static str> {
    let cleaned = sanitize_plain_text(raw, 120, false)
        .map_err(|_| "Nama tampilan wajib diisi (maks 80 karakter).")?;
    let single_line: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = single_line.chars().count();
    if count == 0 {
        return Err("Nama tampilan wajib diisi.");
    }
    if count > 80 {
        return Err("Nama tampilan maksimal 80 karakter.");
    }
    Ok(single_line)
}

pub fn detect_image_magic_mime(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(("image/jpeg", "jpg"));
    }
    if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        return Some(("image/png", "png"));
    }
    if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        return Some(("image/gif", "gif"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    None
}

pub async fn verify_playground_user(
    state: &AppState,
    headers: &HeaderMap,
) -> Option<PlaygroundUserInfo> {
    let token = crate::usecase::auth::extract_bearer(headers)?;
    if !token.starts_with("pg_") {
        return None;
    }
    common_repo::find_active_playground_user_by_token(&state.db, token).await
}

pub async fn cleanup_expired_sessions(pool: &PgPool) {
    if let Err(e) = sqlx::query("DELETE FROM playground_sessions WHERE expires_at <= NOW()")
        .execute(pool)
        .await
    {
        tracing::warn!("failed cleaning expired playground_sessions: {e}");
    }
}
