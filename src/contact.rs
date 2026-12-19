use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use rand::{distributions::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

use crate::AppState;

const RATE_LIMIT_MAX_REQUESTS: usize = 5;
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(15 * 60);

pub type RateLimiter = Arc<Mutex<HashMap<String, Vec<Instant>>>>;

#[derive(Deserialize)]
pub struct ContactRequest {
    pub nama: String,
    pub email: String,
    #[serde(default)]
    pub telepon: String,
    pub pesan: String,
    /// Honeypot field — bots tend to fill this; real users leave it empty.
    #[serde(default)]
    pub website: String,
}

#[derive(Serialize)]
pub struct ContactResponse {
    pub ok: bool,
    pub id: String,
    pub message: String,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct ContactError {
    pub ok: bool,
    pub error: String,
}

#[derive(Serialize)]
pub struct ContactMessageItem {
    pub id: String,
    pub nama: String,
    pub email: String,
    #[serde(default)]
    pub telepon: String,
    pub pesan: String,
    pub remote_ip: String,
    pub telegram_sent: bool,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct ListContactMessagesQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct ListContactMessagesResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub messages: Vec<ContactMessageItem>,
}

fn gen_id(len: usize) -> String {
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(len)
        .map(char::from)
        .collect::<String>()
        .to_lowercase()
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

fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

async fn check_rate_limit(limiter: &RateLimiter, ip: &str) -> bool {
    let mut map = limiter.lock().await;
    let now = Instant::now();

    // Opportunistic cleanup of stale IPs
    if map.len() > 2000 {
        map.retain(|_, timestamps| {
            timestamps.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
            !timestamps.is_empty()
        });
    }

    let entry = map.entry(ip.to_string()).or_default();
    entry.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
    if entry.len() >= RATE_LIMIT_MAX_REQUESTS {
        return false;
    }
    entry.push(now);
    true
}

fn is_valid_email(email: &str) -> bool {
    let parts: Vec<&str> = email.split('@').collect();
    if parts.len() != 2 {
        return false;
    }
    let (local, domain) = (parts[0], parts[1]);
    !local.is_empty()
        && !domain.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !email.chars().any(char::is_whitespace)
}

pub async fn submit_contact(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<ContactRequest>,
) -> Result<(StatusCode, Json<ContactResponse>), (StatusCode, Json<ContactError>)> {
    let now = Utc::now();

    let remote_ip = extract_client_ip(&headers);

    // 1. Anti-spam Honeypot: silently succeed without storing or alerting
    if !payload.website.trim().is_empty() {
        tracing::warn!("contact honeypot triggered; dropping spam submission");
        crate::logs::record_log(
            &state.db,
            "contact.honeypot",
            "bot",
            &remote_ip,
            "Spam contact diblokir oleh honeypot",
        )
        .await;
        return Ok((
            StatusCode::OK,
            Json(ContactResponse {
                ok: true,
                id: gen_id(10),
                message: "Pesan berhasil terkirim! Terima kasih telah menghubungi saya."
                    .to_string(),
                created_at: now.to_rfc3339(),
            }),
        ));
    }

    // 2. Anti-spam IP Rate Limit (max 5 requests / 15 min)
    if !check_rate_limit(&state.contact_rate_limiter, &remote_ip).await {
        crate::logs::record_log(
            &state.db,
            "contact.rate_limited",
            "visitor",
            &remote_ip,
            "Contact form terkena rate limit (5 req / 15 menit)",
        )
        .await;
        return Err(err(
            StatusCode::TOO_MANY_REQUESTS,
            "Terlalu banyak permintaan. Silakan coba lagi dalam 15 menit.",
        ));
    }

    // 3. Field Validation
    let nama = payload.nama.trim();
    let email = payload.email.trim();
    let telepon = payload.telepon.trim();
    let pesan = payload.pesan.trim();

    if nama.chars().count() < 2 || nama.chars().count() > 120 {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Nama lengkap harus antara 2 hingga 120 karakter.",
        ));
    }
    if email.len() > 254 || !is_valid_email(email) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Format alamat email tidak valid.",
        ));
    }
    if !telepon.is_empty() {
        let digits_count = telepon.chars().filter(|c| c.is_ascii_digit()).count();
        if digits_count < 9 || telepon.len() > 30 {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Nomor telepon minimal 9 digit angka (maksimal 30 karakter).",
            ));
        }
    }
    if pesan.chars().count() < 5 || pesan.chars().count() > 5000 {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Pesan harus antara 5 hingga 5000 karakter.",
        ));
    }

    let user_agent = headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown")
        .chars()
        .take(300)
        .collect::<String>();

    let id = gen_id(12);

    // 4. Persist to PostgreSQL
    sqlx::query(
        "INSERT INTO contact_messages (id, nama, email, telepon, pesan, remote_ip, user_agent, telegram_sent, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, FALSE, $8)",
    )
    .bind(&id)
    .bind(nama)
    .bind(email)
    .bind(telepon)
    .bind(pesan)
    .bind(&remote_ip)
    .bind(&user_agent)
    .bind(now)
    .execute(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("failed to save contact message: {e}");
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal menyimpan pesan. Silakan coba lagi nanti.",
        )
    })?;

    crate::logs::record_log(
        &state.db,
        "contact.received",
        email,
        &remote_ip,
        &format!("Pesan baru #{id} dari {nama}"),
    )
    .await;

    // 5. Async Telegram Notification (non-blocking)
    if let (Some(bot_token), Some(chat_id)) = (
        state.telegram_bot_token.clone(),
        state.telegram_chat_id.clone(),
    ) {
        let pool = state.db.clone();
        let msg_id = id.clone();
        let text = format!(
            "<b>📩 Pesan Baru dari idebox.my.id</b>\n\n\
             <b>Nama:</b> {}\n\
             <b>Email:</b> {}\n\
             <b>Telepon:</b> {}\n\
             <b>IP:</b> <code>{}</code>\n\n\
             <b>Pesan:</b>\n{}",
            escape_html(nama),
            escape_html(email),
            escape_html(if telepon.is_empty() { "-" } else { telepon }),
            escape_html(&remote_ip),
            escape_html(pesan),
        );

        tokio::spawn(async move {
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build();
            if let Ok(client) = client {
                let url = format!("https://api.telegram.org/bot{bot_token}/sendMessage");
                let res = client
                    .post(url)
                    .json(&serde_json::json!({
                        "chat_id": chat_id,
                        "text": text,
                        "parse_mode": "HTML",
                        "disable_web_page_preview": true
                    }))
                    .send()
                    .await;

                match res {
                    Ok(resp) if resp.status().is_success() => {
                        let _ = sqlx::query(
                            "UPDATE contact_messages SET telegram_sent = TRUE WHERE id = $1",
                        )
                        .bind(&msg_id)
                        .execute(&pool)
                        .await;
                    }
                    Ok(resp) => {
                        tracing::warn!(
                            "telegram notification returned status {} for contact {msg_id}",
                            resp.status()
                        );
                    }
                    Err(e) => {
                        tracing::warn!("telegram notification failed for contact {msg_id}: {e}");
                    }
                }
            }
        });
    }

    Ok((
        StatusCode::CREATED,
        Json(ContactResponse {
            ok: true,
            id,
            message: "Pesan berhasil terkirim! Terima kasih telah menghubungi saya.".to_string(),
            created_at: now.to_rfc3339(),
        }),
    ))
}

