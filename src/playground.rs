use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{Multipart, Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use rand::{distributions::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgPool, Row};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

use crate::AppState;

const SESSION_TTL_DAYS: i64 = 14;
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_TEXT_CHARS: usize = 2000;
const MAX_STYLED_TEXT_CHARS: usize = 220;
const MAX_COMMENT_CHARS: usize = 500;
const MAX_DAILY_UPLOADS_PER_USER: i64 = 20;

const ALLOWED_STYLE_PRESETS: &[&str] = &[
    "ocean",
    "sunset",
    "emerald",
    "violet",
    "midnight",
    "coral",
];

const ALLOWED_TEXT_STYLES: &[&str] = &["classic", "serif", "mono", "script", "neon"];
const ALLOWED_TEXT_ALIGNS: &[&str] = &["center", "left"];
const ALLOWED_VISIBILITIES: &[&str] = &["public", "friends", "private"];

const ALLOWED_REACTIONS: &[&str] = &["like", "love", "haha", "wow", "fire"];

pub type PlaygroundRateLimiter = Arc<Mutex<HashMap<String, Vec<Instant>>>>;

#[derive(Clone, Serialize)]
pub struct PlaygroundUserInfo {
    pub id: i32,
    pub email: String,
    pub email_visibility: String,
    pub name: String,
    pub avatar_url: String,
    pub status: String,
    pub created_at: String,
}

#[derive(Clone, Serialize)]
pub struct PublicAuthor {
    pub id: i32,
    pub name: String,
    pub avatar_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

#[derive(Serialize)]
pub struct PublicUserProfile {
    pub id: i32,
    pub name: String,
    pub avatar_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub created_at: String,
    pub relation: String,
    pub friends_count: i64,
    pub posts_count: i64,
}

#[derive(Serialize)]
pub struct ApiError {
    pub ok: bool,
    pub error: String,
}

#[derive(Serialize)]
pub struct GoogleAuthConfigResponse {
    pub configured: bool,
    pub client_id: Option<String>,
    pub local_enabled: bool,
}

#[derive(Deserialize)]
pub struct GoogleAuthRequest {
    pub id_token: String,
}

#[derive(Deserialize)]
pub struct LocalRegisterRequest {
    pub name: String,
    pub email: String,
    pub password: String,
}

#[derive(Deserialize)]
pub struct LocalLoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct GoogleAuthResponse {
    pub ok: bool,
    pub token: String,
    pub expires_at: String,
    pub user: PlaygroundUserInfo,
}

#[derive(Serialize)]
pub struct GoogleMeResponse {
    pub authenticated: bool,
    pub user: PlaygroundUserInfo,
}

#[derive(Deserialize)]
pub struct UpdateProfileRequest {
    pub name: String,
}

#[derive(Serialize)]
pub struct UpdateProfileResponse {
    pub ok: bool,
    pub user: PlaygroundUserInfo,
}

#[derive(Deserialize)]
pub struct UpdateSettingsRequest {
    pub email_visibility: String,
}

#[derive(Serialize)]
pub struct UploadPlaygroundMediaResponse {
    pub file_id: String,
    pub mime_type: String,
    pub size_bytes: usize,
    pub visibility: String,
    pub url: String,
}

#[derive(Deserialize)]
pub struct ListPostsQuery {
    pub cursor: Option<i32>,
    pub limit: Option<i64>,
    pub user_id: Option<i32>,
    pub filter: Option<String>,
}

#[derive(Deserialize)]
pub struct CreatePostRequest {
    pub post_type: String,
    #[serde(default)]
    pub content_text: String,
    #[serde(default)]
    pub style_preset: String,
    #[serde(default)]
    pub text_style: String,
    #[serde(default)]
    pub text_align: String,
    #[serde(default)]
    pub visibility: String,
    #[serde(default)]
    pub media_file_id: String,
}

#[derive(Deserialize)]
pub struct UpdatePostVisibilityRequest {
    pub visibility: String,
}

#[derive(Deserialize)]
pub struct ReactRequest {
    pub reaction_type: String,
}

#[derive(Deserialize)]
pub struct CreateCommentRequest {
    pub content_text: String,
}

#[derive(Clone, Serialize)]
pub struct ReactionBreakdown {
    pub like: i64,
    pub love: i64,
    pub haha: i64,
    pub wow: i64,
    pub fire: i64,
}

impl Default for ReactionBreakdown {
    fn default() -> Self {
        Self {
            like: 0,
            love: 0,
            haha: 0,
            wow: 0,
            fire: 0,
        }
    }
}

#[derive(Serialize)]
pub struct PublicPostItem {
    pub id: i32,
    pub post_type: String,
    pub content_text: String,
    pub style_preset: String,
    pub text_style: String,
    pub text_align: String,
    pub visibility: String,
    pub media_file_id: String,
    pub media_url: Option<String>,
    pub created_at: String,
    pub author: PublicAuthor,
    pub reactions_count: i64,
    pub reactions_breakdown: ReactionBreakdown,
    pub comments_count: i64,
    pub viewer_reaction: Option<String>,
    pub can_edit: bool,
    pub can_delete: bool,
}

#[derive(Serialize)]
pub struct FriendUserItem {
    pub id: i32,
    pub name: String,
    pub avatar_url: String,
    pub relationship: String,
    pub since: Option<String>,
}

#[derive(Deserialize)]
pub struct FriendsListQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct FriendsListResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub friends: Vec<FriendUserItem>,
    pub incoming_requests: Vec<FriendUserItem>,
    pub outgoing_requests: Vec<FriendUserItem>,
}

#[derive(Deserialize)]
pub struct DiscoverUsersQuery {
    pub q: Option<String>,
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct DiscoverUsersResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<FriendUserItem>,
}

#[derive(Deserialize)]
pub struct FriendRequestPayload {
    pub user_id: i32,
}

#[derive(Serialize)]
pub struct ListPostsResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<PublicPostItem>,
}

#[derive(Serialize)]
pub struct PublicCommentItem {
    pub id: i32,
    pub post_id: i32,
    pub content_text: String,
    pub created_at: String,
    pub updated_at: Option<String>,
    pub author: PublicAuthor,
    pub can_edit: bool,
    pub can_delete: bool,
}

#[derive(Deserialize)]
pub struct ListCommentsQuery {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Serialize)]
pub struct ListCommentsResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<PublicCommentItem>,
}

#[derive(Serialize)]
pub struct ReactResponse {
    pub ok: bool,
    pub post_id: i32,
    pub viewer_reaction: Option<String>,
    pub reactions_count: i64,
    pub reactions_breakdown: ReactionBreakdown,
}

// --- Admin Monitoring Types ---

#[derive(Serialize)]
pub struct AdminPlaygroundUserItem {
    pub id: i32,
    pub email: String,
    pub name: String,
    pub avatar_url: String,
    pub status: String,
    pub created_at: String,
    pub last_login_at: String,
    pub posts_count: i64,
    pub comments_count: i64,
    pub reactions_given_count: i64,
    pub reactions_received_count: i64,
}

#[derive(Deserialize)]
pub struct AdminListUsersQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct AdminListUsersResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub users: Vec<AdminPlaygroundUserItem>,
}

#[derive(Deserialize)]
pub struct AdminUpdateUserRequest {
    pub status: String,
}

#[derive(Deserialize)]
pub struct AdminListPostsQuery {
    pub user_id: Option<i32>,
    pub q: Option<String>,
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct AdminReactionUserItem {
    pub user_id: i32,
    pub name: String,
    pub email: String,
    pub avatar_url: String,
    pub reaction_type: String,
    pub created_at: String,
}

#[derive(Clone, Serialize)]
pub struct AdminCommentItem {
    pub id: i32,
    pub post_id: i32,
    pub user_id: i32,
    pub author_name: String,
    pub author_email: String,
    pub author_avatar_url: String,
    pub content_text: String,
    pub created_at: String,
    pub updated_at: Option<String>,
}

#[derive(Serialize)]
pub struct AdminAuthorInfo {
    pub id: i32,
    pub name: String,
    pub email: String,
    pub avatar_url: String,
    pub status: String,
}

#[derive(Serialize)]
pub struct AdminPlaygroundPostItem {
    pub id: i32,
    pub post_type: String,
    pub content_text: String,
    pub style_preset: String,
    pub text_style: String,
    pub text_align: String,
    pub visibility: String,
    pub media_file_id: String,
    pub media_url: Option<String>,
    pub created_at: String,
    pub author: AdminAuthorInfo,
    pub reactions_count: i64,
    pub reactions_breakdown: ReactionBreakdown,
    pub reactions_users: Vec<AdminReactionUserItem>,
    pub comments_count: i64,
    pub comments: Vec<AdminCommentItem>,
}

#[derive(Serialize)]
pub struct AdminListPostsResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<AdminPlaygroundPostItem>,
}

fn err(status: StatusCode, msg: &str) -> (StatusCode, Json<ApiError>) {
    (
        status,
        Json(ApiError {
            ok: false,
            error: msg.to_string(),
        }),
    )
}

fn normalize_visibility(raw: &str) -> Option<&'static str> {
    let v = raw.trim().to_lowercase();
    if v.is_empty() {
        return Some("public");
    }
    ALLOWED_VISIBILITIES
        .iter()
        .copied()
        .find(|allowed| *allowed == v)
}

fn normalize_email_visibility(raw: &str) -> Option<&'static str> {
    let v = raw.trim().to_lowercase();
    ALLOWED_VISIBILITIES
        .iter()
        .copied()
        .find(|allowed| *allowed == v)
}

fn normalize_text_style(raw: &str) -> Option<&'static str> {
    let v = raw.trim().to_lowercase();
    if v.is_empty() {
        return Some("classic");
    }
    ALLOWED_TEXT_STYLES
        .iter()
        .copied()
        .find(|allowed| *allowed == v)
}

fn normalize_text_align(raw: &str) -> Option<&'static str> {
    let v = raw.trim().to_lowercase();
    if v.is_empty() {
        return Some("center");
    }
    ALLOWED_TEXT_ALIGNS
        .iter()
        .copied()
        .find(|allowed| *allowed == v)
}

fn build_playground_media_url(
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

async fn are_mutual_friends(pool: &PgPool, user_a: i32, user_b: i32) -> bool {
    if user_a == user_b {
        return true;
    }
    let (low, high) = if user_a < user_b {
        (user_a, user_b)
    } else {
        (user_b, user_a)
    };
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM playground_friendships
            WHERE status = 'accepted'
              AND LEAST(requester_id, addressee_id) = $1
              AND GREATEST(requester_id, addressee_id) = $2
        )",
    )
    .bind(low)
    .bind(high)
    .fetch_one(pool)
    .await
    .unwrap_or(false)
}

