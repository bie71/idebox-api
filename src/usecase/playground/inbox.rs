use axum::{
    body::Body,
    extract::Multipart,
    http::{header, HeaderMap, StatusCode},
    response::Response,
    Json,
};
use chrono::{DateTime, Utc};
use rand::{distributions::Alphanumeric, Rng};
use std::time::Duration;

use crate::{
    constant::playground::MAX_TEXT_CHARS,
    helper::{client_ip, pagination},
    model::{
        error::{action_err, ActionError},
        playground::inbox::{
            EditInboxMessageRequest, InboxConversationItem, InboxDeleteResponse, InboxLatestMessage,
            InboxMessageItem, InboxMessagePreview, InboxPeer, InboxReadResponse, InboxUnreadResponse,
            ListInboxConversationsQuery, ListInboxConversationsResponse, ListInboxMessagesQuery,
            ListInboxMessagesResponse, OpenInboxConversationRequest, OpenInboxConversationResponse,
            INBOX_CONVERSATION_PAGE_LIMIT, INBOX_MESSAGE_PAGE_LIMIT,
        },
    },
    repository::playground::inbox as inbox_repo,
    repository::playground::inbox::InboxMessageRow,
    usecase::playground::common::{detect_image_magic_mime, sanitize_plain_text, verify_playground_user},
    AppState,
};

type ActionErr = (StatusCode, Json<ActionError>);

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

fn map_message_item(row: InboxMessageRow, base_url: &str, viewer_id: i32) -> InboxMessageItem {
    let is_mine = row.sender_id == viewer_id;
    let is_deleted = row.deleted_at.is_some();
    let viewed = row.viewed_at.is_some();
    let media_url = if !is_deleted && row.message_type == "image" && !row.media_file_id.is_empty() {
        Some(format!("{base_url}/v1/playground/inbox/media/{}", row.id))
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
        edited_at: row.edited_at.map(|dt| dt.to_rfc3339()),
        is_deleted,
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
    let peer = inbox_repo::require_conversation_access(&state.db, conversation_id, user_id)
        .await
        .map_err(|e| {
            tracing::error!("load inbox conversation failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memeriksa percakapan.")
        })?;

    let Some(peer) = peer else {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Percakapan tidak ditemukan atau hanya tersedia untuk teman mutual yang aktif.",
        ));
    };

    Ok(InboxPeer {
        id: peer.id,
        name: peer.name,
        avatar_url: peer.avatar_url,
    })
}

pub async fn list_inbox_conversations(
    state: &AppState,
    headers: &HeaderMap,
    query: ListInboxConversationsQuery,
) -> Result<Json<ListInboxConversationsResponse>, ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let limit = pagination::clamp_limit(query.limit, INBOX_CONVERSATION_PAGE_LIMIT, 50);
    let cursor = pagination::decode_ts_cursor(query.cursor.as_deref());
    let cursor_ts = cursor.as_ref().map(|(ts, _)| *ts);
    let cursor_id = cursor.as_ref().and_then(|(_, id)| id.parse::<i64>().ok());

    let rows = inbox_repo::list_conversations(&state.db, user.id, cursor_ts, cursor_id, limit)
        .await
        .map_err(|e| {
            tracing::error!("list inbox conversations failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat daftar percakapan.")
        })?;

    let has_more = rows.len() as i64 > limit;
    let page_rows: Vec<_> = rows.into_iter().take(limit as usize).collect();
    let conv_ids: Vec<i64> = page_rows.iter().map(|r| r.id).collect();

    let unread_map = if conv_ids.is_empty() {
        Default::default()
    } else {
        inbox_repo::load_unread_counts(&state.db, &conv_ids, user.id)
            .await
            .unwrap_or_default()
    };

    let mut last_cursor: Option<String> = None;
    let mut items = Vec::with_capacity(page_rows.len());
    for r in page_rows {
        let id = r.id;
        let last_message_at = r.last_message_at;
        last_cursor = Some(pagination::encode_ts_cursor(
            last_message_at.timestamp_micros(),
            &id.to_string(),
        ));

        let last_message = r.lm_id.map(|mid| {
            let mtype: String = r.lm_message_type.unwrap_or_default();
            let content: String = r.lm_content_text.unwrap_or_default();
            let viewed_at: Option<DateTime<Utc>> = r.lm_viewed_at;
            let created_at: DateTime<Utc> = r.lm_created_at.unwrap_or_else(Utc::now);
            InboxMessagePreview {
                id: mid,
                sender_id: r.lm_sender_id.unwrap_or(0),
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
                id: r.peer_id,
                name: r.peer_name,
                avatar_url: r.peer_avatar_url,
            },
            last_message,
            unread_count: *unread_map.get(&id).unwrap_or(&0),
            last_message_at: last_message_at.to_rfc3339(),
        });
    }

    let meta = pagination::PageMeta::new(
        items.len(),
        limit,
        has_more,
        if has_more { last_cursor } else { None },
    );
    Ok(Json(ListInboxConversationsResponse { meta, items }))
}

