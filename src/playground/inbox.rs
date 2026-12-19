use axum::{
    body::Body,
    extract::{Multipart, Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
    Json,
};
use chrono::{DateTime, Utc};
use rand::{distributions::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::{
    collections::HashMap,
    time::Duration,
};

use crate::{
    error::{action_err, ActionError},
    helpers::client_ip,
    AppState,
};
use super::*;

type ActionErr = (StatusCode, Json<ActionError>);

const INBOX_CONVERSATION_PAGE_LIMIT: i64 = 30;
const INBOX_MESSAGE_PAGE_LIMIT: i64 = 25;

#[derive(Clone, Serialize)]
pub struct InboxPeer {
    pub id: i32,
    pub name: String,
    pub avatar_url: String,
}

#[derive(Clone, Serialize)]
pub struct InboxMessagePreview {
    pub id: i64,
    pub sender_id: i32,
    pub message_type: String,
    pub content_text: String,
    pub preview: String,
    pub viewed: bool,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct InboxConversationItem {
    pub id: i64,
    pub peer: InboxPeer,
    pub last_message: Option<InboxMessagePreview>,
    pub unread_count: i64,
    pub last_message_at: String,
}

#[derive(Serialize)]
pub struct ListInboxConversationsResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<InboxConversationItem>,
}

#[derive(Deserialize)]
pub struct ListInboxConversationsQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Deserialize)]
pub struct OpenInboxConversationRequest {
    pub user_id: i32,
}

#[derive(Serialize)]
pub struct OpenInboxConversationResponse {
    pub id: i64,
    pub peer: InboxPeer,
    pub last_message_at: String,
}

#[derive(Clone, Serialize)]
pub struct InboxMessageItem {
    pub id: i64,
    pub conversation_id: i64,
    pub sender_id: i32,
    pub message_type: String,
    pub content_text: String,
    pub media_url: Option<String>,
    pub viewed: bool,
    pub viewed_at: Option<String>,
    pub created_at: String,
    pub is_mine: bool,
}

#[derive(Serialize)]
pub struct ListInboxMessagesResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<InboxMessageItem>,
}

#[derive(Deserialize)]
pub struct ListInboxMessagesQuery {
    pub limit: Option<i64>,
    pub cursor: Option<i64>,
    pub after_id: Option<i64>,
}

#[derive(Serialize)]
pub struct InboxReadResponse {
    pub ok: bool,
}

#[derive(Serialize)]
pub struct InboxLatestMessage {
    pub id: i64,
    pub conversation_id: i64,
    pub sender_id: i32,
    pub sender_name: String,
    pub sender_avatar_url: String,
    pub message_type: String,
    pub preview: String,
    pub is_read: bool,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct InboxUnreadResponse {
    pub unread_total: i64,
    pub latest: Option<InboxLatestMessage>,
}

struct InboxMessageRow {
    id: i64,
    conversation_id: i64,
    sender_id: i32,
    message_type: String,
    content_text: String,
    media_file_id: String,
    viewed_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

impl<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> for InboxMessageRow {
    fn from_row(row: &'r sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            conversation_id: row.try_get("conversation_id")?,
            sender_id: row.try_get("sender_id")?,
            message_type: row.try_get("message_type")?,
            content_text: row.try_get("content_text")?,
            media_file_id: row.try_get("media_file_id")?,
            viewed_at: row.try_get("viewed_at")?,
            created_at: row.try_get("created_at")?,
        })
    }
}

fn message_preview(message_type: &str, content_text: &str, viewed: bool) -> String {
    match message_type {
        "text" => {
            let clean = content_text.replace('\n', " ").trim().to_string();
            if clean.chars().count() > 120 {
                format!("{}…", clean.chars().take(120).collect::<String>())
            } else {
                clean
            }
        }
        "view_once" => {
            if viewed {
                "Sudah dilihat".to_string()
            } else {
                "📷 Foto sekali lihat".to_string()
            }
        }
        "image" => "📷 Foto".to_string(),
        _ => "Pesan".to_string(),
    }
}