async fn can_view_post(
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

async fn load_accepted_friend_ids(pool: &PgPool, viewer_id: i32) -> HashSet<i32> {
    let rows = sqlx::query_scalar::<_, i32>(
        "SELECT CASE WHEN requester_id = $1 THEN addressee_id ELSE requester_id END
         FROM playground_friendships
         WHERE status = 'accepted' AND (requester_id = $1 OR addressee_id = $1)",
    )
    .bind(viewer_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    rows.into_iter().collect()
}

fn can_view_email(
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

fn extract_client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

fn gen_session_token() -> String {
    let rand_part: String = rand::rngs::OsRng
        .sample_iter(&Alphanumeric)
        .take(64)
        .map(char::from)
        .collect();
    format!("pg_{rand_part}")
}

fn sanitize_avatar_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("https://") && trimmed.len() <= 512 {
        trimmed.to_string()
    } else {
        String::new()
    }
}

/// Normalizes user-supplied text: rejects null bytes, strips unsafe control chars,
/// collapses excessive blank lines, and enforces max character count.
fn sanitize_plain_text(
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

fn detect_image_magic_mime(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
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

async fn check_rate_limit(
    limiter: &PlaygroundRateLimiter,
    key: &str,
    window: Duration,
    max_requests: usize,
    cooldown: Option<Duration>,
) -> Result<(), &'static str> {
    let mut map = limiter.lock().await;
    let now = Instant::now();

    if map.len() > 5000 {
        map.retain(|_, ts| {
            ts.retain(|t| now.duration_since(*t) < Duration::from_secs(3600));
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

pub async fn cleanup_expired_sessions(pool: &PgPool) {
    if let Err(e) = sqlx::query("DELETE FROM playground_sessions WHERE expires_at <= NOW()")
        .execute(pool)
        .await
    {
        tracing::warn!("failed cleaning expired playground_sessions: {e}");
    }
}

pub async fn verify_playground_user(
    state: &AppState,
    headers: &HeaderMap,
) -> Option<PlaygroundUserInfo> {
    let token = crate::auth::extract_bearer(headers)?;
    if !token.starts_with("pg_") {
        return None;
    }

    let row = sqlx::query(
        "SELECT u.id, u.email, u.email_visibility, u.name, u.avatar_url, u.status, u.created_at
         FROM playground_sessions s
         JOIN playground_users u ON u.id = s.user_id
         WHERE s.token = $1 AND s.expires_at > NOW()",
    )
    .bind(token)
    .fetch_optional(&state.db)
    .await
    .ok()??;

    let status: String = row.try_get("status").unwrap_or_default();
    if status != "active" {
        return None;
    }

    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    Some(PlaygroundUserInfo {
        id: row.try_get("id").unwrap_or(0),
        email: row.try_get("email").unwrap_or_default(),
        email_visibility: row
            .try_get("email_visibility")
            .unwrap_or_else(|_| "private".to_string()),
        name: row.try_get("name").unwrap_or_default(),
        avatar_url: row.try_get("avatar_url").unwrap_or_default(),
        status,
        created_at: created_at.to_rfc3339(),
    })
}

pub async fn google_auth_config(State(state): State<AppState>) -> Json<GoogleAuthConfigResponse> {
    Json(GoogleAuthConfigResponse {
        configured: state.google_oauth_client_id.is_some(),
        client_id: state.google_oauth_client_id.clone(),
        local_enabled: state.local_auth_enabled,
    })
}

fn ensure_local_auth_enabled(state: &AppState) -> Result<(), (StatusCode, Json<ApiError>)> {
    if state.local_auth_enabled {
        Ok(())
    } else {
        Err(err(
            StatusCode::FORBIDDEN,
            "Login lokal dinonaktifkan. Aktifkan LOCAL_AUTH_ENABLED=true hanya untuk lingkungan lokal.",
        ))
    }
}

fn normalize_local_email(raw: &str) -> Result<String, (StatusCode, Json<ApiError>)> {
    let email = raw.trim().to_lowercase();
    if email.len() < 5 || email.len() > 254 || !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
        return Err(err(StatusCode::BAD_REQUEST, "Email tidak valid."));
    }
    Ok(email)
}

async fn create_playground_session(
    state: &AppState,
    user_id: i32,
) -> Result<(String, DateTime<Utc>), (StatusCode, Json<ApiError>)> {
    let token = gen_session_token();
    let now = Utc::now();
    let expires_at = now + ChronoDuration::days(SESSION_TTL_DAYS);

    sqlx::query(
        "INSERT INTO playground_sessions (token, user_id, expires_at, created_at)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(&token)
    .bind(user_id)
    .bind(expires_at)
    .bind(now)
    .execute(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuat sesi login."))?;

    Ok((token, expires_at))
}

fn user_info_from_row(
    row: &sqlx::postgres::PgRow,
    fallback_email: &str,
    fallback_name: &str,
    fallback_created_at: DateTime<Utc>,
) -> PlaygroundUserInfo {
    let created_at: DateTime<Utc> = row
        .try_get("created_at")
        .unwrap_or(fallback_created_at);
    PlaygroundUserInfo {
        id: row.try_get("id").unwrap_or(0),
        email: row.try_get("email").unwrap_or_else(|_| fallback_email.to_string()),
        email_visibility: row
            .try_get("email_visibility")
            .unwrap_or_else(|_| "private".to_string()),
        name: row.try_get("name").unwrap_or_else(|_| fallback_name.to_string()),
        avatar_url: row.try_get("avatar_url").unwrap_or_default(),
        status: row
            .try_get("status")
            .unwrap_or_else(|_| "active".to_string()),
        created_at: created_at.to_rfc3339(),
    }
}

pub async fn local_register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LocalRegisterRequest>,
) -> Result<Json<GoogleAuthResponse>, (StatusCode, Json<ApiError>)> {
    ensure_local_auth_enabled(&state)?;
    let ip = extract_client_ip(&headers);
    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("local-register:ip:{ip}"),
        Duration::from_secs(900),
        10,
        None,
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let email = normalize_local_email(&payload.email)?;
    let name = normalize_display_name(&payload.name)
        .map_err(|m| err(StatusCode::BAD_REQUEST, m))?;
    let password = payload.password.as_str();
    if password.chars().count() < 6 || password.chars().count() > 128 {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Password harus 6 sampai 128 karakter.",
        ));
    }

    let salt = SaltString::generate(&mut OsRng);
    let password_hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memproses password."))?
        .to_string();

    let local_sub = format!("local:{email}");
    let row = sqlx::query(
        "INSERT INTO playground_users (google_sub, email, name, password_hash, last_login_at)
         VALUES ($1, $2, $3, $4, NOW())
         ON CONFLICT DO NOTHING
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(&local_sub)
    .bind(&email)
    .bind(&name)
    .bind(&password_hash)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("local register failed: {e}");
        err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal mendaftarkan akun lokal.")
    })?;

    let Some(row) = row else {
        return Err(err(
            StatusCode::CONFLICT,
            "Email sudah terdaftar. Silakan gunakan email lain atau login.",
        ));
    };

    let user_id: i32 = row.try_get("id").unwrap_or(0);
    let (token, expires_at) = create_playground_session(&state, user_id).await?;
    let user = user_info_from_row(&row, &email, &name, Utc::now());

    crate::logs::record_log(
        &state.db,
        "playground.auth.register",
        &user.email,
        &ip,
        "Registrasi akun Playground lokal",
    )
    .await;

    Ok(Json(GoogleAuthResponse {
        ok: true,
        token,
        expires_at: expires_at.to_rfc3339(),
        user,
    }))
}

pub async fn local_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LocalLoginRequest>,
) -> Result<Json<GoogleAuthResponse>, (StatusCode, Json<ApiError>)> {
    ensure_local_auth_enabled(&state)?;
    let ip = extract_client_ip(&headers);
    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("local-login:ip:{ip}"),
        Duration::from_secs(900),
        25,
        None,
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let email = normalize_local_email(&payload.email)?;
    let row = sqlx::query(
        "SELECT id, email, email_visibility, name, avatar_url, status, created_at, password_hash
         FROM playground_users
         WHERE email = $1",
    )
    .bind(&email)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memverifikasi akun."))?;

    let Some(row) = row else {
        return Err(err(StatusCode::UNAUTHORIZED, "Email atau password salah."));
    };
    let password_hash: String = row.try_get("password_hash").unwrap_or_default();
    if password_hash.is_empty() {
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "Akun ini tidak memiliki password lokal. Gunakan login Google.",
        ));
    }

    let parsed_hash = PasswordHash::new(&password_hash)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Hash password tidak valid."))?;
    if Argon2::default()
        .verify_password(payload.password.as_bytes(), &parsed_hash)
        .is_err()
    {
        return Err(err(StatusCode::UNAUTHORIZED, "Email atau password salah."));
    }

    let status: String = row.try_get("status").unwrap_or_else(|_| "active".to_string());
    if status != "active" {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Akun Anda telah dinonaktifkan oleh administrator.",
        ));
    }

    let user_id: i32 = row.try_get("id").unwrap_or(0);
    let _ = sqlx::query("UPDATE playground_users SET last_login_at = NOW() WHERE id = $1")
        .bind(user_id)
        .execute(&state.db)
        .await;
    let (token, expires_at) = create_playground_session(&state, user_id).await?;
    let user = user_info_from_row(&row, &email, "Local User", Utc::now());

    crate::logs::record_log(
        &state.db,
        "playground.auth.login",
        &user.email,
        &ip,
        "Login Playground lokal",
    )
    .await;

    Ok(Json(GoogleAuthResponse {
        ok: true,
        token,
        expires_at: expires_at.to_rfc3339(),
        user,
    }))
}

pub async fn google_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<GoogleAuthRequest>,
) -> Result<Json<GoogleAuthResponse>, (StatusCode, Json<ApiError>)> {
    let Some(expected_client_id) = state.google_oauth_client_id.as_deref() else {
        return Err(err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google Sign-In belum dikonfigurasi di server (GOOGLE_OAUTH_CLIENT_ID).",
        ));
    };

    let ip = extract_client_ip(&headers);
    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("glogin:ip:{ip}"),
        Duration::from_secs(900),
        25,
        None,
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let id_token = payload.id_token.trim();
    if id_token.is_empty() || id_token.len() > 8192 {
        return Err(err(StatusCode::BAD_REQUEST, "Google ID token tidak valid."));
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init error"))?;

    let resp = client
        .get("https://oauth2.googleapis.com/tokeninfo")
        .query(&[("id_token", id_token)])
        .send()
        .await
        .map_err(|e| {
            tracing::error!("google tokeninfo request failed: {e}");
            err(
                StatusCode::BAD_GATEWAY,
                "Gagal memverifikasi token dengan Google.",
            )
        })?;

    if !resp.status().is_success() {
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "Token Google tidak valid atau sudah kedaluwarsa.",
        ));
    }

    let info: Value = resp
        .json()
        .await
        .map_err(|_| err(StatusCode::BAD_GATEWAY, "Respon Google tidak valid."))?;

    let aud = info.get("aud").and_then(Value::as_str).unwrap_or("");
    if aud != expected_client_id {
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "Client ID Google token tidak cocok.",
        ));
    }

    let iss = info.get("iss").and_then(Value::as_str).unwrap_or("");
    if !matches!(iss, "accounts.google.com" | "https://accounts.google.com") {
        return Err(err(StatusCode::UNAUTHORIZED, "Issuer Google token tidak valid."));
    }

    let email_verified = match info.get("email_verified") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
        _ => false,
    };
    if !email_verified {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Email akun Google harus sudah terverifikasi.",
        ));
    }

    let sub = info
        .get("sub")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err(StatusCode::UNAUTHORIZED, "Google sub tidak ditemukan."))?;

    let email = info
        .get("email")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_lowercase())
        .filter(|s| s.contains('@') && s.len() <= 254)
        .ok_or_else(|| err(StatusCode::UNAUTHORIZED, "Email Google tidak valid."))?;

    let raw_name = info
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_else(|| email.split('@').next().unwrap_or("User"));
    let name = sanitize_plain_text(raw_name, 80, true)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Google User".to_string());

    let avatar_url = info
        .get("picture")
        .and_then(Value::as_str)
        .map(sanitize_avatar_url)
        .unwrap_or_default();

    let row = sqlx::query(
        "INSERT INTO playground_users (google_sub, email, name, avatar_url, last_login_at)
         VALUES ($1, $2, $3, $4, NOW())
         ON CONFLICT (google_sub) DO UPDATE
         SET email = EXCLUDED.email,
             name = CASE
               WHEN playground_users.custom_name THEN playground_users.name
               ELSE EXCLUDED.name
             END,
             avatar_url = CASE
               WHEN playground_users.custom_avatar THEN playground_users.avatar_url
               WHEN EXCLUDED.avatar_url <> '' THEN EXCLUDED.avatar_url
               ELSE playground_users.avatar_url
             END,
             last_login_at = NOW()
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(sub)
    .bind(&email)
    .bind(&name)
    .bind(&avatar_url)
    .fetch_one(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("upsert playground_user failed: {e}");
        err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan profil pengguna.")
    })?;

    let user_id: i32 = row.try_get("id").unwrap_or(0);
    let status: String = row.try_get("status").unwrap_or_else(|_| "active".to_string());
    if status != "active" {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Akun Anda telah dinonaktifkan oleh administrator.",
        ));
    }

    let token = gen_session_token();
    let now = Utc::now();
    let expires_at = now + ChronoDuration::days(SESSION_TTL_DAYS);

    sqlx::query(
        "INSERT INTO playground_sessions (token, user_id, expires_at, created_at)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(&token)
    .bind(user_id)
    .bind(expires_at)
    .bind(now)
    .execute(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuat sesi login."))?;

    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or(now);
    let user = PlaygroundUserInfo {
        id: user_id,
        email: row.try_get("email").unwrap_or(email),
        email_visibility: row
            .try_get("email_visibility")
            .unwrap_or_else(|_| "private".to_string()),
        name: row.try_get("name").unwrap_or(name),
        avatar_url: row.try_get("avatar_url").unwrap_or(avatar_url),
        status,
        created_at: created_at.to_rfc3339(),
    };

    crate::logs::record_log(
        &state.db,
        "playground.auth.login",
        &user.email,
        &ip,
        "Login Playground via Google",
    )
    .await;

    Ok(Json(GoogleAuthResponse {
        ok: true,
        token,
        expires_at: expires_at.to_rfc3339(),
        user,
    }))
}

pub async fn google_me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<GoogleMeResponse>, StatusCode> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    Ok(Json(GoogleMeResponse {
        authenticated: true,
        user,
    }))
}