pub async fn open_inbox_conversation(
    state: &AppState,
    headers: &HeaderMap,
    payload: OpenInboxConversationRequest,
) -> Result<(StatusCode, Json<OpenInboxConversationResponse>), ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if payload.user_id <= 0 || payload.user_id == user.id {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Target pengguna tidak valid.",
        ));
    }

    if !crate::infrastructure::rate_limit::allow(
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

    let target = inbox_repo::find_open_target(&state.db, user.id, payload.user_id)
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
    if !target.mutual {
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
    let row = inbox_repo::upsert_conversation(&state.db, low, high)
        .await
        .map_err(|e| {
            tracing::error!("open inbox conversation upsert failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuka percakapan.")
        })?;

    Ok((
        StatusCode::OK,
        Json(OpenInboxConversationResponse {
            id: row.id,
            peer: InboxPeer {
                id: target.id,
                name: target.name,
                avatar_url: target.avatar_url,
            },
            last_message_at: row.last_message_at.to_rfc3339(),
        }),
    ))
}

pub async fn list_inbox_messages(
    state: &AppState,
    headers: &HeaderMap,
    conversation_id: i64,
    query: ListInboxMessagesQuery,
) -> Result<Json<ListInboxMessagesResponse>, ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    require_conversation_access(state, conversation_id, user.id).await?;

    let limit = pagination::clamp_limit(query.limit, INBOX_MESSAGE_PAGE_LIMIT, 50);
    let base_url = state.public_base_url.trim_end_matches('/');

    let (rows, has_more, next_cursor): (Vec<InboxMessageRow>, bool, Option<String>) =
        if let Some(after_id) = query.after_id {
            let rows = inbox_repo::list_messages_after(&state.db, conversation_id, after_id, limit)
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
            let rows = inbox_repo::list_messages_before(&state.db, conversation_id, query.cursor, limit)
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

    let meta = pagination::PageMeta::new(items.len(), limit, has_more, next_cursor);
    Ok(Json(ListInboxMessagesResponse { meta, items }))
}

pub async fn send_inbox_message(
    state: &AppState,
    headers: &HeaderMap,
    conversation_id: i64,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<InboxMessageItem>), ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    require_conversation_access(state, conversation_id, user.id).await?;

    let ip = client_ip(headers);
    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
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
    if !crate::infrastructure::rate_limit::allow(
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

        let daily_count = inbox_repo::count_daily_media_messages(&state.db, user.id)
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
        media_file_id = crate::usecase::media::upload_object(
            state,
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

    let inserted = match inbox_repo::insert_message(
        &mut tx,
        conversation_id,
        user.id,
        &message_type,
        &content_text,
        &media_file_id,
        &media_mime,
        media_size,
    )
    .await
    {
        Ok(row) => row,
        Err(e) => {
            let _ = tx.rollback().await;
            if !media_file_id.is_empty() {
                crate::usecase::media::delete_object_best_effort(state, &media_file_id).await;
            }
            tracing::error!("insert inbox message failed: {e}");
            return Err(action_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal menyimpan pesan.",
            ));
        }
    };

    let msg_id: i64 = inserted.id;
    let conversation_created_at: DateTime<Utc> = inserted.created_at;
    if let Err(e) = inbox_repo::touch_conversation(
        &mut tx,
        conversation_id,
        conversation_created_at,
        msg_id,
        user.id,
    )
    .await
    {
        let _ = tx.rollback().await;
        if !media_file_id.is_empty() {
            crate::usecase::media::delete_object_best_effort(state, &media_file_id).await;
        }
        tracing::error!("update inbox conversation failed: {e}");
        return Err(action_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal memperbarui percakapan.",
        ));
    }

    if let Err(e) = tx.commit().await {
        if !media_file_id.is_empty() {
            crate::usecase::media::delete_object_best_effort(state, &media_file_id).await;
        }
        tracing::error!("commit inbox message failed: {e}");
        return Err(action_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Gagal menyimpan pesan.",
        ));
    }

    // Gamification (best-effort): daily streak + first-chat achievement.
    crate::usecase::playground::streak::touch_streak(state, user.id).await;
    crate::usecase::playground::streak::unlock(state, user.id, "first_chat").await;

    if message_type != "text" {
        crate::service::audit::record_log(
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
        edited_at: None,
        deleted_at: None,
        created_at: conversation_created_at,
    };
    let base_url = state.public_base_url.trim_end_matches('/');
    let item = map_message_item(item_row, base_url, user.id);
    Ok((StatusCode::CREATED, Json(item)))
}