pub async fn list_contact_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListContactMessagesQuery>,
) -> Result<Json<ListContactMessagesResponse>, StatusCode> {
    if crate::auth::verify_admin_request(&state, &headers)
        .await
        .is_none()
    {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let limit = crate::pagination::clamp_limit(query.limit, 50, 100);
    let cursor = crate::pagination::decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor.as_ref().map(|(_, id)| id.clone());

    let rows = sqlx::query(
        "SELECT id, nama, email, telepon, pesan, remote_ip, telegram_sent, created_at
         FROM contact_messages
         WHERE ($1::bigint IS NULL OR (created_at, id) < (to_timestamp($1::double precision / 1000000.0), $2::text))
         ORDER BY created_at DESC, id DESC
         LIMIT $3",
    )
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut last_cursor: Option<String> = None;
    let mut messages = Vec::with_capacity(page_rows.len());
    for row in page_rows {
        let created_at: DateTime<Utc> = row
            .try_get("created_at")
            .unwrap_or_else(|_| Utc::now());
        let id: String = row.try_get("id").unwrap_or_default();
        last_cursor = Some(crate::pagination::encode_ts_cursor(
            created_at.timestamp_micros(),
            &id,
        ));
        messages.push(ContactMessageItem {
            id,
            nama: row.try_get("nama").unwrap_or_default(),
            email: row.try_get("email").unwrap_or_default(),
            telepon: row.try_get("telepon").unwrap_or_default(),
            pesan: row.try_get("pesan").unwrap_or_default(),
            remote_ip: row.try_get("remote_ip").unwrap_or_default(),
            telegram_sent: row.try_get("telegram_sent").unwrap_or(false),
            created_at: created_at.to_rfc3339(),
        });
    }

    let meta = crate::pagination::PageMeta::new(
        messages.len(),
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );

    Ok(Json(ListContactMessagesResponse { meta, messages }))
}

pub async fn delete_contact_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> StatusCode {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return StatusCode::UNAUTHORIZED;
    };
    let remote_ip = extract_client_ip(&headers);

    match sqlx::query("DELETE FROM contact_messages WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await
    {
        Ok(res) if res.rows_affected() > 0 => {
            crate::logs::record_log(
                &state.db,
                "contact.deleted",
                &admin_user,
                &remote_ip,
                &format!("Menghapus pesan kontak #{id}"),
            )
            .await;
            StatusCode::NO_CONTENT
        }
        Ok(_) => StatusCode::NOT_FOUND,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn err(status: StatusCode, msg: &str) -> (StatusCode, Json<ContactError>) {
    (
        status,
        Json(ContactError {
            ok: false,
            error: msg.to_string(),
        }),
    )
}