pub async fn google_logout(State(state): State<AppState>, headers: HeaderMap) -> StatusCode {
    if let Some(token) = crate::auth::extract_bearer(&headers) {
        if token.starts_with("pg_") {
            let _ = sqlx::query("DELETE FROM playground_sessions WHERE token = $1")
                .bind(token)
                .execute(&state.db)
                .await;
        }
    }
    StatusCode::NO_CONTENT
}

pub async fn upload_playground_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<UploadPlaygroundMediaResponse>), (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google terlebih dahulu.",
        ));
    };

    if state.drive_config.is_none() && state.minio_config.is_none() {
        return Err(err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Penyimpanan media (Google Drive / MinIO) belum dikonfigurasi di server.",
        ));
    }

    let ip = extract_client_ip(&headers);
    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("upload:user:{}", user.id),
        Duration::from_secs(3600),
        12,
        Some(Duration::from_secs(5)),
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let daily_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM playground_media
         WHERE user_id = $1 AND created_at > NOW() - INTERVAL '24 hours'",
    )
    .bind(user.id)
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);

    if daily_count >= MAX_DAILY_UPLOADS_PER_USER {
        return Err(err(
            StatusCode::TOO_MANY_REQUESTS,
            "Batas upload harian Anda (20 gambar/hari) telah tercapai.",
        ));
    }

    let mut file_bytes: Option<Vec<u8>> = None;
    let mut raw_visibility: Option<String> = None;
    while let Some(mut field) = multipart.next_field().await.map_err(|_| {
        err(StatusCode::BAD_REQUEST, "Gagal membaca data multipart upload.")
    })? {
        match field.name() {
            Some("visibility") => {
                if let Ok(val) = field.text().await {
                    raw_visibility = Some(val);
                }
            }
            Some("file") => {
                let mut buf = Vec::new();
                while let Some(chunk) = field.chunk().await.map_err(|_| {
                    err(StatusCode::BAD_REQUEST, "Gagal membaca stream file gambar.")
                })? {
                    if buf.len() + chunk.len() > MAX_IMAGE_BYTES {
                        return Err(err(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "Ukuran gambar maksimal 5 MB.",
                        ));
                    }
                    buf.extend_from_slice(&chunk);
                }
                file_bytes = Some(buf);
            }
            _ => {}
        }
    }

    let visibility = normalize_visibility(raw_visibility.as_deref().unwrap_or("public"))
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Nilai privasi media tidak valid."))?;
    let make_public = visibility != "private";

    let bytes = file_bytes.ok_or_else(|| {
        err(
            StatusCode::BAD_REQUEST,
            "Field 'file' wajib disertakan.",
        )
    })?;
    if bytes.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "File gambar kosong."));
    }

    let Some((mime_type, ext)) = detect_image_magic_mime(&bytes) else {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Format file tidak didukung. Hanya gambar JPG, PNG, WebP, atau GIF yang diizinkan.",
        ));
    };

    let rand_code: String = rand::rngs::OsRng
        .sample_iter(&Alphanumeric)
        .take(10)
        .map(char::from)
        .collect();
    let filename = format!("pg-u{}-{}-{}.{}", user.id, Utc::now().timestamp(), rand_code, ext);
    let size_bytes = bytes.len();
    let target_folder = state.drive_config.as_ref().and_then(|cfg| {
        cfg.playground_folder_id
            .clone()
            .or_else(|| cfg.folder_id.clone())
    });

    let drive_file_id = if let Some(minio) = state.minio_config.as_ref() {
        let id = format!("pg{}{}", Utc::now().timestamp(), rand_code);
        crate::minio::put_object(minio, &id, mime_type, bytes)
            .await
            .map_err(|(code, msg)| err(code, &msg))?;
        id
    } else {
        crate::media::upload_bytes_to_drive(
            &state,
            &filename,
            mime_type,
            bytes,
            target_folder.as_deref(),
            make_public,
        )
        .await
        .map_err(|(code, msg)| err(code, &msg))?
    };

    if let Err(e) = sqlx::query(
        "INSERT INTO playground_media (drive_file_id, user_id, mime_type, size_bytes, visibility)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(&drive_file_id)
    .bind(user.id)
    .bind(mime_type)
    .bind(size_bytes as i64)
    .bind(visibility)
    .execute(&state.db)
    .await
    {
        tracing::error!("failed inserting playground_media: {e}");
        crate::media::delete_drive_file_best_effort(&state, &drive_file_id).await;
        return Err(err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal mencatat metadata gambar.",
        ));
    }

    crate::logs::record_log(
        &state.db,
        "playground.media.uploaded",
        &user.email,
        &ip,
        &format!("Upload gambar {drive_file_id} ({size_bytes} bytes, {visibility})"),
    )
    .await;

    let base_url = state.public_base_url.trim_end_matches('/');
    let url = build_playground_media_url(base_url, &drive_file_id, visibility).unwrap_or_default();
    Ok((
        StatusCode::CREATED,
        Json(UploadPlaygroundMediaResponse {
            file_id: drive_file_id,
            mime_type: mime_type.to_string(),
            size_bytes,
            visibility: visibility.to_string(),
            url,
        }),
    ))
}

async fn load_reaction_breakdowns(
    pool: &PgPool,
    post_ids: &[i32],
) -> HashMap<i32, (i64, ReactionBreakdown)> {
    let mut map: HashMap<i32, (i64, ReactionBreakdown)> = HashMap::new();
    if post_ids.is_empty() {
        return map;
    }

    let rows = sqlx::query(
        "SELECT post_id, reaction_type, COUNT(*)::bigint AS cnt
         FROM playground_reactions
         WHERE post_id = ANY($1)
         GROUP BY post_id, reaction_type",
    )
    .bind(post_ids)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    for row in rows {
        let pid: i32 = row.try_get("post_id").unwrap_or(0);
        let rtype: String = row.try_get("reaction_type").unwrap_or_default();
        let cnt: i64 = row.try_get("cnt").unwrap_or(0);
        let entry = map.entry(pid).or_insert_with(|| (0, ReactionBreakdown::default()));
        entry.0 += cnt;
        match rtype.as_str() {
            "like" => entry.1.like += cnt,
            "love" => entry.1.love += cnt,
            "haha" => entry.1.haha += cnt,
            "wow" => entry.1.wow += cnt,
            "fire" => entry.1.fire += cnt,
            _ => {}
        }
    }

    map
}

pub async fn list_posts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPostsQuery>,
) -> Result<Json<ListPostsResponse>, StatusCode> {
    let viewer = verify_playground_user(&state, &headers).await;
    let viewer_id = viewer.as_ref().map(|u| u.id);
    let limit = crate::pagination::clamp_limit(query.limit, 20, 50);
    let filter = query
        .filter
        .as_deref()
        .map(str::trim)
        .map(str::to_lowercase)
        .unwrap_or_else(|| "all".to_string());

    if !matches!(filter.as_str(), "all" | "friends" | "mine") {
        return Err(StatusCode::BAD_REQUEST);
    }

    if matches!(filter.as_str(), "friends" | "mine") && viewer_id.is_none() {
        return Ok(Json(ListPostsResponse {
            meta: crate::pagination::PageMeta::new(0, limit, false, None),
            items: Vec::new(),
        }));
    }

    let rows = sqlx::query(
        "SELECT p.id, p.user_id, p.post_type, p.content_text, p.style_preset,
                p.text_style, p.text_align, p.visibility, p.media_file_id, p.created_at,
                u.name AS author_name, u.avatar_url AS author_avatar_url,
                u.email AS author_email, u.email_visibility AS author_email_visibility,
                (SELECT COUNT(*)::bigint FROM playground_comments c WHERE c.post_id = p.id) AS comments_count
         FROM playground_posts p
         JOIN playground_users u ON u.id = p.user_id
         WHERE u.status = 'active'
           AND ($1::int IS NULL OR p.id < $1)
           AND ($2::int IS NULL OR p.user_id = $2)
           AND (
             p.visibility = 'public'
             OR ($3::int IS NOT NULL AND p.user_id = $3)
             OR (
               $3::int IS NOT NULL
               AND p.visibility = 'friends'
               AND EXISTS (
                 SELECT 1 FROM playground_friendships f
                 WHERE f.status = 'accepted'
                   AND LEAST(f.requester_id, f.addressee_id) = LEAST($3::int, p.user_id)
                   AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($3::int, p.user_id)
               )
             )
           )
           AND (
             $4 = 'all'
             OR ($4 = 'mine' AND $3::int IS NOT NULL AND p.user_id = $3)
             OR (
               $4 = 'friends' AND $3::int IS NOT NULL AND (
                 p.user_id = $3
                 OR EXISTS (
                   SELECT 1 FROM playground_friendships f
                   WHERE f.status = 'accepted'
                     AND LEAST(f.requester_id, f.addressee_id) = LEAST($3::int, p.user_id)
                     AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($3::int, p.user_id)
                 )
               )
             )
           )
         ORDER BY p.id DESC
         LIMIT $5",
    )
    .bind(query.cursor)
    .bind(query.user_id)
    .bind(viewer_id)
    .bind(&filter)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("list playground posts failed: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let has_more = rows.len() as i64 > limit;
    let rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let post_ids: Vec<i32> = rows
        .iter()
        .filter_map(|r| r.try_get::<i32, _>("id").ok())
        .collect();

    let breakdowns = load_reaction_breakdowns(&state.db, &post_ids).await;
    let viewer_friend_ids = match viewer_id {
        Some(vid) => load_accepted_friend_ids(&state.db, vid).await,
        None => HashSet::new(),
    };

    let mut viewer_reactions: HashMap<i32, String> = HashMap::new();
    if let (Some(vid), false) = (viewer_id, post_ids.is_empty()) {
        let vrows = sqlx::query(
            "SELECT post_id, reaction_type
             FROM playground_reactions
             WHERE user_id = $1 AND post_id = ANY($2)",
        )
        .bind(vid)
        .bind(&post_ids)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
        for vr in vrows {
            if let (Ok(pid), Ok(rt)) = (vr.try_get("post_id"), vr.try_get("reaction_type")) {
                viewer_reactions.insert(pid, rt);
            }
        }
    }

    let base_url = state.public_base_url.trim_end_matches('/');
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let id: i32 = r.try_get("id").unwrap_or(0);
        let author_id: i32 = r.try_get("user_id").unwrap_or(0);
        let visibility: String = r
            .try_get("visibility")
            .unwrap_or_else(|_| "public".to_string());
        let media_file_id: String = r.try_get("media_file_id").unwrap_or_default();
        let media_url = build_playground_media_url(base_url, &media_file_id, &visibility);
        let created_at: DateTime<Utc> = r.try_get("created_at").unwrap_or_else(|_| Utc::now());
        let (reactions_count, reactions_breakdown) =
            breakdowns.get(&id).cloned().unwrap_or_default();
        let is_owner = viewer_id == Some(author_id);
        let author_email: String = r.try_get("author_email").unwrap_or_default();
        let author_email_visibility: String = r
            .try_get("author_email_visibility")
            .unwrap_or_else(|_| "private".to_string());
        let visible_email = if can_view_email(
            author_id,
            &author_email_visibility,
            viewer_id,
            &viewer_friend_ids,
        ) {
            Some(author_email)
        } else {
            None
        };

        items.push(PublicPostItem {
            id,
            post_type: r.try_get("post_type").unwrap_or_default(),
            content_text: r.try_get("content_text").unwrap_or_default(),
            style_preset: r.try_get("style_preset").unwrap_or_default(),
            text_style: r
                .try_get("text_style")
                .unwrap_or_else(|_| "classic".to_string()),
            text_align: r
                .try_get("text_align")
                .unwrap_or_else(|_| "center".to_string()),
            visibility,
            media_file_id,
            media_url,
            created_at: created_at.to_rfc3339(),
            author: PublicAuthor {
                id: author_id,
                name: r.try_get("author_name").unwrap_or_default(),
                avatar_url: r.try_get("author_avatar_url").unwrap_or_default(),
                email: visible_email,
            },
            reactions_count,
            reactions_breakdown,
            comments_count: r.try_get("comments_count").unwrap_or(0),
            viewer_reaction: viewer_reactions.get(&id).cloned(),
            can_edit: is_owner,
            can_delete: is_owner,
        });
    }

    let next_cursor = if has_more {
        items.last().map(|p| p.id.to_string())
    } else {
        None
    };
    let meta = crate::pagination::PageMeta::new(items.len(), limit, has_more, next_cursor);

    Ok(Json(ListPostsResponse { meta, items }))
}