fn map_message_item(
    row: InboxMessageRow,
    base_url: &str,
    viewer_id: i32,
) -> InboxMessageItem {
    let is_mine = row.sender_id == viewer_id;
    let viewed = row.viewed_at.is_some();
    let media_url = if row.message_type == "image" && !row.media_file_id.is_empty() {
        Some(format!(
            "{base_url}/v1/playground/inbox/media/{}",
            row.id
        ))
    } else {
        None
    };
    InboxMessageItem {
        id: row.id,
        conversation_id: row.conversation_id,
        sender_id: row.sender_id,
        message_type: row.message_type,
        content_text: row.content_text,
        media_url,
        viewed,
        viewed_at: row.viewed_at.map(|dt| dt.to_rfc3339()),
        created_at: row.created_at.to_rfc3339(),
        is_mine,
    }
}

/// Ensures the caller is a participant of the conversation and still mutual friends
/// with the peer. Returns the peer info on success.
async fn require_conversation_access(
    state: &AppState,
    conversation_id: i64,
    user_id: i32,
) -> Result<InboxPeer, ActionErr> {
    let row = sqlx::query(
        "SELECT peer.id, peer.name, peer.avatar_url
         FROM playground_inbox_conversations c
         JOIN playground_users peer
           ON peer.id = CASE WHEN c.user_low_id = $2 THEN c.user_high_id ELSE c.user_low_id END
         WHERE c.id = $1
           AND (c.user_low_id = $2 OR c.user_high_id = $2)
           AND peer.status = 'active'
           AND EXISTS (
             SELECT 1 FROM playground_friendships f
             WHERE f.status = 'accepted'
               AND LEAST(f.requester_id, f.addressee_id) = LEAST($2, peer.id)
               AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($2, peer.id)
           )",
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("load inbox conversation failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa percakapan.")
    })?;

    let Some(row) = row else {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Percakapan tidak ditemukan atau hanya tersedia untuk teman mutual yang aktif.",
        ));
    };

    Ok(InboxPeer {
        id: row.try_get("id").unwrap_or(0),
        name: row.try_get("name").unwrap_or_default(),
        avatar_url: row.try_get("avatar_url").unwrap_or_default(),
    })
}