pub async fn edit_inbox_message(
    state: &AppState,
    headers: &HeaderMap,
    message_id: i64,
    payload: EditInboxMessageRequest,
) -> Result<Json<InboxMessageItem>, ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let row = inbox_repo::find_message_access(&state.db, message_id)
        .await
        .map_err(|e| {
            tracing::error!("load inbox message for edit failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat pesan.")
        })?;
    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Pesan tidak ditemukan."));
    };
    require_conversation_access(state, row.conversation_id, user.id).await?;
    if row.deleted_at.is_some() {
        return Err(action_err(StatusCode::NOT_FOUND, "Pesan sudah dihapus."));
    }
    if row.sender_id != user.id {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Anda hanya dapat mengedit pesan sendiri.",
        ));
    }
    if row.message_type != "text" {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Hanya pesan teks yang dapat diedit.",
        ));
    }

    let text = sanitize_plain_text(&payload.content_text, MAX_TEXT_CHARS, false)
        .map_err(|m| action_err(StatusCode::BAD_REQUEST, m))?;

    let updated = inbox_repo::update_message_text(&state.db, message_id, user.id, &text)
        .await
        .map_err(|e| {
            tracing::error!("update inbox message failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal mengedit pesan.")
        })?
        .ok_or_else(|| action_err(StatusCode::NOT_FOUND, "Pesan tidak ditemukan."))?;

    let base_url = state.public_base_url.trim_end_matches('/');
    Ok(Json(map_message_item(updated, base_url, user.id)))
}

pub async fn delete_inbox_message(
    state: &AppState,
    headers: &HeaderMap,
    message_id: i64,
) -> Result<Json<InboxDeleteResponse>, ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let row = inbox_repo::find_message_access(&state.db, message_id)
        .await
        .map_err(|e| {
            tracing::error!("load inbox message for delete failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat pesan.")
        })?;
    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Pesan tidak ditemukan."));
    };
    require_conversation_access(state, row.conversation_id, user.id).await?;
    if row.sender_id != user.id {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Anda hanya dapat menghapus pesan sendiri.",
        ));
    }

    inbox_repo::soft_delete_message(&state.db, message_id, user.id)
        .await
        .map_err(|e| {
            tracing::error!("delete inbox message failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghapus pesan.")
        })?;

    if !row.media_file_id.is_empty() {
        crate::usecase::media::delete_object_best_effort(state, &row.media_file_id).await;
    }
    if let Err(e) = inbox_repo::resync_conversation_last_message(&state.db, row.conversation_id).await {
        tracing::warn!("resync inbox conversation last message failed: {e}");
    }

    Ok(Json(InboxDeleteResponse { ok: true }))
}