pub async fn create_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<CreatePostRequest>,
) -> Result<(StatusCode, Json<PublicPostItem>), (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google untuk membuat postingan.",
        ));
    };

    let ip = extract_client_ip(&headers);
    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("post:user:{}", user.id),
        Duration::from_secs(3600),
        10,
        Some(Duration::from_secs(20)),
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }
    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("post:ip:{ip}"),
        Duration::from_secs(3600),
        25,
        None,
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let visibility = normalize_visibility(&payload.visibility)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Privasi postingan harus 'public', 'friends', atau 'private'."))?
        .to_string();

    let post_type = payload.post_type.trim().to_lowercase();
    let (content_text, style_preset, text_style, text_align, media_file_id, uploaded_media_vis) =
        match post_type.as_str() {
            "text" => {
                let text = sanitize_plain_text(&payload.content_text, MAX_TEXT_CHARS, false)
                    .map_err(|m| err(StatusCode::BAD_REQUEST, m))?;
                (
                    text,
                    String::new(),
                    "classic".to_string(),
                    "center".to_string(),
                    String::new(),
                    None,
                )
            }
            "styled_text" => {
                let text = sanitize_plain_text(&payload.content_text, MAX_STYLED_TEXT_CHARS, false)
                    .map_err(|m| err(StatusCode::BAD_REQUEST, m))?;
                let preset = payload.style_preset.trim().to_lowercase();
                if !ALLOWED_STYLE_PRESETS.contains(&preset.as_str()) {
                    return Err(err(
                        StatusCode::BAD_REQUEST,
                        "Preset background styled text tidak valid.",
                    ));
                }
                let tstyle = normalize_text_style(&payload.text_style)
                    .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Gaya font tidak valid."))?
                    .to_string();
                let talign = normalize_text_align(&payload.text_align)
                    .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Perataan teks tidak valid."))?
                    .to_string();
                (text, preset, tstyle, talign, String::new(), None)
            }
            "image" => {
                let text = sanitize_plain_text(&payload.content_text, MAX_TEXT_CHARS, true)
                    .map_err(|m| err(StatusCode::BAD_REQUEST, m))?;
                let fid = payload.media_file_id.trim().to_string();
                if !crate::media::valid_drive_id(&fid) {
                    return Err(err(
                        StatusCode::BAD_REQUEST,
                        "ID media gambar tidak valid.",
                    ));
                }
                let owned = sqlx::query(
                    "SELECT id, visibility FROM playground_media
                     WHERE drive_file_id = $1 AND user_id = $2 AND attached_post_id IS NULL",
                )
                .bind(&fid)
                .bind(user.id)
                .fetch_optional(&state.db)
                .await
                .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memverifikasi media."))?;

                let Some(media_row) = owned else {
                    return Err(err(
                        StatusCode::BAD_REQUEST,
                        "Media gambar tidak ditemukan atau bukan milik Anda.",
                    ));
                };
                let media_vis: String = media_row
                    .try_get("visibility")
                    .unwrap_or_else(|_| "public".to_string());
                (
                    text,
                    String::new(),
                    "classic".to_string(),
                    "center".to_string(),
                    fid,
                    Some(media_vis),
                )
            }
            _ => {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "Tipe post harus 'text', 'styled_text', atau 'image'.",
                ));
            }
        };

    if !content_text.is_empty() {
        let is_duplicate: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM playground_posts
                WHERE user_id = $1
                  AND content_text = $2
                  AND created_at > NOW() - INTERVAL '5 minutes'
            )",
        )
        .bind(user.id)
        .bind(&content_text)
        .fetch_one(&state.db)
        .await
        .unwrap_or(false);

        if is_duplicate {
            return Err(err(
                StatusCode::TOO_MANY_REQUESTS,
                "Postingan duplikat terdeteksi. Ubah teks atau tunggu beberapa menit.",
            ));
        }
    }

    let row = sqlx::query(
        "INSERT INTO playground_posts
            (user_id, post_type, content_text, style_preset, text_style, text_align, visibility, media_file_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING id, created_at",
    )
    .bind(user.id)
    .bind(&post_type)
    .bind(&content_text)
    .bind(&style_preset)
    .bind(&text_style)
    .bind(&text_align)
    .bind(&visibility)
    .bind(&media_file_id)
    .fetch_one(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("create playground post failed: {e}");
        err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan postingan.")
    })?;

    let post_id: i32 = row.try_get("id").unwrap_or(0);
    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());

    if !media_file_id.is_empty() {
        let _ = sqlx::query(
            "UPDATE playground_media SET attached_post_id = $1, visibility = $2 WHERE drive_file_id = $3",
        )
        .bind(post_id)
        .bind(&visibility)
        .bind(&media_file_id)
        .execute(&state.db)
        .await;

        if let Some(prev_vis) = uploaded_media_vis {
            let was_private = prev_vis == "private";
            let is_private = visibility == "private";
            if was_private != is_private {
                crate::media::sync_drive_anyone_permission(&state, &media_file_id, !is_private)
                    .await;
            }
        }
    }

    let base_url = state.public_base_url.trim_end_matches('/');
    let media_url = build_playground_media_url(base_url, &media_file_id, &visibility);

    Ok((
        StatusCode::CREATED,
        Json(PublicPostItem {
            id: post_id,
            post_type,
            content_text,
            style_preset,
            text_style,
            text_align,
            visibility,
            media_file_id,
            media_url,
            created_at: created_at.to_rfc3339(),
            author: PublicAuthor {
                id: user.id,
                name: user.name,
                avatar_url: user.avatar_url,
                email: if can_view_email(
                    user.id,
                    &user.email_visibility,
                    Some(user.id),
                    &HashSet::new(),
                ) {
                    Some(user.email.clone())
                } else {
                    None
                },
            },
            reactions_count: 0,
            reactions_breakdown: ReactionBreakdown::default(),
            comments_count: 0,
            viewer_reaction: None,
            can_edit: true,
            can_delete: true,
        }),
    ))
}

pub async fn delete_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let row = sqlx::query("SELECT user_id, media_file_id FROM playground_posts WHERE id = $1")
        .bind(post_id)
        .fetch_optional(&state.db)
        .await
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membaca post."))?;

    let Some(row) = row else {
        return Err(err(StatusCode::NOT_FOUND, "Postingan tidak ditemukan."));
    };

    let owner_id: i32 = row.try_get("user_id").unwrap_or(0);
    if owner_id != user.id {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Anda hanya dapat menghapus postingan Anda sendiri.",
        ));
    }

    let media_file_id: String = row.try_get("media_file_id").unwrap_or_default();
    sqlx::query("DELETE FROM playground_posts WHERE id = $1")
        .bind(post_id)
        .execute(&state.db)
        .await
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghapus postingan."))?;

    if !media_file_id.is_empty() {
        let _ = sqlx::query("DELETE FROM playground_media WHERE drive_file_id = $1")
            .bind(&media_file_id)
            .execute(&state.db)
            .await;
        crate::media::delete_drive_file_best_effort(&state, &media_file_id).await;
    }

    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub struct UpdatePostVisibilityResponse {
    pub ok: bool,
    pub post_id: i32,
    pub visibility: String,
    pub media_url: Option<String>,
}

pub async fn update_post_visibility(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
    Json(payload): Json<UpdatePostVisibilityRequest>,
) -> Result<Json<UpdatePostVisibilityResponse>, (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("post-vis:user:{}", user.id),
        Duration::from_secs(300),
        30,
        None,
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let new_visibility = normalize_visibility(&payload.visibility).ok_or_else(|| {
        err(
            StatusCode::BAD_REQUEST,
            "Privasi postingan harus 'public', 'friends', atau 'private'.",
        )
    })?;

    let row = sqlx::query(
        "SELECT user_id, visibility, media_file_id FROM playground_posts WHERE id = $1",
    )
    .bind(post_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membaca postingan."))?;

    let Some(row) = row else {
        return Err(err(StatusCode::NOT_FOUND, "Postingan tidak ditemukan."));
    };

    let owner_id: i32 = row.try_get("user_id").unwrap_or(0);
    if owner_id != user.id {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Anda hanya dapat mengubah privasi postingan Anda sendiri.",
        ));
    }

    let old_visibility: String = row
        .try_get("visibility")
        .unwrap_or_else(|_| "public".to_string());
    let media_file_id: String = row.try_get("media_file_id").unwrap_or_default();

    if old_visibility != new_visibility {
        sqlx::query("UPDATE playground_posts SET visibility = $1 WHERE id = $2")
            .bind(new_visibility)
            .bind(post_id)
            .execute(&state.db)
            .await
            .map_err(|_| {
                err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Gagal memperbarui privasi postingan.",
                )
            })?;

        if !media_file_id.is_empty() {
            let _ = sqlx::query(
                "UPDATE playground_media SET visibility = $1 WHERE drive_file_id = $2",
            )
            .bind(new_visibility)
            .bind(&media_file_id)
            .execute(&state.db)
            .await;

            let was_private = old_visibility == "private";
            let is_private = new_visibility == "private";
            if was_private != is_private {
                crate::media::sync_drive_anyone_permission(&state, &media_file_id, !is_private)
                    .await;
            }
        }
    }

    let base_url = state.public_base_url.trim_end_matches('/');
    let media_url = build_playground_media_url(base_url, &media_file_id, new_visibility);

    Ok(Json(UpdatePostVisibilityResponse {
        ok: true,
        post_id,
        visibility: new_visibility.to_string(),
        media_url,
    }))
}

pub async fn serve_private_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<axum::response::Response, StatusCode> {
    if !crate::media::valid_drive_id(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let viewer = verify_playground_user(&state, &headers).await;
    let is_admin = crate::auth::verify_admin_request(&state, &headers)
        .await
        .is_some();

    if viewer.is_none() && !is_admin {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let row = sqlx::query("SELECT user_id, visibility FROM playground_media WHERE drive_file_id = $1")
        .bind(&id)
        .fetch_optional(&state.db)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(row) = row else {
        return Err(StatusCode::NOT_FOUND);
    };

    let owner_id: i32 = row.try_get("user_id").unwrap_or(0);
    let visibility: String = row
        .try_get("visibility")
        .unwrap_or_else(|_| "public".to_string());

    if !is_admin {
        let viewer_id = viewer.as_ref().map(|u| u.id);
        if !can_view_post(&state.db, owner_id, &visibility, viewer_id).await {
            return Err(StatusCode::FORBIDDEN);
        }
    }

    crate::media::stream_drive_file_response(&state, &id, "private, no-store").await
}

pub async fn toggle_reaction(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
    Json(payload): Json<ReactRequest>,
) -> Result<Json<ReactResponse>, (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google untuk memberi reaction.",
        ));
    };

    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("react:user:{}", user.id),
        Duration::from_secs(300),
        60,
        None,
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let rtype = payload.reaction_type.trim().to_lowercase();
    if !ALLOWED_REACTIONS.contains(&rtype.as_str()) {
        return Err(err(StatusCode::BAD_REQUEST, "Tipe reaction tidak valid."));
    }

    let post_row = sqlx::query(
        "SELECT p.user_id, p.visibility
         FROM playground_posts p
         JOIN playground_users u ON u.id = p.user_id
         WHERE p.id = $1 AND u.status = 'active'",
    )
    .bind(post_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa postingan."))?;

    let Some(post_row) = post_row else {
        return Err(err(StatusCode::NOT_FOUND, "Postingan tidak ditemukan."));
    };

    let author_id: i32 = post_row.try_get("user_id").unwrap_or(0);
    let visibility: String = post_row
        .try_get("visibility")
        .unwrap_or_else(|_| "public".to_string());
    if !can_view_post(&state.db, author_id, &visibility, Some(user.id)).await {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Anda tidak memiliki izin melihat postingan ini.",
        ));
    }

    let existing: Option<String> = sqlx::query_scalar(
        "SELECT reaction_type FROM playground_reactions WHERE post_id = $1 AND user_id = $2",
    )
    .bind(post_id)
    .bind(user.id)
    .fetch_optional(&state.db)
    .await
    .unwrap_or(None);

    let viewer_reaction = if existing.as_deref() == Some(rtype.as_str()) {
        sqlx::query("DELETE FROM playground_reactions WHERE post_id = $1 AND user_id = $2")
            .bind(post_id)
            .bind(user.id)
            .execute(&state.db)
            .await
            .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membatalkan reaction."))?;
        None
    } else {
        sqlx::query(
            "INSERT INTO playground_reactions (post_id, user_id, reaction_type, created_at)
             VALUES ($1, $2, $3, NOW())
             ON CONFLICT (post_id, user_id) DO UPDATE
             SET reaction_type = EXCLUDED.reaction_type, created_at = NOW()",
        )
        .bind(post_id)
        .bind(user.id)
        .bind(&rtype)
        .execute(&state.db)
        .await
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan reaction."))?;
        Some(rtype)
    };

    let breakdowns = load_reaction_breakdowns(&state.db, &[post_id]).await;
    let (reactions_count, reactions_breakdown) =
        breakdowns.get(&post_id).cloned().unwrap_or_default();

    Ok(Json(ReactResponse {
        ok: true,
        post_id,
        viewer_reaction,
        reactions_count,
        reactions_breakdown,
    }))
}