pub async fn list_inbox_conversations(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListInboxConversationsQuery>,
) -> Result<Json<ListInboxConversationsResponse>, ActionErr> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let limit = crate::pagination::clamp_limit(
        query.limit,
        INBOX_CONVERSATION_PAGE_LIMIT,
        50,
    );
    let cursor = crate::pagination::decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor
        .as_ref()
        .and_then(|(_, id)| id.parse::<i64>().ok());

    let rows = sqlx::query(
        "SELECT c.id, c.last_message_at,
                peer.id AS peer_id, peer.name AS peer_name, peer.avatar_url AS peer_avatar_url,
                lm.id AS lm_id, lm.sender_id AS lm_sender_id,
                lm.message_type AS lm_message_type, lm.content_text AS lm_content_text,
                lm.viewed_at AS lm_viewed_at, lm.created_at AS lm_created_at
         FROM playground_inbox_conversations c
         JOIN playground_users peer
           ON peer.id = CASE WHEN c.user_low_id = $1 THEN c.user_high_id ELSE c.user_low_id END
         LEFT JOIN LATERAL (
           SELECT m.id, m.sender_id, m.message_type, m.content_text, m.viewed_at, m.created_at
           FROM playground_inbox_messages m
           WHERE m.conversation_id = c.id
           ORDER BY m.id DESC
           LIMIT 1
         ) lm ON TRUE
         WHERE (c.user_low_id = $1 OR c.user_high_id = $1)
           AND peer.status = 'active'
           AND EXISTS (
             SELECT 1 FROM playground_friendships f
             WHERE f.status = 'accepted'
               AND LEAST(f.requester_id, f.addressee_id) = LEAST($1, peer.id)
               AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($1, peer.id)
           )
           AND ($2::bigint IS NULL OR (c.last_message_at, c.id) < (to_timestamp($2::double precision / 1000000.0), $3::bigint))
         ORDER BY c.last_message_at DESC, c.id DESC
         LIMIT $4",
    )
    .bind(user.id)
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("list inbox conversations failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat daftar percakapan.")
    })?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let conv_ids: Vec<i64> = page_rows
        .iter()
        .filter_map(|r| r.try_get::<i64, _>("id").ok())
        .collect();

    let mut unread_map: HashMap<i64, i64> = HashMap::new();
    if !conv_ids.is_empty() {
        let urows = sqlx::query(
            "SELECT c.id AS conversation_id, COUNT(m.id)::bigint AS unread
             FROM playground_inbox_conversations c
             LEFT JOIN playground_inbox_messages m
               ON m.conversation_id = c.id
              AND m.sender_id <> $2
              AND m.id > CASE WHEN c.user_low_id = $2 THEN c.last_read_low_id ELSE c.last_read_high_id END
             WHERE c.id = ANY($1)
             GROUP BY c.id",
        )
        .bind(&conv_ids)
        .bind(user.id)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
        for r in urows {
            let cid: i64 = r.try_get("conversation_id").unwrap_or(0);
            let unread: i64 = r.try_get("unread").unwrap_or(0);
            unread_map.insert(cid, unread);
        }
    }

    let mut last_cursor: Option<String> = None;
    let mut items = Vec::with_capacity(page_rows.len());
    for r in page_rows {
        let id: i64 = r.try_get("id").unwrap_or(0);
        let last_message_at: DateTime<Utc> = r
            .try_get("last_message_at")
            .unwrap_or_else(|_| Utc::now());
        last_cursor = Some(crate::pagination::encode_ts_cursor(
            last_message_at.timestamp_micros(),
            &id.to_string(),
        ));

        let lm_id: Option<i64> = r.try_get("lm_id").ok().flatten();
        let last_message = lm_id.map(|mid| {
            let mtype: String = r.try_get("lm_message_type").unwrap_or_default();
            let content: String = r.try_get("lm_content_text").unwrap_or_default();
            let viewed_at: Option<DateTime<Utc>> = r.try_get("lm_viewed_at").ok().flatten();
            let created_at: DateTime<Utc> = r
                .try_get("lm_created_at")
                .unwrap_or_else(|_| Utc::now());
            InboxMessagePreview {
                id: mid,
                sender_id: r.try_get("lm_sender_id").unwrap_or(0),
                preview: message_preview(&mtype, &content, viewed_at.is_some()),
                content_text: content,
                message_type: mtype,
                viewed: viewed_at.is_some(),
                created_at: created_at.to_rfc3339(),
            }
        });

        items.push(InboxConversationItem {
            id,
            peer: InboxPeer {
                id: r.try_get("peer_id").unwrap_or(0),
                name: r.try_get("peer_name").unwrap_or_default(),
                avatar_url: r.try_get("peer_avatar_url").unwrap_or_default(),
            },
            last_message,
            unread_count: *unread_map.get(&id).unwrap_or(&0),
            last_message_at: last_message_at.to_rfc3339(),
        });
    }

    let meta = crate::pagination::PageMeta::new(
        items.len(),
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );
    Ok(Json(ListInboxConversationsResponse { meta, items }))
}

pub async fn open_inbox_conversation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<OpenInboxConversationRequest>,
) -> Result<(StatusCode, Json<OpenInboxConversationResponse>), ActionErr> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if payload.user_id <= 0 || payload.user_id == user.id {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Target pengguna tidak valid.",
        ));
    }

    if !crate::rate_limit::allow(
        &state.playground_rate_limiter,
        &format!("inbox-start:user:{}", user.id),
        Duration::from_secs(3600),
        120,
    )
    .await
    {
        return Err(action_err(
            StatusCode::TOO_MANY_REQUESTS,
            "Terlalu banyak permintaan. Coba lagi nanti.",
        ));
    }

    let target = sqlx::query(
        "SELECT u.id, u.name, u.avatar_url,
                EXISTS (
                  SELECT 1 FROM playground_friendships f
                  WHERE f.status = 'accepted'
                    AND LEAST(f.requester_id, f.addressee_id) = LEAST($1, u.id)
                    AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($1, u.id)
                ) AS mutual
         FROM playground_users u
         WHERE u.id = $2 AND u.status = 'active'",
    )
    .bind(user.id)
    .bind(payload.user_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("open inbox conversation lookup failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa pengguna.")
    })?;

    let Some(target) = target else {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Pengguna tidak ditemukan atau tidak aktif.",
        ));
    };
    let mutual: bool = target.try_get("mutual").unwrap_or(false);
    if !mutual {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Chat pribadi hanya tersedia untuk teman mutual.",
        ));
    }

    let (low, high) = if user.id < payload.user_id {
        (user.id, payload.user_id)
    } else {
        (payload.user_id, user.id)
    };
    let row = sqlx::query(
        "INSERT INTO playground_inbox_conversations (user_low_id, user_high_id)
         VALUES ($1, $2)
         ON CONFLICT (user_low_id, user_high_id)
         DO UPDATE SET user_low_id = playground_inbox_conversations.user_low_id
         RETURNING id, last_message_at",
    )
    .bind(low)
    .bind(high)
    .fetch_one(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("open inbox conversation upsert failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuka percakapan.")
    })?;

    let id: i64 = row.try_get("id").unwrap_or(0);
    let last_message_at: DateTime<Utc> = row
        .try_get("last_message_at")
        .unwrap_or_else(|_| Utc::now());
    Ok((
        StatusCode::OK,
        Json(OpenInboxConversationResponse {
            id,
            peer: InboxPeer {
                id: target.try_get("id").unwrap_or(0),
                name: target.try_get("name").unwrap_or_default(),
                avatar_url: target.try_get("avatar_url").unwrap_or_default(),
            },
            last_message_at: last_message_at.to_rfc3339(),
        }),
    ))
}