pub async fn mark_inbox_conversation_read(
    state: &AppState,
    headers: &HeaderMap,
    conversation_id: i64,
) -> Result<Json<InboxReadResponse>, ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };
    require_conversation_access(state, conversation_id, user.id).await?;

    let max_id = inbox_repo::max_message_id(&state.db, conversation_id)
        .await
        .unwrap_or(0);

    inbox_repo::mark_conversation_read(&state.db, conversation_id, user.id, max_id)
        .await
        .map_err(|e| {
            tracing::error!("mark inbox read failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menandai pesan dibaca.")
        })?;

    Ok(Json(InboxReadResponse { ok: true }))
}

pub async fn inbox_unread_summary(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Json<InboxUnreadResponse>, ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let unread_total = inbox_repo::unread_total(&state.db, user.id)
        .await
        .unwrap_or(0);

    let latest_row = inbox_repo::latest_unread(&state.db, user.id)
        .await
        .map_err(|e| {
            tracing::error!("inbox unread summary latest failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat ringkasan inbox.")
        })?;

    let latest = latest_row.map(|r| {
        let viewed = r.viewed_at.is_some();
        let is_read = r.id <= r.my_last_read;
        InboxLatestMessage {
            id: r.id,
            conversation_id: r.conversation_id,
            sender_id: r.sender_id,
            sender_name: r.sender_name,
            sender_avatar_url: r.sender_avatar_url,
            preview: message_preview(&r.message_type, &r.content_text, viewed),
            message_type: r.message_type,
            is_read,
            created_at: r.created_at.to_rfc3339(),
        }
    });

    Ok(Json(InboxUnreadResponse {
        unread_total,
        latest,
    }))
}

pub async fn serve_inbox_media(
    state: &AppState,
    headers: &HeaderMap,
    message_id: i64,
) -> Result<Response, ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let row = inbox_repo::find_message_media(&state.db, message_id)
        .await
        .map_err(|e| {
            tracing::error!("load inbox media failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat gambar.")
        })?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Gambar tidak ditemukan."));
    };
    if row.message_type != "image" || row.media_file_id.is_empty() {
        return Err(action_err(
            StatusCode::NOT_FOUND,
            "Gambar tidak ditemukan atau harus dibuka lewat fitur sekali lihat.",
        ));
    }
    require_conversation_access(state, row.conversation_id, user.id).await?;

    crate::usecase::media::stream_file_response(state, &row.media_file_id, "private, no-store")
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
    state: &AppState,
    headers: &HeaderMap,
    message_id: i64,
) -> Result<Response, ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let row = inbox_repo::find_view_once(&state.db, message_id)
        .await
        .map_err(|e| {
            tracing::error!("load inbox view-once failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat pesan.")
        })?;

    let Some(row) = row else {
        return Err(action_err(StatusCode::NOT_FOUND, "Pesan tidak ditemukan."));
    };

    if row.message_type != "view_once" {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Pesan ini bukan pesan sekali lihat.",
        ));
    }
    require_conversation_access(state, row.conversation_id, user.id).await?;
    if row.sender_id == user.id {
        return Err(action_err(
            StatusCode::FORBIDDEN,
            "Pengirim tidak dapat membuka pesan sekali lihat miliknya.",
        ));
    }
    if row.viewed_at.is_some() {
        return Err(action_err(
            StatusCode::GONE,
            "Pesan sekali lihat ini sudah pernah dibuka.",
        ));
    }

    let claimed = inbox_repo::claim_view_once(&state.db, message_id, user.id)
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
    let media_file_id = claimed.media_file_id;
    let media_mime = claimed.media_mime;

    let bytes = match crate::usecase::media::download_object_bytes(state, &media_file_id).await {
        Ok(bytes) => bytes,
        Err(code) => {
            inbox_repo::release_view_once(&state.db, message_id, user.id).await;
            return Err(action_err(
                code,
                "Gagal mengambil gambar sekali lihat. Coba lagi.",
            ));
        }
    };

    crate::usecase::media::delete_object_best_effort(state, &media_file_id).await;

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