pub async fn list_comments(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
    Query(query): Query<ListCommentsQuery>,
) -> Result<Json<ListCommentsResponse>, StatusCode> {
    let viewer = verify_playground_user(&state, &headers).await;
    let viewer_id = viewer.as_ref().map(|u| u.id);
    let limit = crate::pagination::clamp_limit(query.limit, 100, 200);
    let cursor = crate::pagination::parse_i32_cursor(query.cursor.as_deref());

    let post_row = sqlx::query(
        "SELECT p.user_id, p.visibility
         FROM playground_posts p
         JOIN playground_users u ON u.id = p.user_id
         WHERE p.id = $1 AND u.status = 'active'",
    )
    .bind(post_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(post_row) = post_row else {
        return Err(StatusCode::NOT_FOUND);
    };

    let post_owner_id: i32 = post_row.try_get("user_id").unwrap_or(0);
    let visibility: String = post_row
        .try_get("visibility")
        .unwrap_or_else(|_| "public".to_string());
    if !can_view_post(&state.db, post_owner_id, &visibility, viewer_id).await {
        return Err(StatusCode::FORBIDDEN);
    }

    let rows = sqlx::query(
        "SELECT c.id, c.post_id, c.user_id, c.content_text, c.created_at, c.updated_at,
                u.name AS author_name, u.avatar_url AS author_avatar_url,
                u.email AS author_email, u.email_visibility AS author_email_visibility
         FROM playground_comments c
         JOIN playground_users u ON u.id = c.user_id
         WHERE c.post_id = $1 AND u.status = 'active'
           AND ($2::int IS NULL OR c.id > $2)
         ORDER BY c.id ASC
         LIMIT $3",
    )
    .bind(post_id)
    .bind(cursor)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let viewer_friend_ids = match viewer_id {
        Some(vid) => load_accepted_friend_ids(&state.db, vid).await,
        None => HashSet::new(),
    };

    let items: Vec<PublicCommentItem> = rows
        .into_iter()
        .map(|r| {
            let author_id: i32 = r.try_get("user_id").unwrap_or(0);
            let created_at: DateTime<Utc> =
                r.try_get("created_at").unwrap_or_else(|_| Utc::now());
            let updated_at: Option<DateTime<Utc>> = r.try_get("updated_at").ok().flatten();
            let author_email: String = r.try_get("author_email").unwrap_or_default();
            let author_email_visibility: String = r
                .try_get("author_email_visibility")
                .unwrap_or_else(|_| "private".to_string());
            let visible_email = if can_view_email(
                author_id,
                &author_email_visibility,
                viewer_id,
                &viewer_friend_ids,
            ) {
                Some(author_email)
            } else {
                None
            };
            PublicCommentItem {
                id: r.try_get("id").unwrap_or(0),
                post_id: r.try_get("post_id").unwrap_or(post_id),
                content_text: r.try_get("content_text").unwrap_or_default(),
                created_at: created_at.to_rfc3339(),
                updated_at: updated_at.map(|dt| dt.to_rfc3339()),
                author: PublicAuthor {
                    id: author_id,
                    name: r.try_get("author_name").unwrap_or_default(),
                    avatar_url: r.try_get("author_avatar_url").unwrap_or_default(),
                    email: visible_email,
                },
                can_edit: viewer_id == Some(author_id),
                can_delete: viewer_id == Some(author_id) || viewer_id == Some(post_owner_id),
            }
        })
        .collect();

    let next_cursor = if has_more {
        items.last().map(|c| c.id.to_string())
    } else {
        None
    };
    let meta = crate::pagination::PageMeta::new(items.len(), limit, has_more, next_cursor);
    Ok(Json(ListCommentsResponse { meta, items }))
}

pub async fn create_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
    Json(payload): Json<CreateCommentRequest>,
) -> Result<(StatusCode, Json<PublicCommentItem>), (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google untuk berkomentar.",
        ));
    };

    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("comment:user:{}", user.id),
        Duration::from_secs(3600),
        30,
        Some(Duration::from_secs(5)),
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let post_row = sqlx::query(
        "SELECT p.user_id, p.visibility
         FROM playground_posts p
         JOIN playground_users u ON u.id = p.user_id
         WHERE p.id = $1 AND u.status = 'active'",
    )
    .bind(post_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa postingan."))?;

    let Some(post_row) = post_row else {
        return Err(err(StatusCode::NOT_FOUND, "Postingan tidak ditemukan."));
    };

    let author_id: i32 = post_row.try_get("user_id").unwrap_or(0);
    let visibility: String = post_row
        .try_get("visibility")
        .unwrap_or_else(|_| "public".to_string());
    if !can_view_post(&state.db, author_id, &visibility, Some(user.id)).await {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Anda tidak memiliki izin mengomentari postingan ini.",
        ));
    }

    let content_text = sanitize_plain_text(&payload.content_text, MAX_COMMENT_CHARS, false)
        .map_err(|m| err(StatusCode::BAD_REQUEST, m))?;

    let is_duplicate: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM playground_comments
            WHERE post_id = $1 AND user_id = $2
              AND content_text = $3
              AND created_at > NOW() - INTERVAL '2 minutes'
        )",
    )
    .bind(post_id)
    .bind(user.id)
    .bind(&content_text)
    .fetch_one(&state.db)
    .await
    .unwrap_or(false);

    if is_duplicate {
        return Err(err(
            StatusCode::TOO_MANY_REQUESTS,
            "Komentar duplikat terdeteksi. Tunggu beberapa saat.",
        ));
    }

    let row = sqlx::query(
        "INSERT INTO playground_comments (post_id, user_id, content_text)
         VALUES ($1, $2, $3)
         RETURNING id, created_at",
    )
    .bind(post_id)
    .bind(user.id)
    .bind(&content_text)
    .fetch_one(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan komentar."))?;

    let comment_id: i32 = row.try_get("id").unwrap_or(0);
    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());

    Ok((
        StatusCode::CREATED,
        Json(PublicCommentItem {
            id: comment_id,
            post_id,
            content_text,
            created_at: created_at.to_rfc3339(),
            updated_at: None,
            author: PublicAuthor {
                id: user.id,
                name: user.name,
                avatar_url: user.avatar_url,
                email: if can_view_email(
                    user.id,
                    &user.email_visibility,
                    Some(user.id),
                    &HashSet::new(),
                ) {
                    Some(user.email.clone())
                } else {
                    None
                },
            },
            can_edit: true,
            can_delete: true,
        }),
    ))
}

pub async fn update_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(comment_id): Path<i32>,
    Json(payload): Json<CreateCommentRequest>,
) -> Result<Json<PublicCommentItem>, (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "Silakan login dengan akun Google terlebih dahulu.",
        ));
    };

    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("edit_comment:user:{}", user.id),
        Duration::from_secs(3600),
        40,
        Some(Duration::from_secs(3)),
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let row = sqlx::query(
        "SELECT c.id, c.post_id, c.user_id, c.created_at, p.user_id AS post_owner_id
         FROM playground_comments c
         JOIN playground_posts p ON p.id = c.post_id
         WHERE c.id = $1",
    )
    .bind(comment_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa komentar."))?;

    let Some(row) = row else {
        return Err(err(StatusCode::NOT_FOUND, "Komentar tidak ditemukan."));
    };

    let owner_id: i32 = row.try_get("user_id").unwrap_or(0);
    if owner_id != user.id {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Anda hanya dapat mengedit komentar milik Anda sendiri.",
        ));
    }

    let content_text = sanitize_plain_text(&payload.content_text, MAX_COMMENT_CHARS, false)
        .map_err(|m| err(StatusCode::BAD_REQUEST, m))?;

    let now = Utc::now();
    sqlx::query(
        "UPDATE playground_comments
         SET content_text = $1, updated_at = $2
         WHERE id = $3",
    )
    .bind(&content_text)
    .bind(now)
    .bind(comment_id)
    .execute(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui komentar."))?;

    let post_id: i32 = row.try_get("post_id").unwrap_or(0);
    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or(now);

    Ok(Json(PublicCommentItem {
        id: comment_id,
        post_id,
        content_text,
        created_at: created_at.to_rfc3339(),
        updated_at: Some(now.to_rfc3339()),
        author: PublicAuthor {
            id: user.id,
            name: user.name,
            avatar_url: user.avatar_url,
            email: if can_view_email(
                user.id,
                &user.email_visibility,
                Some(user.id),
                &HashSet::new(),
            ) {
                Some(user.email.clone())
            } else {
                None
            },
        },
        can_edit: true,
        can_delete: true,
    }))
}

pub async fn delete_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(comment_id): Path<i32>,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let row = sqlx::query(
        "SELECT c.user_id AS comment_owner_id, p.user_id AS post_owner_id
         FROM playground_comments c
         JOIN playground_posts p ON p.id = c.post_id
         WHERE c.id = $1",
    )
    .bind(comment_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa komentar."))?;

    let Some(row) = row else {
        return Err(err(StatusCode::NOT_FOUND, "Komentar tidak ditemukan."));
    };

    let comment_owner_id: i32 = row.try_get("comment_owner_id").unwrap_or(0);
    let post_owner_id: i32 = row.try_get("post_owner_id").unwrap_or(0);
    if user.id != comment_owner_id && user.id != post_owner_id {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Anda tidak memiliki izin untuk menghapus komentar ini.",
        ));
    }

    sqlx::query("DELETE FROM playground_comments WHERE id = $1")
        .bind(comment_id)
        .execute(&state.db)
        .await
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghapus komentar."))?;

    Ok(StatusCode::NO_CONTENT)
}

// =============================================================================
// ADMIN DASHBOARD INSPECTION & MODERATION ENDPOINTS
// =============================================================================

pub async fn admin_list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AdminListUsersQuery>,
) -> Result<Json<AdminListUsersResponse>, StatusCode> {
    if crate::auth::verify_admin_request(&state, &headers)
        .await
        .is_none()
    {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let limit = crate::pagination::clamp_limit(query.limit, 50, 100);
    let cursor = crate::pagination::decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor
        .as_ref()
        .and_then(|(_, id)| id.parse::<i32>().ok());

    let rows = sqlx::query(
        "SELECT u.id, u.email, u.name, u.avatar_url, u.status, u.created_at, u.last_login_at,
                (SELECT COUNT(*)::bigint FROM playground_posts p WHERE p.user_id = u.id) AS posts_count,
                (SELECT COUNT(*)::bigint FROM playground_comments c WHERE c.user_id = u.id) AS comments_count,
                (SELECT COUNT(*)::bigint FROM playground_reactions r WHERE r.user_id = u.id) AS reactions_given_count,
                (SELECT COUNT(*)::bigint
                 FROM playground_reactions r
                 JOIN playground_posts p ON p.id = r.post_id
                 WHERE p.user_id = u.id) AS reactions_received_count
         FROM playground_users u
         WHERE ($1::bigint IS NULL OR (u.last_login_at, u.id) < (to_timestamp($1::double precision / 1000000.0), $2::int))
         ORDER BY u.last_login_at DESC, u.id DESC
         LIMIT $3",
    )
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("admin list playground users failed: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut last_cursor: Option<String> = None;
    let mut users = Vec::with_capacity(page_rows.len());
    for r in page_rows {
        let id: i32 = r.try_get("id").unwrap_or(0);
        let created_at: DateTime<Utc> =
            r.try_get("created_at").unwrap_or_else(|_| Utc::now());
        let last_login_at: DateTime<Utc> =
            r.try_get("last_login_at").unwrap_or_else(|_| Utc::now());
        last_cursor = Some(crate::pagination::encode_ts_cursor(
            last_login_at.timestamp_micros(),
            &id.to_string(),
        ));
        users.push(AdminPlaygroundUserItem {
            id,
            email: r.try_get("email").unwrap_or_default(),
            name: r.try_get("name").unwrap_or_default(),
            avatar_url: r.try_get("avatar_url").unwrap_or_default(),
            status: r.try_get("status").unwrap_or_default(),
            created_at: created_at.to_rfc3339(),
            last_login_at: last_login_at.to_rfc3339(),
            posts_count: r.try_get("posts_count").unwrap_or(0),
            comments_count: r.try_get("comments_count").unwrap_or(0),
            reactions_given_count: r.try_get("reactions_given_count").unwrap_or(0),
            reactions_received_count: r.try_get("reactions_received_count").unwrap_or(0),
        });
    }

    let meta = crate::pagination::PageMeta::new(
        users.len(),
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );

    Ok(Json(AdminListUsersResponse { meta, users }))
}

pub async fn admin_update_user_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<i32>,
    Json(payload): Json<AdminUpdateUserRequest>,
) -> Result<Json<AdminPlaygroundUserItem>, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let status = payload.status.trim().to_lowercase();
    if !matches!(status.as_str(), "active" | "banned") {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Status harus 'active' atau 'banned'.",
        ));
    }

    let row = sqlx::query(
        "UPDATE playground_users SET status = $1 WHERE id = $2
         RETURNING id, email, name, avatar_url, status, created_at, last_login_at",
    )
    .bind(&status)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui status user."))?;

    let Some(row) = row else {
        return Err(err(StatusCode::NOT_FOUND, "User Playground tidak ditemukan."));
    };

    if status == "banned" {
        let _ = sqlx::query("DELETE FROM playground_sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(&state.db)
            .await;
    }

    let email: String = row.try_get("email").unwrap_or_default();
    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "playground.user.status",
        &admin_user,
        &ip,
        &format!("Ubah status user Playground '{email}' -> {status}"),
    )
    .await;

    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    let last_login_at: DateTime<Utc> =
        row.try_get("last_login_at").unwrap_or_else(|_| Utc::now());

    Ok(Json(AdminPlaygroundUserItem {
        id: row.try_get("id").unwrap_or(user_id),
        email,
        name: row.try_get("name").unwrap_or_default(),
        avatar_url: row.try_get("avatar_url").unwrap_or_default(),
        status,
        created_at: created_at.to_rfc3339(),
        last_login_at: last_login_at.to_rfc3339(),
        posts_count: 0,
        comments_count: 0,
        reactions_given_count: 0,
        reactions_received_count: 0,
    }))
}