pub async fn list_inbox_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<i64>,
    Query(query): Query<ListInboxMessagesQuery>,
) -> Result<Json<ListInboxMessagesResponse>, ActionErr> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    require_conversation_access(&state, conversation_id, user.id).await?;

    let limit = crate::pagination::clamp_limit(query.limit, INBOX_MESSAGE_PAGE_LIMIT, 50);
    let base_url = state.public_base_url.trim_end_matches('/');

    let (rows, has_more, next_cursor): (Vec<InboxMessageRow>, bool, Option<String>) =
        if let Some(after_id) = query.after_id {
            let rows = sqlx::query_as::<_, InboxMessageRow>(
                "SELECT id, conversation_id, sender_id, message_type, content_text,
                        media_file_id, viewed_at, created_at
                 FROM playground_inbox_messages
                 WHERE conversation_id = $1 AND id > $2
                 ORDER BY id ASC
                 LIMIT $3",
            )
            .bind(conversation_id)
            .bind(after_id)
            .bind(limit + 1)
            .fetch_all(&state.db)
            .await
            .map_err(|e| {
                tracing::error!("poll inbox messages failed: {e}");
                action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat pesan.")
            })?;
            let has_more = rows.len() as i64 > limit;
            let mut page: Vec<InboxMessageRow> = rows.into_iter().take(limit as usize).collect();
            page.sort_by_key(|r| r.id);
            let next_cursor = if has_more {
                page.last().map(|r| r.id.to_string())
            } else {
                None
            };
            (page, has_more, next_cursor)
        } else {
            let rows = sqlx::query_as::<_, InboxMessageRow>(
                "SELECT id, conversation_id, sender_id, message_type, content_text,
                        media_file_id, viewed_at, created_at
                 FROM playground_inbox_messages
                 WHERE conversation_id = $1
                   AND ($2::bigint IS NULL OR id < $2)
                 ORDER BY id DESC
                 LIMIT $3",
            )
            .bind(conversation_id)
            .bind(query.cursor)
            .bind(limit + 1)
            .fetch_all(&state.db)
            .await
            .map_err(|e| {
                tracing::error!("list inbox messages failed: {e}");
                action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat pesan.")
            })?;
            let has_more = rows.len() as i64 > limit;
            let mut page: Vec<InboxMessageRow> = rows.into_iter().take(limit as usize).collect();
            page.reverse();
            let next_cursor = if has_more {
                page.first().map(|r| r.id.to_string())
            } else {
                None
            };
            (page, has_more, next_cursor)
        };

    let items: Vec<InboxMessageItem> = rows
        .into_iter()
        .map(|row| map_message_item(row, base_url, user.id))
        .collect();

    let meta = crate::pagination::PageMeta::new(items.len(), limit, has_more, next_cursor);
    Ok(Json(ListInboxMessagesResponse { meta, items }))
}

