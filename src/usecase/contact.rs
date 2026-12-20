use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::Utc;

use crate::{
    constant::contact::{RATE_LIMIT_MAX_REQUESTS, RATE_LIMIT_WINDOW, TELEGRAM_TIMEOUT},
    helper::{
        client_ip,
        pagination::{clamp_limit, decode_ts_cursor, encode_ts_cursor, PageMeta},
        random_id,
    },
    infrastructure::rate_limit,
    model::contact::{
        ContactMessageItem, ContactRequest, ContactResponse, ListContactMessagesQuery,
        ListContactMessagesResponse,
    },
    model::error::{action_err, ActionError},
    repository::contact as contact_repo,
    repository::contact::NewContactMessage,
    AppState,
};

fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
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
    state: &AppState,
    headers: &HeaderMap,
    payload: ContactRequest,
) -> Result<(StatusCode, Json<ContactResponse>), (StatusCode, Json<ActionError>)> {
    let now = Utc::now();

    let remote_ip = client_ip(headers);

    // 1. Anti-spam Honeypot: silently succeed without storing or alerting
    if !payload.website.trim().is_empty() {
        tracing::warn!("contact honeypot triggered; dropping spam submission");
        crate::service::audit::record_log(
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
                id: random_id(10),
                message: "Pesan berhasil terkirim! Terima kasih telah menghubungi saya."
                    .to_string(),
                created_at: now.to_rfc3339(),
            }),
        ));
    }

    // 2. Anti-spam IP Rate Limit (max 5 requests / 15 min)
    if !rate_limit::allow(
        &state.contact_rate_limiter,
        &remote_ip,
        RATE_LIMIT_WINDOW,
        RATE_LIMIT_MAX_REQUESTS,
    )
    .await
    {
        crate::service::audit::record_log(
            &state.db,
            "contact.rate_limited",
            "visitor",
            &remote_ip,
            "Contact form terkena rate limit (5 req / 15 menit)",
        )
        .await;
        return Err(action_err(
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
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Nama lengkap harus antara 2 hingga 120 karakter.",
        ));
    }
    if email.len() > 254 || !is_valid_email(email) {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Format alamat email tidak valid.",
        ));
    }
    if !telepon.is_empty() {
        let digits_count = telepon.chars().filter(|c| c.is_ascii_digit()).count();
        if digits_count < 9 || telepon.len() > 30 {
            return Err(action_err(
                StatusCode::BAD_REQUEST,
                "Nomor telepon minimal 9 digit angka (maksimal 30 karakter).",
            ));
        }
    }
    if pesan.chars().count() < 5 || pesan.chars().count() > 5000 {
        return Err(action_err(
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

    let id = random_id(12);

    // 4. Persist to PostgreSQL
    let new_msg = NewContactMessage {
        id: &id,
        nama,
        email,
        telepon,
        pesan,
        remote_ip: &remote_ip,
        user_agent: &user_agent,
        created_at: now,
    };
    contact_repo::insert_contact_message(&state.db, &new_msg)
        .await
        .map_err(|e| {
            tracing::error!("failed to save contact message: {e}");
            action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menyimpan pesan. Silakan coba lagi nanti.",
            )
        })?;

    crate::service::audit::record_log(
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
                .timeout(TELEGRAM_TIMEOUT)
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
                        let _ = contact_repo::mark_telegram_sent(&pool, &msg_id).await;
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
    state: &AppState,
    headers: &HeaderMap,
    query: ListContactMessagesQuery,
) -> Result<Json<ListContactMessagesResponse>, StatusCode> {
    if crate::usecase::auth::verify_admin_request(state, headers)
        .await
        .is_none()
    {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let limit = clamp_limit(query.limit, 50, 100);
    let cursor = decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor.as_ref().map(|(_, id)| id.clone());

    let rows = contact_repo::list_contact_messages(&state.db, cursor_ts, cursor_id, limit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let mut last_cursor: Option<String> = None;
    let mut messages = Vec::with_capacity(page_rows.len());
    for row in page_rows {
        last_cursor = Some(encode_ts_cursor(row.created_at.timestamp_micros(), &row.id));
        messages.push(ContactMessageItem {
            id: row.id,
            nama: row.nama,
            email: row.email,
            telepon: row.telepon,
            pesan: row.pesan,
            remote_ip: row.remote_ip,
            telegram_sent: row.telegram_sent,
            created_at: row.created_at.to_rfc3339(),
        });
    }

    let meta = PageMeta::new(
        messages.len(),
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );

    Ok(Json(ListContactMessagesResponse { meta, messages }))
}

pub async fn delete_contact_message(
    state: &AppState,
    headers: &HeaderMap,
    id: String,
) -> StatusCode {
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        return StatusCode::UNAUTHORIZED;
    };
    let remote_ip = client_ip(headers);

    match contact_repo::delete_contact_message(&state.db, &id).await {
        Ok(affected) if affected > 0 => {
            crate::service::audit::record_log(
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