pub async fn admin_list_posts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AdminListPostsQuery>,
) -> Result<Json<AdminListPostsResponse>, StatusCode> {
    if crate::auth::verify_admin_request(&state, &headers)
        .await
        .is_none()
    {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let limit = crate::pagination::clamp_limit(query.limit, 50, 100);
    let cursor = crate::pagination::parse_i32_cursor(query.cursor.as_deref());
    let q_pattern = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{s}%"));

    let rows = sqlx::query(
        "SELECT p.id, p.user_id, p.post_type, p.content_text, p.style_preset,
                p.text_style, p.text_align, p.visibility, p.media_file_id, p.created_at,
                u.name AS author_name, u.email AS author_email, u.avatar_url AS author_avatar_url, u.status AS author_status
         FROM playground_posts p
         JOIN playground_users u ON u.id = p.user_id
         WHERE ($1::int IS NULL OR p.user_id = $1)
           AND ($2::text IS NULL OR p.content_text ILIKE $2 OR u.name ILIKE $2 OR u.email ILIKE $2)
           AND ($3::int IS NULL OR p.id < $3)
         ORDER BY p.id DESC
         LIMIT $4",
    )
    .bind(query.user_id)
    .bind(q_pattern)
    .bind(cursor)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("admin list playground posts failed: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let has_more = rows.len() as i64 > limit;
    let rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let post_ids: Vec<i32> = rows
        .iter()
        .filter_map(|r| r.try_get::<i32, _>("id").ok())
        .collect();

    let breakdowns = load_reaction_breakdowns(&state.db, &post_ids).await;

    let mut reactions_by_post: HashMap<i32, Vec<AdminReactionUserItem>> = HashMap::new();
    let mut comments_by_post: HashMap<i32, Vec<AdminCommentItem>> = HashMap::new();

    if !post_ids.is_empty() {
        let rrows = sqlx::query(
            "SELECT r.post_id, r.user_id, r.reaction_type, r.created_at,
                    u.name, u.email, u.avatar_url
             FROM playground_reactions r
             JOIN playground_users u ON u.id = r.user_id
             WHERE r.post_id = ANY($1)
             ORDER BY r.created_at DESC",
        )
        .bind(&post_ids)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();

        for rr in rrows {
            let pid: i32 = rr.try_get("post_id").unwrap_or(0);
            let created_at: DateTime<Utc> =
                rr.try_get("created_at").unwrap_or_else(|_| Utc::now());
            reactions_by_post
                .entry(pid)
                .or_default()
                .push(AdminReactionUserItem {
                    user_id: rr.try_get("user_id").unwrap_or(0),
                    name: rr.try_get("name").unwrap_or_default(),
                    email: rr.try_get("email").unwrap_or_default(),
                    avatar_url: rr.try_get("avatar_url").unwrap_or_default(),
                    reaction_type: rr.try_get("reaction_type").unwrap_or_default(),
                    created_at: created_at.to_rfc3339(),
                });
        }

        let crows = sqlx::query(
            "SELECT c.id, c.post_id, c.user_id, c.content_text, c.created_at, c.updated_at,
                    u.name AS author_name, u.email AS author_email, u.avatar_url AS author_avatar_url
             FROM playground_comments c
             JOIN playground_users u ON u.id = c.user_id
             WHERE c.post_id = ANY($1)
             ORDER BY c.created_at ASC, c.id ASC",
        )
        .bind(&post_ids)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();

        for cr in crows {
            let pid: i32 = cr.try_get("post_id").unwrap_or(0);
            let created_at: DateTime<Utc> =
                cr.try_get("created_at").unwrap_or_else(|_| Utc::now());
            let updated_at: Option<DateTime<Utc>> = cr.try_get("updated_at").ok().flatten();
            comments_by_post
                .entry(pid)
                .or_default()
                .push(AdminCommentItem {
                    id: cr.try_get("id").unwrap_or(0),
                    post_id: pid,
                    user_id: cr.try_get("user_id").unwrap_or(0),
                    author_name: cr.try_get("author_name").unwrap_or_default(),
                    author_email: cr.try_get("author_email").unwrap_or_default(),
                    author_avatar_url: cr.try_get("author_avatar_url").unwrap_or_default(),
                    content_text: cr.try_get("content_text").unwrap_or_default(),
                    created_at: created_at.to_rfc3339(),
                    updated_at: updated_at.map(|dt| dt.to_rfc3339()),
                });
        }
    }

    let base_url = state.public_base_url.trim_end_matches('/');
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let id: i32 = r.try_get("id").unwrap_or(0);
        let visibility: String = r
            .try_get("visibility")
            .unwrap_or_else(|_| "public".to_string());
        let media_file_id: String = r.try_get("media_file_id").unwrap_or_default();
        let media_url = build_playground_media_url(base_url, &media_file_id, &visibility);
        let created_at: DateTime<Utc> = r.try_get("created_at").unwrap_or_else(|_| Utc::now());
        let (reactions_count, reactions_breakdown) =
            breakdowns.get(&id).cloned().unwrap_or_default();
        let reactions_users = reactions_by_post.remove(&id).unwrap_or_default();
        let comments = comments_by_post.remove(&id).unwrap_or_default();
        let comments_count = comments.len() as i64;

        items.push(AdminPlaygroundPostItem {
            id,
            post_type: r.try_get("post_type").unwrap_or_default(),
            content_text: r.try_get("content_text").unwrap_or_default(),
            style_preset: r.try_get("style_preset").unwrap_or_default(),
            text_style: r
                .try_get("text_style")
                .unwrap_or_else(|_| "classic".to_string()),
            text_align: r
                .try_get("text_align")
                .unwrap_or_else(|_| "center".to_string()),
            visibility,
            media_file_id,
            media_url,
            created_at: created_at.to_rfc3339(),
            author: AdminAuthorInfo {
                id: r.try_get("user_id").unwrap_or(0),
                name: r.try_get("author_name").unwrap_or_default(),
                email: r.try_get("author_email").unwrap_or_default(),
                avatar_url: r.try_get("author_avatar_url").unwrap_or_default(),
                status: r.try_get("author_status").unwrap_or_default(),
            },
            reactions_count,
            reactions_breakdown,
            reactions_users,
            comments_count,
            comments,
        });
    }

    let next_cursor = if has_more {
        items.last().map(|p| p.id.to_string())
    } else {
        None
    };
    let meta = crate::pagination::PageMeta::new(items.len(), limit, has_more, next_cursor);
    Ok(Json(AdminListPostsResponse { meta, items }))
}

pub async fn admin_delete_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(post_id): Path<i32>,
) -> StatusCode {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return StatusCode::UNAUTHORIZED;
    };

    let Ok(row) = sqlx::query("SELECT media_file_id FROM playground_posts WHERE id = $1")
        .bind(post_id)
        .fetch_optional(&state.db)
        .await
    else {
        return StatusCode::INTERNAL_SERVER_ERROR;
    };

    let Some(row) = row else {
        return StatusCode::NOT_FOUND;
    };

    let media_file_id: String = row.try_get("media_file_id").unwrap_or_default();
    if sqlx::query("DELETE FROM playground_posts WHERE id = $1")
        .bind(post_id)
        .execute(&state.db)
        .await
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR;
    }

    if !media_file_id.is_empty() {
        let _ = sqlx::query("DELETE FROM playground_media WHERE drive_file_id = $1")
            .bind(&media_file_id)
            .execute(&state.db)
            .await;
        crate::media::delete_drive_file_best_effort(&state, &media_file_id).await;
    }

    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "playground.post.moderated",
        &admin_user,
        &ip,
        &format!("Admin menghapus post Playground #{post_id}"),
    )
    .await;

    StatusCode::NO_CONTENT
}

pub async fn admin_delete_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(comment_id): Path<i32>,
) -> StatusCode {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return StatusCode::UNAUTHORIZED;
    };

    let Ok(res) = sqlx::query("DELETE FROM playground_comments WHERE id = $1")
        .bind(comment_id)
        .execute(&state.db)
        .await
    else {
        return StatusCode::INTERNAL_SERVER_ERROR;
    };

    if res.rows_affected() == 0 {
        return StatusCode::NOT_FOUND;
    }

    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "playground.comment.moderated",
        &admin_user,
        &ip,
        &format!("Admin menghapus komentar Playground #{comment_id}"),
    )
    .await;

    StatusCode::NO_CONTENT
}

// --- Mutual Friendship Handlers ---