pub async fn send_inbox_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<i64>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<InboxMessageItem>), ActionErr> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    require_conversation_access(&state, conversation_id, user.id).await?;

    let ip = client_ip(&headers);
    if let Err(msg) = crate::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("inbox-send:user:{}", user.id),
        Duration::from_secs(60),
        60,
        Some(Duration::from_millis(300)),
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }
    if !crate::rate_limit::allow(
        &state.playground_rate_limiter,
        &format!("inbox-send:ip:{ip}"),
        Duration::from_secs(60),
        120,
    )
    .await
    {
        return Err(action_err(
            StatusCode::TOO_MANY_REQUESTS,
            "Terlalu banyak permintaan. Coba lagi nanti.",
        ));
    }

    let mut raw_type: Option<String> = None;
    let mut raw_text: Option<String> = None;
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut file_name: Option<String> = None;
    while let Some(mut field) = multipart.next_field().await.map_err(|_| {
        action_err(StatusCode::BAD_REQUEST, "Gagal membaca data multipart pesan.")
    })? {
        match field.name() {
            Some("message_type") => {
                if let Ok(val) = field.text().await {
                    raw_type = Some(val);
                }
            }
            Some("content_text") => {
                if let Ok(val) = field.text().await {
                    raw_text = Some(val);
                }
            }
            Some("file") => {
                file_name = field.file_name().map(|s| s.to_string());
                let mut buf = Vec::new();
                while let Some(chunk) = field.chunk().await.map_err(|_| {
                    action_err(StatusCode::BAD_REQUEST, "Gagal membaca stream gambar.")
                })? {
                    if buf.len() + chunk.len() > state.max_image_bytes {
                        return Err(action_err(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            format!(
                                "Ukuran gambar maksimal {} MB.",
                                state.max_image_bytes / (1024 * 1024)
                            ),
                        ));
                    }
                    buf.extend_from_slice(&chunk);
                }
                file_bytes = Some(buf);
            }
            _ => {}
        }
    }

    let message_type = raw_type
        .as_deref()
        .map(str::trim)
        .map(str::to_lowercase)
        .unwrap_or_else(|| "text".to_string());
    if !matches!(message_type.as_str(), "text" | "image" | "view_once") {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Tipe pesan harus 'text', 'image', atau 'view_once'.",
        ));
    }

    let mut content_text = String::new();
    let mut media_file_id = String::new();
    let mut media_mime = String::new();
    let mut media_size: i64 = 0;

    if message_type == "text" {
        let text = sanitize_plain_text(
            raw_text.as_deref().unwrap_or(""),
            MAX_TEXT_CHARS,
            false,
        )
        .map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;
        content_text = text;
    } else {
        let media_runtime = state.media_config.read().await.clone();
        if media_runtime.active_backend().is_none() {
            return Err(action_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "Penyimpanan media (Google Drive / MinIO) belum dikonfigurasi di server.",
            ));
        }
        let bytes = file_bytes.ok_or_else(|| {
            action_err(StatusCode::BAD_REQUEST, "Field 'file' wajib disertakan.")
        })?;
        if bytes.is_empty() {
            return Err(action_err(StatusCode::BAD_REQUEST, "File gambar kosong."));
        }
        let Some((mime_type, ext)) = detect_image_magic_mime(&bytes) else {
            return Err(action_err(
                StatusCode::BAD_REQUEST,
                "Format file tidak didukung. Hanya gambar JPG, PNG, WebP, atau GIF yang diizinkan.",
            ));
        };

        let daily_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM playground_inbox_messages
             WHERE sender_id = $1
               AND message_type IN ('image', 'view_once')
               AND created_at > NOW() - INTERVAL '24 hours'",
        )
        .bind(user.id)
        .fetch_one(&state.db)
        .await
        .unwrap_or(0);
        if daily_count >= state.max_daily_uploads_per_user {
            return Err(action_err(
                StatusCode::TOO_MANY_REQUESTS,
                format!(
                    "Batas upload gambar harian Anda ({} gambar/hari) telah tercapai.",
                    state.max_daily_uploads_per_user
                ),
            ));
        }

        let rand_code: String = rand::rngs::OsRng
            .sample_iter(&Alphanumeric)
            .take(10)
            .map(char::from)
            .collect();
        let _ = file_name;
        let file_tag = if message_type == "view_once" {
            "vo"
        } else {
            "img"
        };
        let filename = format!(
            "pg-inbox-{file_tag}-u{}-{}-{}.{}",
            user.id,
            Utc::now().timestamp(),
            rand_code,
            ext
        );
        media_size = bytes.len() as i64;
        let target_folder = media_runtime.storage.drive.as_ref().and_then(|cfg| {
            cfg.inbox_folder_id
                .clone()
                .or_else(|| cfg.folder_id.clone())
        });
        let key_prefix = media_runtime
            .storage
            .minio
            .as_ref()
            .map(|cfg| cfg.inbox_prefix.as_str())
            .unwrap_or("inbox/");
        media_file_id = crate::media::upload_object(
            &state,
            &filename,
            mime_type,
            bytes,
            target_folder.as_deref(),
            false,
            key_prefix,
        )
        .await
        .map_err(|(code, msg)| action_err(code, &msg))?;
        media_mime = mime_type.to_string();
    }

    let mut tx = state.db.begin().await.map_err(|e| {
        tracing::error!("begin inbox message tx failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan pesan.")
    })?;

    let insert_result = sqlx::query(
        "INSERT INTO playground_inbox_messages
            (conversation_id, sender_id, message_type, content_text, media_file_id, media_mime, media_size)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING id, conversation_id, sender_id, message_type, content_text,
                   media_file_id, viewed_at, created_at",
    )
    .bind(conversation_id)
    .bind(user.id)
    .bind(&message_type)
    .bind(&content_text)
    .bind(&media_file_id)
    .bind(&media_mime)
    .bind(media_size)
    .fetch_one(&mut *tx)
    .await;

    let row = match insert_result {
        Ok(row) => row,
        Err(e) => {
            let _ = tx.rollback().await;
            if !media_file_id.is_empty() {
                crate::media::delete_object_best_effort(&state, &media_file_id).await;
            }
            tracing::error!("insert inbox message failed: {e}");
            return Err(action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menyimpan pesan.",
            ));
        }
    };

    let msg_id: i64 = row.try_get("id").unwrap_or(0);
    let conversation_created_at: DateTime<Utc> = row
        .try_get("created_at")
        .unwrap_or_else(|_| Utc::now());
    let update_result = sqlx::query(
        "UPDATE playground_inbox_conversations
         SET last_message_at = $2,
             last_message_id = $3,
             last_read_low_id = CASE WHEN user_low_id = $4 THEN GREATEST(last_read_low_id, $3) ELSE last_read_low_id END,
             last_read_high_id = CASE WHEN user_high_id = $4 THEN GREATEST(last_read_high_id, $3) ELSE last_read_high_id END
         WHERE id = $1",
    )
    .bind(conversation_id)
    .bind(conversation_created_at)
    .bind(msg_id)
    .bind(user.id)
    .execute(&mut *tx)
    .await;

    if let Err(e) = update_result {
        let _ = tx.rollback().await;
        if !media_file_id.is_empty() {
            crate::media::delete_object_best_effort(&state, &media_file_id).await;
        }
        tracing::error!("update inbox conversation failed: {e}");
        return Err(action_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal memperbarui percakapan.",
        ));
    }

    if let Err(e) = tx.commit().await {
        if !media_file_id.is_empty() {
            crate::media::delete_object_best_effort(&state, &media_file_id).await;
        }
        tracing::error!("commit inbox message failed: {e}");
        return Err(action_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal menyimpan pesan.",
        ));
    }

    if message_type != "text" {
        crate::logs::record_log(
            &state.db,
            "playground.inbox.media.sent",
            &user.email,
            &ip,
            &format!(
                "Kirim {} ({}) di percakapan #{}",
                message_type, media_file_id, conversation_id
            ),
        )
        .await;
    }

    let item_row = InboxMessageRow {
        id: msg_id,
        conversation_id,
        sender_id: user.id,
        message_type,
        content_text,
        media_file_id,
        viewed_at: None,
        created_at: conversation_created_at,
    };
    let base_url = state.public_base_url.trim_end_matches('/');
    let item = map_message_item(item_row, base_url, user.id);
    Ok((StatusCode::CREATED, Json(item)))
}

pub async fn mark_inbox_conversation_read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<i64>,
) -> Result<Json<InboxReadResponse>, ActionErr> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    require_conversation_access(&state, conversation_id, user.id).await?;

    let max_id: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(id), 0) FROM playground_inbox_messages WHERE conversation_id = $1",
    )
    .bind(conversation_id)
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);

    sqlx::query(
        "UPDATE playground_inbox_conversations
         SET last_read_low_id = CASE WHEN user_low_id = $2 THEN GREATEST(last_read_low_id, $3) ELSE last_read_low_id END,
             last_read_high_id = CASE WHEN user_high_id = $2 THEN GREATEST(last_read_high_id, $3) ELSE last_read_high_id END
         WHERE id = $1",
    )
    .bind(conversation_id)
    .bind(user.id)
    .bind(max_id)
    .execute(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("mark inbox read failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menandai pesan dibaca.")
    })?;

    Ok(Json(InboxReadResponse { ok: true }))
}

pub async fn inbox_unread_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<InboxUnreadResponse>, ActionErr> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let unread_total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint
         FROM playground_inbox_messages m
         JOIN playground_inbox_conversations c ON c.id = m.conversation_id
         JOIN playground_users peer
           ON peer.id = CASE WHEN c.user_low_id = $1 THEN c.user_high_id ELSE c.user_low_id END
         WHERE (c.user_low_id = $1 OR c.user_high_id = $1)
           AND peer.status = 'active'
           AND m.sender_id <> $1
           AND m.id > CASE WHEN c.user_low_id = $1 THEN c.last_read_low_id ELSE c.last_read_high_id END
           AND EXISTS (
             SELECT 1 FROM playground_friendships f
             WHERE f.status = 'accepted'
               AND LEAST(f.requester_id, f.addressee_id) = LEAST($1, peer.id)
               AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($1, peer.id)
           )",
    )
    .bind(user.id)
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);

    let latest_row = sqlx::query(
        "SELECT m.id, m.conversation_id, m.sender_id, m.message_type,
                m.content_text, m.viewed_at, m.created_at,
                sender.name AS sender_name, sender.avatar_url AS sender_avatar_url,
                CASE WHEN c.user_low_id = $1 THEN c.last_read_low_id ELSE c.last_read_high_id END AS my_last_read
         FROM playground_inbox_messages m
         JOIN playground_inbox_conversations c ON c.id = m.conversation_id
         JOIN playground_users sender ON sender.id = m.sender_id
         JOIN playground_users peer
           ON peer.id = CASE WHEN c.user_low_id = $1 THEN c.user_high_id ELSE c.user_low_id END
         WHERE (c.user_low_id = $1 OR c.user_high_id = $1)
           AND peer.status = 'active'
           AND sender.status = 'active'
           AND m.sender_id <> $1
           AND EXISTS (
             SELECT 1 FROM playground_friendships f
             WHERE f.status = 'accepted'
               AND LEAST(f.requester_id, f.addressee_id) = LEAST($1, peer.id)
               AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($1, peer.id)
           )
         ORDER BY m.id DESC
         LIMIT 1",
    )
    .bind(user.id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("inbox unread summary latest failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat ringkasan inbox.")
    })?;

    let latest = latest_row.map(|r| {
        let id: i64 = r.try_get("id").unwrap_or(0);
        let my_last_read: i64 = r.try_get("my_last_read").unwrap_or(0);
        let mtype: String = r.try_get("message_type").unwrap_or_default();
        let content: String = r.try_get("content_text").unwrap_or_default();
        let viewed_at: Option<DateTime<Utc>> = r.try_get("viewed_at").ok().flatten();
        let created_at: DateTime<Utc> = r
            .try_get("created_at")
            .unwrap_or_else(|_| Utc::now());
        InboxLatestMessage {
            id,
            conversation_id: r.try_get("conversation_id").unwrap_or(0),
            sender_id: r.try_get("sender_id").unwrap_or(0),
            sender_name: r.try_get("sender_name").unwrap_or_default(),
            sender_avatar_url: r.try_get("sender_avatar_url").unwrap_or_default(),
            preview: message_preview(&mtype, &content, viewed_at.is_some()),
            message_type: mtype,
            is_read: id <= my_last_read,
            created_at: created_at.to_rfc3339(),
        }
    });

    Ok(Json(InboxUnreadResponse {
        unread_total,
        latest,
    }))
}