pub async fn get_playground_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<i32>,
) -> Result<Json<PublicUserProfile>, (StatusCode, Json<ApiError>)> {
    let viewer = verify_playground_user(&state, &headers).await;
    let viewer_id = viewer.as_ref().map(|u| u.id);

    let row = sqlx::query(
        "SELECT id, name, avatar_url, email, email_visibility, created_at
         FROM playground_users
         WHERE id = $1 AND status = 'active'",
    )
    .bind(user_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat pengguna."))?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "Pengguna tidak ditemukan."))?;

    let id: i32 = row.try_get("id").unwrap_or(user_id);
    let name: String = row.try_get("name").unwrap_or_default();
    let avatar_url: String = row.try_get("avatar_url").unwrap_or_default();
    let raw_email: String = row.try_get("email").unwrap_or_default();
    let email_visibility: String = row
        .try_get("email_visibility")
        .unwrap_or_else(|_| "private".to_string());
    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());

    let friend_ids = match viewer_id {
        Some(vid) => load_accepted_friend_ids(&state.db, vid).await,
        None => HashSet::new(),
    };
    let email = if can_view_email(id, &email_visibility, viewer_id, &friend_ids) {
        Some(raw_email)
    } else {
        None
    };

    let relation = match viewer_id {
        Some(vid) if vid == id => "self".to_string(),
        Some(vid) => {
            let (low, high) = if vid < id { (vid, id) } else { (id, vid) };
            let rel_row = sqlx::query(
                "SELECT status, requester_id, addressee_id
                 FROM playground_friendships
                 WHERE LEAST(requester_id, addressee_id) = $1
                   AND GREATEST(requester_id, addressee_id) = $2
                 LIMIT 1",
            )
            .bind(low)
            .bind(high)
            .fetch_optional(&state.db)
            .await
            .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa relasi."))?;
            match rel_row {
                None => "none".to_string(),
                Some(r) => {
                    let status: String = r.try_get("status").unwrap_or_default();
                    let requester_id: i32 = r.try_get("requester_id").unwrap_or(0);
                    let addressee_id: i32 = r.try_get("addressee_id").unwrap_or(0);
                    if status == "accepted" {
                        "friend".to_string()
                    } else if status == "pending" && requester_id == vid {
                        "request_sent".to_string()
                    } else if status == "pending" && addressee_id == vid {
                        "request_received".to_string()
                    } else {
                        "none".to_string()
                    }
                }
            }
        }
        None => "none".to_string(),
    };

    let friends_row = sqlx::query(
        "SELECT COUNT(*) AS friends_count
         FROM playground_friendships
         WHERE status = 'accepted' AND (requester_id = $1 OR addressee_id = $1)",
    )
    .bind(id)
    .fetch_one(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghitung teman."))?;
    let friends_count: i64 = friends_row.try_get("friends_count").unwrap_or(0);

    let posts_row = sqlx::query(
        "SELECT COUNT(*) AS posts_count
         FROM playground_posts p
         WHERE p.user_id = $1
           AND (
             p.visibility = 'public'
             OR ($2::int IS NOT NULL AND p.user_id = $2)
             OR (
               $2::int IS NOT NULL
               AND p.visibility = 'friends'
               AND EXISTS (
                 SELECT 1 FROM playground_friendships f
                 WHERE f.status = 'accepted'
                   AND LEAST(f.requester_id, f.addressee_id) = LEAST($2::int, p.user_id)
                   AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($2::int, p.user_id)
               )
             )
           )",
    )
    .bind(id)
    .bind(viewer_id)
    .fetch_one(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghitung postingan."))?;
    let posts_count: i64 = posts_row.try_get("posts_count").unwrap_or(0);

    Ok(Json(PublicUserProfile {
        id,
        name,
        avatar_url,
        email,
        created_at: created_at.to_rfc3339(),
        relation,
        friends_count,
        posts_count,
    }))
}

pub async fn list_friends(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<FriendsListQuery>,
) -> Result<Json<FriendsListResponse>, StatusCode> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    let limit = crate::pagination::clamp_limit(query.limit, 100, 200);
    let cursor = crate::pagination::decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor
        .as_ref()
        .and_then(|(_, id)| id.parse::<i32>().ok());

    let rows = sqlx::query(
        "SELECT f.id, f.requester_id, f.addressee_id, f.status, f.updated_at,
                u.id AS peer_id, u.name AS peer_name, u.avatar_url AS peer_avatar_url
         FROM playground_friendships f
         JOIN playground_users u
           ON u.id = CASE WHEN f.requester_id = $1 THEN f.addressee_id ELSE f.requester_id END
         WHERE (f.requester_id = $1 OR f.addressee_id = $1)
           AND u.status = 'active'
           AND ($2::bigint IS NULL OR (f.updated_at, f.id) < (to_timestamp($2::double precision / 1000000.0), $3::int))
         ORDER BY f.updated_at DESC, f.id DESC
         LIMIT $4",
    )
    .bind(user.id)
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut last_cursor: Option<String> = None;
    let mut friends = Vec::new();
    let mut incoming_requests = Vec::new();
    let mut outgoing_requests = Vec::new();

    for r in page_rows {
        let friendship_id: i32 = r.try_get("id").unwrap_or(0);
        let requester_id: i32 = r.try_get("requester_id").unwrap_or(0);
        let status: String = r.try_get("status").unwrap_or_default();
        let updated_at: DateTime<Utc> = r.try_get("updated_at").unwrap_or_else(|_| Utc::now());
        let peer_id: i32 = r.try_get("peer_id").unwrap_or(0);
        let name: String = r.try_get("peer_name").unwrap_or_default();
        let avatar_url: String = r.try_get("peer_avatar_url").unwrap_or_default();
        last_cursor = Some(crate::pagination::encode_ts_cursor(
            updated_at.timestamp_micros(),
            &friendship_id.to_string(),
        ));

        if status == "accepted" {
            friends.push(FriendUserItem {
                id: peer_id,
                name,
                avatar_url,
                relationship: "friends".to_string(),
                since: Some(updated_at.to_rfc3339()),
            });
        } else if status == "pending" {
            if requester_id == user.id {
                outgoing_requests.push(FriendUserItem {
                    id: peer_id,
                    name,
                    avatar_url,
                    relationship: "outgoing_pending".to_string(),
                    since: Some(updated_at.to_rfc3339()),
                });
            } else {
                incoming_requests.push(FriendUserItem {
                    id: peer_id,
                    name,
                    avatar_url,
                    relationship: "incoming_pending".to_string(),
                    since: Some(updated_at.to_rfc3339()),
                });
            }
        }
    }

    let count = friends.len() + incoming_requests.len() + outgoing_requests.len();
    let meta = crate::pagination::PageMeta::new(
        count,
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );

    Ok(Json(FriendsListResponse {
        meta,
        friends,
        incoming_requests,
        outgoing_requests,
    }))
}

pub async fn discover_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DiscoverUsersQuery>,
) -> Result<Json<DiscoverUsersResponse>, StatusCode> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(StatusCode::UNAUTHORIZED);
    };

    let limit = crate::pagination::clamp_limit(query.limit, 20, 50);
    let cursor = crate::pagination::decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor
        .as_ref()
        .and_then(|(_, id)| id.parse::<i32>().ok());
    let q_pattern = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{s}%"));

    let rows = sqlx::query(
        "SELECT u.id, u.name, u.avatar_url, u.last_login_at,
                f.status AS rel_status, f.requester_id
         FROM playground_users u
         LEFT JOIN playground_friendships f
           ON LEAST(f.requester_id, f.addressee_id) = LEAST($1::int, u.id)
          AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($1::int, u.id)
         WHERE u.id != $1
           AND u.status = 'active'
           AND ($2::text IS NULL OR u.name ILIKE $2)
           AND ($3::bigint IS NULL OR (u.last_login_at, u.id) < (to_timestamp($3::double precision / 1000000.0), $4::int))
         ORDER BY u.last_login_at DESC, u.id DESC
         LIMIT $5",
    )
    .bind(user.id)
    .bind(q_pattern)
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut last_cursor: Option<String> = None;
    let items: Vec<FriendUserItem> = page_rows
        .into_iter()
        .map(|r| {
            let id: i32 = r.try_get("id").unwrap_or(0);
            let last_login_at: DateTime<Utc> =
                r.try_get("last_login_at").unwrap_or_else(|_| Utc::now());
            last_cursor = Some(crate::pagination::encode_ts_cursor(
                last_login_at.timestamp_micros(),
                &id.to_string(),
            ));
            let rel_status: Option<String> = r.try_get("rel_status").ok().flatten();
            let requester_id: Option<i32> = r.try_get("requester_id").ok().flatten();
            let relationship = match rel_status.as_deref() {
                Some("accepted") => "friends",
                Some("pending") if requester_id == Some(user.id) => "outgoing_pending",
                Some("pending") => "incoming_pending",
                _ => "none",
            }
            .to_string();

            FriendUserItem {
                id,
                name: r.try_get("name").unwrap_or_default(),
                avatar_url: r.try_get("avatar_url").unwrap_or_default(),
                relationship,
                since: None,
            }
        })
        .collect();

    let meta = crate::pagination::PageMeta::new(
        items.len(),
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );

    Ok(Json(DiscoverUsersResponse { meta, items }))
}

#[derive(Serialize)]
pub struct FriendActionResponse {
    pub ok: bool,
    pub status: String,
}

pub async fn send_friend_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<FriendRequestPayload>,
) -> Result<(StatusCode, Json<FriendActionResponse>), (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if payload.user_id == user.id || payload.user_id <= 0 {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Target pengguna tidak valid.",
        ));
    }

    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("friend-req:user:{}", user.id),
        Duration::from_secs(3600),
        30,
        None,
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let target_active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM playground_users WHERE id = $1 AND status = 'active')",
    )
    .bind(payload.user_id)
    .fetch_one(&state.db)
    .await
    .unwrap_or(false);

    if !target_active {
        return Err(err(
            StatusCode::NOT_FOUND,
            "Pengguna tidak ditemukan atau tidak aktif.",
        ));
    }

    let (low, high) = if user.id < payload.user_id {
        (user.id, payload.user_id)
    } else {
        (payload.user_id, user.id)
    };

    let existing = sqlx::query(
        "SELECT id, requester_id, status
         FROM playground_friendships
         WHERE LEAST(requester_id, addressee_id) = $1
           AND GREATEST(requester_id, addressee_id) = $2",
    )
    .bind(low)
    .bind(high)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa pertemanan."))?;

    if let Some(row) = existing {
        let fid: i32 = row.try_get("id").unwrap_or(0);
        let req_id: i32 = row.try_get("requester_id").unwrap_or(0);
        let status: String = row.try_get("status").unwrap_or_default();

        if status == "accepted" {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Anda sudah berteman dengan pengguna ini.",
            ));
        }
        if req_id == user.id {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Permintaan pertemanan sudah dikirim.",
            ));
        }

        // Target previously requested us -> auto-accept to become mutual friends.
        sqlx::query(
            "UPDATE playground_friendships SET status = 'accepted', updated_at = NOW() WHERE id = $1",
        )
        .bind(fid)
        .execute(&state.db)
        .await
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menerima pertemanan."))?;

        return Ok((
            StatusCode::OK,
            Json(FriendActionResponse {
                ok: true,
                status: "accepted".to_string(),
            }),
        ));
    }

    sqlx::query(
        "INSERT INTO playground_friendships (requester_id, addressee_id, status)
         VALUES ($1, $2, 'pending')",
    )
    .bind(user.id)
    .bind(payload.user_id)
    .execute(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal mengirim permintaan teman."))?;

    Ok((
        StatusCode::CREATED,
        Json(FriendActionResponse {
            ok: true,
            status: "pending".to_string(),
        }),
    ))
}

pub async fn accept_friend_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(requester_id): Path<i32>,
) -> Result<Json<FriendActionResponse>, (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let result = sqlx::query(
        "UPDATE playground_friendships
         SET status = 'accepted', updated_at = NOW()
         WHERE requester_id = $1 AND addressee_id = $2 AND status = 'pending'",
    )
    .bind(requester_id)
    .bind(user.id)
    .execute(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menerima permintaan teman."))?;

    if result.rows_affected() == 0 {
        return Err(err(
            StatusCode::NOT_FOUND,
            "Permintaan pertemanan tidak ditemukan.",
        ));
    }

    Ok(Json(FriendActionResponse {
        ok: true,
        status: "accepted".to_string(),
    }))
}

pub async fn remove_or_reject_friend(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(other_user_id): Path<i32>,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let result = sqlx::query(
        "DELETE FROM playground_friendships
         WHERE (requester_id = $1 AND addressee_id = $2)
            OR (requester_id = $2 AND addressee_id = $1)",
    )
    .bind(user.id)
    .bind(other_user_id)
    .execute(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghapus pertemanan."))?;

    if result.rows_affected() == 0 {
        return Err(err(StatusCode::NOT_FOUND, "Relasi pertemanan tidak ditemukan."));
    }

    Ok(StatusCode::NO_CONTENT)
}

// --- User Profile Settings & Close Account Handlers ---

fn normalize_display_name(raw: &str) -> Result<String, &'static str> {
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

pub async fn update_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<UpdateProfileRequest>,
) -> Result<Json<UpdateProfileResponse>, (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("profile:user:{}", user.id),
        Duration::from_secs(3600),
        15,
        Some(Duration::from_secs(3)),
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let name = normalize_display_name(&payload.name).map_err(|m| err(StatusCode::BAD_REQUEST, m))?;

    let row = sqlx::query(
        "UPDATE playground_users
         SET name = $1, custom_name = TRUE
         WHERE id = $2 AND status = 'active'
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(&name)
    .bind(user.id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui profil."))?;

    let Some(row) = row else {
        return Err(err(StatusCode::NOT_FOUND, "Pengguna tidak ditemukan."));
    };

    let email: String = row.try_get("email").unwrap_or(user.email);
    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "playground.profile.updated",
        &email,
        &ip,
        "User mengubah nama profil Playground",
    )
    .await;

    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    Ok(Json(UpdateProfileResponse {
        ok: true,
        user: PlaygroundUserInfo {
            id: row.try_get("id").unwrap_or(user.id),
            email,
            email_visibility: row
                .try_get("email_visibility")
                .unwrap_or_else(|_| user.email_visibility.clone()),
            name: row.try_get("name").unwrap_or(name),
            avatar_url: row.try_get("avatar_url").unwrap_or(user.avatar_url),
            status: row.try_get("status").unwrap_or_else(|_| "active".to_string()),
            created_at: created_at.to_rfc3339(),
        },
    }))
}

pub async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<UpdateSettingsRequest>,
) -> Result<Json<UpdateProfileResponse>, (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("settings:user:{}", user.id),
        Duration::from_secs(3600),
        15,
        Some(Duration::from_secs(3)),
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let email_visibility = normalize_email_visibility(&payload.email_visibility).ok_or_else(|| {
        err(
            StatusCode::BAD_REQUEST,
            "Privasi email harus 'public', 'friends', atau 'private'.",
        )
    })?;

    let row = sqlx::query(
        "UPDATE playground_users
         SET email_visibility = $1
         WHERE id = $2 AND status = 'active'
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(email_visibility)
    .bind(user.id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui pengaturan."))?;

    let Some(row) = row else {
        return Err(err(StatusCode::NOT_FOUND, "Pengguna tidak ditemukan."));
    };

    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "playground.settings.updated",
        &format!("user_id:{}", user.id),
        &ip,
        &format!("User memperbarui privasi email menjadi {email_visibility}"),
    )
    .await;

    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    Ok(Json(UpdateProfileResponse {
        ok: true,
        user: PlaygroundUserInfo {
            id: row.try_get("id").unwrap_or(user.id),
            email: row.try_get("email").unwrap_or(user.email),
            email_visibility: row
                .try_get("email_visibility")
                .unwrap_or_else(|_| email_visibility.to_string()),
            name: row.try_get("name").unwrap_or(user.name),
            avatar_url: row.try_get("avatar_url").unwrap_or(user.avatar_url),
            status: row
                .try_get("status")
                .unwrap_or_else(|_| "active".to_string()),
            created_at: created_at.to_rfc3339(),
        },
    }))
}

pub async fn upload_profile_avatar(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<UpdateProfileResponse>, (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if state.drive_config.is_none() && state.minio_config.is_none() {
        return Err(err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Penyimpanan media (Google Drive / MinIO) belum dikonfigurasi di server.",
        ));
    }

    let ip = extract_client_ip(&headers);
    if let Err(msg) = check_rate_limit(
        &state.playground_rate_limiter,
        &format!("avatar:user:{}", user.id),
        Duration::from_secs(3600),
        10,
        Some(Duration::from_secs(5)),
    )
    .await
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let daily_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM playground_media
         WHERE user_id = $1 AND created_at > NOW() - INTERVAL '24 hours'",
    )
    .bind(user.id)
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);

    if daily_count >= MAX_DAILY_UPLOADS_PER_USER {
        return Err(err(
            StatusCode::TOO_MANY_REQUESTS,
            "Batas upload harian Anda telah tercapai.",
        ));
    }

    let mut file_bytes: Option<Vec<u8>> = None;
    while let Some(mut field) = multipart.next_field().await.map_err(|_| {
        err(StatusCode::BAD_REQUEST, "Gagal membaca data upload foto profil.")
    })? {
        if field.name() == Some("file") {
            let mut buf = Vec::new();
            while let Some(chunk) = field.chunk().await.map_err(|_| {
                err(StatusCode::BAD_REQUEST, "Gagal membaca stream file gambar.")
            })? {
                if buf.len() + chunk.len() > MAX_IMAGE_BYTES {
                    return Err(err(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "Ukuran foto profil maksimal 5 MB.",
                    ));
                }
                buf.extend_from_slice(&chunk);
            }
            file_bytes = Some(buf);
            break;
        }
    }

    let bytes = file_bytes.ok_or_else(|| {
        err(StatusCode::BAD_REQUEST, "Field 'file' wajib disertakan.")
    })?;
    if bytes.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "File foto kosong."));
    }

    let Some((mime_type, ext)) = detect_image_magic_mime(&bytes) else {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Format file tidak didukung. Gunakan JPG, PNG, WebP, atau GIF.",
        ));
    };

    let old_avatar_file_id: String =
        sqlx::query_scalar("SELECT avatar_file_id FROM playground_users WHERE id = $1")
            .bind(user.id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();

    let rand_code: String = rand::rngs::OsRng
        .sample_iter(&Alphanumeric)
        .take(10)
        .map(char::from)
        .collect();
    let filename = format!("pg-avatar-u{}-{}-{}.{}", user.id, Utc::now().timestamp(), rand_code, ext);
    let size_bytes = bytes.len();
    let target_folder = state.drive_config.as_ref().and_then(|cfg| {
        cfg.playground_folder_id
            .clone()
            .or_else(|| cfg.folder_id.clone())
    });

    let drive_file_id = if let Some(minio) = state.minio_config.as_ref() {
        let id = format!("pga{}-{}", Utc::now().timestamp(), rand_code);
        crate::minio::put_object(minio, &id, mime_type, bytes)
            .await
            .map_err(|(code, msg)| err(code, &msg))?;
        id
    } else {
        crate::media::upload_bytes_to_drive(
            &state,
            &filename,
            mime_type,
            bytes,
            target_folder.as_deref(),
            true,
        )
        .await
        .map_err(|(code, msg)| err(code, &msg))?
    };

    if let Err(e) = sqlx::query(
        "INSERT INTO playground_media (drive_file_id, user_id, mime_type, size_bytes, attached_post_id, visibility)
         VALUES ($1, $2, $3, $4, 0, 'public')",
    )
    .bind(&drive_file_id)
    .bind(user.id)
    .bind(mime_type)
    .bind(size_bytes as i64)
    .execute(&state.db)
    .await
    {
        tracing::error!("failed inserting avatar playground_media: {e}");
        crate::media::delete_drive_file_best_effort(&state, &drive_file_id).await;
        return Err(err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal mencatat metadata foto profil.",
        ));
    }

    let avatar_url = format!(
        "{}/v1/media/{}",
        state.public_base_url.trim_end_matches('/'),
        drive_file_id
    );

    let row = sqlx::query(
        "UPDATE playground_users
         SET avatar_url = $1, avatar_file_id = $2, custom_avatar = TRUE
         WHERE id = $3 AND status = 'active'
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(&avatar_url)
    .bind(&drive_file_id)
    .bind(user.id)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui foto profil."))?;

    let Some(row) = row else {
        return Err(err(StatusCode::NOT_FOUND, "Pengguna tidak ditemukan."));
    };

    if !old_avatar_file_id.is_empty() && old_avatar_file_id != drive_file_id {
        let _ = sqlx::query("DELETE FROM playground_media WHERE drive_file_id = $1")
            .bind(&old_avatar_file_id)
            .execute(&state.db)
            .await;
        crate::media::delete_drive_file_best_effort(&state, &old_avatar_file_id).await;
    }

    let email: String = row.try_get("email").unwrap_or(user.email);
    crate::logs::record_log(
        &state.db,
        "playground.profile.avatar_updated",
        &email,
        &ip,
        &format!("User memperbarui foto profil ({drive_file_id})"),
    )
    .await;

    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    Ok(Json(UpdateProfileResponse {
        ok: true,
        user: PlaygroundUserInfo {
            id: row.try_get("id").unwrap_or(user.id),
            email,
            email_visibility: row
                .try_get("email_visibility")
                .unwrap_or_else(|_| user.email_visibility.clone()),
            name: row.try_get("name").unwrap_or(user.name),
            avatar_url: row.try_get("avatar_url").unwrap_or(avatar_url),
            status: row.try_get("status").unwrap_or_else(|_| "active".to_string()),
            created_at: created_at.to_rfc3339(),
        },
    }))
}

pub async fn close_account(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let media_ids: Vec<String> = sqlx::query_scalar(
        "SELECT drive_file_id FROM playground_media WHERE user_id = $1",
    )
    .bind(user.id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    let avatar_fid: String =
        sqlx::query_scalar("SELECT avatar_file_id FROM playground_users WHERE id = $1")
            .bind(user.id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();

    let result = sqlx::query(
        "DELETE FROM playground_users WHERE id = $1 AND status = 'active'",
    )
    .bind(user.id)
    .execute(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("close_account failed for user {}: {e}", user.id);
        err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menutup akun Playground.")
    })?;

    if result.rows_affected() == 0 {
        return Err(err(StatusCode::NOT_FOUND, "Akun tidak ditemukan."));
    }

    let mut seen = std::collections::HashSet::new();
    for fid in media_ids.into_iter().chain(std::iter::once(avatar_fid)) {
        if !fid.is_empty() && seen.insert(fid.clone()) {
            crate::media::delete_drive_file_best_effort(&state, &fid).await;
        }
    }

    let ip = extract_client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "playground.account.closed",
        &user.email,
        &ip,
        &format!("User menutup akun Playground (#{})", user.id),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_null_bytes_and_excess_length() {
        assert!(sanitize_plain_text("hello\0world", 100, false).is_err());
        assert!(sanitize_plain_text("   \n\t  ", 100, false).is_err());
        assert!(sanitize_plain_text("abcdef", 5, false).is_err());
        let cleaned = sanitize_plain_text("Halo\r\n\r\n\r\n\r\nDunia\x07!", 100, false).unwrap();
        assert_eq!(cleaned, "Halo\n\nDunia!");
    }

    #[test]
    fn validates_magic_bytes_strictly() {
        assert_eq!(detect_image_magic_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(("image/jpeg", "jpg")));
        assert_eq!(
            detect_image_magic_mime(b"\x89PNG\r\n\x1a\nxxxx"),
            Some(("image/png", "png"))
        );
        assert_eq!(detect_image_magic_mime(b"GIF89a..."), Some(("image/gif", "gif")));
        assert_eq!(detect_image_magic_mime(b"RIFF1234WEBP"), Some(("image/webp", "webp")));
        assert_eq!(detect_image_magic_mime(b"<svg><script>alert(1)</script></svg>"), None);
    }

    #[test]
    fn sanitizes_avatar_urls() {
        assert_eq!(
            sanitize_avatar_url("https://lh3.googleusercontent.com/a/abc"),
            "https://lh3.googleusercontent.com/a/abc"
        );
        assert_eq!(sanitize_avatar_url("javascript:alert(1)"), "");
        assert_eq!(sanitize_avatar_url("http://insecure.example.com/a.png"), "");
    }

    #[test]
    fn normalizes_visibility_and_typography_allowlists() {
        assert_eq!(normalize_visibility(""), Some("public"));
        assert_eq!(normalize_visibility(" FRIENDS "), Some("friends"));
        assert_eq!(normalize_visibility("private"), Some("private"));
        assert_eq!(normalize_visibility("unlisted"), None);

        assert_eq!(normalize_email_visibility(" PUBLIC "), Some("public"));
        assert_eq!(normalize_email_visibility("friends"), Some("friends"));
        assert_eq!(normalize_email_visibility(""), None);
        assert_eq!(normalize_email_visibility("unlisted"), None);

        // viewer_friend_ids = daftar teman milik VIEWER; yang dicek adalah author_id
        let author_is_viewer_friend: HashSet<i32> = [5].into_iter().collect();
        let not_friend = HashSet::new();
        // public: siapa pun, termasuk anonim
        assert!(can_view_email(5, "public", None, &not_friend));
        // private: hanya pemilik
        assert!(can_view_email(5, "private", Some(5), &not_friend));
        assert!(!can_view_email(5, "private", Some(9), &not_friend));
        assert!(!can_view_email(5, "private", None, &not_friend));
        // friends: pemilik atau author ada di daftar teman viewer
        assert!(can_view_email(5, "friends", Some(5), &not_friend));
        assert!(can_view_email(5, "friends", Some(7), &author_is_viewer_friend));
        assert!(!can_view_email(5, "friends", Some(9), &not_friend));
        assert!(!can_view_email(5, "friends", None, &author_is_viewer_friend));
        // nilai tak dikenal tidak pernah membocorkan email
        assert!(!can_view_email(5, "unlisted", Some(5), &author_is_viewer_friend));

        assert_eq!(normalize_text_style(""), Some("classic"));
        assert_eq!(normalize_text_style("script"), Some("script"));
        assert_eq!(normalize_text_style("neon"), Some("neon"));
        assert_eq!(normalize_text_style("<script>"), None);

        assert_eq!(normalize_text_align(""), Some("center"));
        assert_eq!(normalize_text_align("left"), Some("left"));
        assert_eq!(normalize_text_align("justify"), None);

        assert_eq!(
            build_playground_media_url("https://api.idebox.my.id", "abc123", "public").as_deref(),
            Some("https://api.idebox.my.id/v1/media/abc123")
        );
        assert_eq!(
            build_playground_media_url("https://api.idebox.my.id", "abc123", "friends").as_deref(),
            Some("https://api.idebox.my.id/v1/media/abc123")
        );
        assert_eq!(
            build_playground_media_url("https://api.idebox.my.id", "abc123", "private").as_deref(),
            Some("https://api.idebox.my.id/v1/playground/media/abc123")
        );

        assert_eq!(
            normalize_display_name("  Bie   Developer \n ").unwrap(),
            "Bie Developer"
        );
        assert!(normalize_display_name("   ").is_err());
        assert!(normalize_display_name(&"a".repeat(81)).is_err());
    }
}