pub async fn serve_inbox_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<i64>,
) -> Result<Response, ActionErr> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let row = sqlx::query(
        "SELECT conversation_id, message_type, media_file_id
         FROM playground_inbox_messages
         WHERE id = $1",
    )
    .bind(message_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("load inbox media failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat gambar.")
    })?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Gambar tidak ditemukan."));
    };
    let conversation_id: i64 = row.try_get("conversation_id").unwrap_or(0);
    let message_type: String = row.try_get("message_type").unwrap_or_default();
    let media_file_id: String = row.try_get("media_file_id").unwrap_or_default();
    if message_type != "image" || media_file_id.is_empty() {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Gambar tidak ditemukan atau harus dibuka lewat fitur sekali lihat.",
        ));
    }
    require_conversation_access(&state, conversation_id, user.id).await?;

    crate::media::stream_file_response(&state, &media_file_id, "private, no-store")
        .await
        .map_err(|code| {
            action_err(
                code,
                if code == StatusCode::NOT_FOUND {
                    "Gambar sudah tidak tersedia."
                } else {
                    "Gagal menyajikan gambar."
                },
            )
        })
}

pub async fn open_inbox_view_once(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<i64>,
) -> Result<Response, ActionErr> {
    let Some(user) = verify_playground_user(&state, &headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let row = sqlx::query(
        "SELECT conversation_id, sender_id, message_type, viewed_at
         FROM playground_inbox_messages
         WHERE id = $1",
    )
    .bind(message_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("load inbox view-once failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat pesan.")
    })?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Pesan tidak ditemukan."));
    };
    let conversation_id: i64 = row.try_get("conversation_id").unwrap_or(0);
    let sender_id: i32 = row.try_get("sender_id").unwrap_or(0);
    let message_type: String = row.try_get("message_type").unwrap_or_default();
    let already_viewed: Option<DateTime<Utc>> = row.try_get("viewed_at").ok().flatten();

    if message_type != "view_once" {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Pesan ini bukan pesan sekali lihat.",
        ));
    }
    require_conversation_access(&state, conversation_id, user.id).await?;
    if sender_id == user.id {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Pengirim tidak dapat membuka pesan sekali lihat miliknya.",
        ));
    }
    if already_viewed.is_some() {
        return Err(action_err(
            StatusCode::GONE,
            "Pesan sekali lihat ini sudah pernah dibuka.",
        ));
    }

    let claimed = sqlx::query(
        "UPDATE playground_inbox_messages
         SET viewed_at = NOW(), viewed_by = $2
         WHERE id = $1
           AND message_type = 'view_once'
           AND viewed_at IS NULL
           AND sender_id <> $2
         RETURNING media_file_id, media_mime",
    )
    .bind(message_id)
    .bind(user.id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("claim inbox view-once failed: {e}");
        action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuka pesan.")
    })?;

    let Some(claimed) = claimed else {
        return Err(action_err(
            StatusCode::GONE,
            "Pesan sekali lihat ini sudah pernah dibuka.",
        ));
    };
    let media_file_id: String = claimed.try_get("media_file_id").unwrap_or_default();
    let media_mime: String = claimed
        .try_get("media_mime")
        .unwrap_or_else(|_| "application/octet-stream".to_string());

    let bytes = match crate::media::download_object_bytes(&state, &media_file_id).await {
        Ok(bytes) => bytes,
        Err(code) => {
            let _ = sqlx::query(
                "UPDATE playground_inbox_messages
                 SET viewed_at = NULL, viewed_by = NULL
                 WHERE id = $1 AND viewed_by = $2",
            )
            .bind(message_id)
            .bind(user.id)
            .execute(&state.db)
            .await;
            return Err(action_err(
                code,
                "Gagal mengambil gambar sekali lihat. Coba lagi.",
            ));
        }
    };

    crate::media::delete_object_best_effort(&state, &media_file_id).await;

    let response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, media_mime)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'; sandbox",
        )
        .body(Body::from(bytes))
        .map_err(|_| action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyusun respon."))?;

    Ok(response)
}
