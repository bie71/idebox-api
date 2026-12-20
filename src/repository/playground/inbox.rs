use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::collections::HashMap;

pub struct InboxPeerRow {
    pub id: i32,
    pub name: String,
    pub avatar_url: String,
}

pub struct ConversationListRow {
    pub id: i64,
    pub last_message_at: DateTime<Utc>,
    pub peer_id: i32,
    pub peer_name: String,
    pub peer_avatar_url: String,
    pub lm_id: Option<i64>,
    pub lm_sender_id: Option<i32>,
    pub lm_message_type: Option<String>,
    pub lm_content_text: Option<String>,
    pub lm_viewed_at: Option<DateTime<Utc>>,
    pub lm_created_at: Option<DateTime<Utc>>,
}

pub struct OpenTargetRow {
    pub id: i32,
    pub name: String,
    pub avatar_url: String,
    pub mutual: bool,
}

pub struct ConversationUpsertRow {
    pub id: i64,
    pub last_message_at: DateTime<Utc>,
}

pub struct InboxMessageRow {
    pub id: i64,
    pub conversation_id: i64,
    pub sender_id: i32,
    pub message_type: String,
    pub content_text: String,
    pub media_file_id: String,
    pub viewed_at: Option<DateTime<Utc>>,
    pub edited_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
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
            edited_at: row.try_get("edited_at")?,
            deleted_at: row.try_get("deleted_at")?,
            created_at: row.try_get("created_at")?,
        })
    }
}

pub struct MessageAccessRow {
    pub conversation_id: i64,
    pub sender_id: i32,
    pub message_type: String,
    pub media_file_id: String,
    pub deleted_at: Option<DateTime<Utc>>,
}

pub struct InsertedMessageRow {
    pub id: i64,
    pub created_at: DateTime<Utc>,
}

pub struct LatestUnreadRow {
    pub id: i64,
    pub conversation_id: i64,
    pub sender_id: i32,
    pub sender_name: String,
    pub sender_avatar_url: String,
    pub message_type: String,
    pub content_text: String,
    pub viewed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub my_last_read: i64,
}

pub struct MessageMediaRow {
    pub conversation_id: i64,
    pub message_type: String,
    pub media_file_id: String,
}

pub struct ViewOnceRow {
    pub conversation_id: i64,
    pub sender_id: i32,
    pub message_type: String,
    pub viewed_at: Option<DateTime<Utc>>,
}

pub struct ClaimedViewOnceRow {
    pub media_file_id: String,
    pub media_mime: String,
}

/// Participant + mutual-friend check for a conversation, returning peer info.
pub async fn require_conversation_access(
    pool: &PgPool,
    conversation_id: i64,
    user_id: i32,
) -> Result<Option<InboxPeerRow>, sqlx::Error> {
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
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|row| InboxPeerRow {
        id: row.try_get("id").unwrap_or(0),
        name: row.try_get("name").unwrap_or_default(),
        avatar_url: row.try_get("avatar_url").unwrap_or_default(),
    }))
}

pub async fn list_conversations(
    pool: &PgPool,
    user_id: i32,
    cursor_ts: Option<i64>,
    cursor_id: Option<i64>,
    limit: i64,
) -> Result<Vec<ConversationListRow>, sqlx::Error> {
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
           WHERE m.conversation_id = c.id AND m.deleted_at IS NULL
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
    .bind(user_id)
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| ConversationListRow {
            id: r.try_get("id").unwrap_or(0),
            last_message_at: r
                .try_get("last_message_at")
                .unwrap_or_else(|_| Utc::now()),
            peer_id: r.try_get("peer_id").unwrap_or(0),
            peer_name: r.try_get("peer_name").unwrap_or_default(),
            peer_avatar_url: r.try_get("peer_avatar_url").unwrap_or_default(),
            lm_id: r.try_get("lm_id").ok().flatten(),
            lm_sender_id: r.try_get("lm_sender_id").ok().flatten(),
            lm_message_type: r.try_get("lm_message_type").ok().flatten(),
            lm_content_text: r.try_get("lm_content_text").ok().flatten(),
            lm_viewed_at: r.try_get("lm_viewed_at").ok().flatten(),
            lm_created_at: r.try_get("lm_created_at").ok().flatten(),
        })
        .collect())
}

pub async fn load_unread_counts(
    pool: &PgPool,
    conv_ids: &[i64],
    user_id: i32,
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT c.id AS conversation_id, COUNT(m.id)::bigint AS unread
         FROM playground_inbox_conversations c
         LEFT JOIN playground_inbox_messages m
           ON m.conversation_id = c.id
          AND m.deleted_at IS NULL
          AND m.sender_id <> $2
          AND m.id > CASE WHEN c.user_low_id = $2 THEN c.last_read_low_id ELSE c.last_read_high_id END
         WHERE c.id = ANY($1)
         GROUP BY c.id",
    )
    .bind(conv_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    let mut unread_map = HashMap::new();
    for r in rows {
        let cid: i64 = r.try_get("conversation_id").unwrap_or(0);
        let unread: i64 = r.try_get("unread").unwrap_or(0);
        unread_map.insert(cid, unread);
    }
    Ok(unread_map)
}

pub async fn find_open_target(
    pool: &PgPool,
    viewer_id: i32,
    target_id: i32,
) -> Result<Option<OpenTargetRow>, sqlx::Error> {
    let row = sqlx::query(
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
    .bind(viewer_id)
    .bind(target_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| OpenTargetRow {
        id: r.try_get("id").unwrap_or(0),
        name: r.try_get("name").unwrap_or_default(),
        avatar_url: r.try_get("avatar_url").unwrap_or_default(),
        mutual: r.try_get("mutual").unwrap_or(false),
    }))
}

pub async fn upsert_conversation(
    pool: &PgPool,
    low: i32,
    high: i32,
) -> Result<ConversationUpsertRow, sqlx::Error> {
    let row = sqlx::query(
        "INSERT INTO playground_inbox_conversations (user_low_id, user_high_id)
         VALUES ($1, $2)
         ON CONFLICT (user_low_id, user_high_id)
         DO UPDATE SET user_low_id = playground_inbox_conversations.user_low_id
         RETURNING id, last_message_at",
    )
    .bind(low)
    .bind(high)
    .fetch_one(pool)
    .await?;

    Ok(ConversationUpsertRow {
        id: row.try_get("id").unwrap_or(0),
        last_message_at: row
            .try_get("last_message_at")
            .unwrap_or_else(|_| Utc::now()),
    })
}

pub async fn list_messages_after(
    pool: &PgPool,
    conversation_id: i64,
    after_id: i64,
    limit: i64,
) -> Result<Vec<InboxMessageRow>, sqlx::Error> {
    sqlx::query_as::<_, InboxMessageRow>(
        "SELECT id, conversation_id, sender_id, message_type, content_text,
                media_file_id, viewed_at, edited_at, deleted_at, created_at
         FROM playground_inbox_messages
         WHERE conversation_id = $1 AND id > $2
         ORDER BY id ASC
         LIMIT $3",
    )
    .bind(conversation_id)
    .bind(after_id)
    .bind(limit + 1)
    .fetch_all(pool)
    .await
}

pub async fn list_messages_before(
    pool: &PgPool,
    conversation_id: i64,
    cursor: Option<i64>,
    limit: i64,
) -> Result<Vec<InboxMessageRow>, sqlx::Error> {
    sqlx::query_as::<_, InboxMessageRow>(
        "SELECT id, conversation_id, sender_id, message_type, content_text,
                media_file_id, viewed_at, edited_at, deleted_at, created_at
         FROM playground_inbox_messages
         WHERE conversation_id = $1
           AND ($2::bigint IS NULL OR id < $2)
         ORDER BY id DESC
         LIMIT $3",
    )
    .bind(conversation_id)
    .bind(cursor)
    .bind(limit + 1)
    .fetch_all(pool)
    .await
}

pub async fn count_daily_media_messages(
    pool: &PgPool,
    sender_id: i32,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM playground_inbox_messages
         WHERE sender_id = $1
           AND message_type IN ('image', 'view_once')
           AND created_at > NOW() - INTERVAL '24 hours'",
    )
    .bind(sender_id)
    .fetch_one(pool)
    .await
}

pub async fn insert_message(
    tx: &mut Transaction<'_, Postgres>,
    conversation_id: i64,
    sender_id: i32,
    message_type: &str,
    content_text: &str,
    media_file_id: &str,
    media_mime: &str,
    media_size: i64,
) -> Result<InsertedMessageRow, sqlx::Error> {
    let row = sqlx::query(
        "INSERT INTO playground_inbox_messages
            (conversation_id, sender_id, message_type, content_text, media_file_id, media_mime, media_size)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING id, conversation_id, sender_id, message_type, content_text,
                   media_file_id, viewed_at, edited_at, deleted_at, created_at",
    )
    .bind(conversation_id)
    .bind(sender_id)
    .bind(message_type)
    .bind(content_text)
    .bind(media_file_id)
    .bind(media_mime)
    .bind(media_size)
    .fetch_one(&mut **tx)
    .await?;

    Ok(InsertedMessageRow {
        id: row.try_get("id").unwrap_or(0),
        created_at: row
            .try_get("created_at")
            .unwrap_or_else(|_| Utc::now()),
    })
}

pub async fn touch_conversation(
    tx: &mut Transaction<'_, Postgres>,
    conversation_id: i64,
    last_message_at: DateTime<Utc>,
    message_id: i64,
    sender_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE playground_inbox_conversations
         SET last_message_at = $2,
             last_message_id = $3,
             last_read_low_id = CASE WHEN user_low_id = $4 THEN GREATEST(last_read_low_id, $3) ELSE last_read_low_id END,
             last_read_high_id = CASE WHEN user_high_id = $4 THEN GREATEST(last_read_high_id, $3) ELSE last_read_high_id END
         WHERE id = $1",
    )
    .bind(conversation_id)
    .bind(last_message_at)
    .bind(message_id)
    .bind(sender_id)
    .execute(&mut **tx)
    .await
    .map(|_| ())
}

pub async fn max_message_id(pool: &PgPool, conversation_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(MAX(id), 0) FROM playground_inbox_messages WHERE conversation_id = $1",
    )
    .bind(conversation_id)
    .fetch_one(pool)
    .await
}

pub async fn mark_conversation_read(
    pool: &PgPool,
    conversation_id: i64,
    user_id: i32,
    max_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE playground_inbox_conversations
         SET last_read_low_id = CASE WHEN user_low_id = $2 THEN GREATEST(last_read_low_id, $3) ELSE last_read_low_id END,
             last_read_high_id = CASE WHEN user_high_id = $2 THEN GREATEST(last_read_high_id, $3) ELSE last_read_high_id END
         WHERE id = $1",
    )
    .bind(conversation_id)
    .bind(user_id)
    .bind(max_id)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn unread_total(pool: &PgPool, user_id: i32) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*)::bigint
         FROM playground_inbox_messages m
         JOIN playground_inbox_conversations c ON c.id = m.conversation_id
         JOIN playground_users peer
           ON peer.id = CASE WHEN c.user_low_id = $1 THEN c.user_high_id ELSE c.user_low_id END
         WHERE (c.user_low_id = $1 OR c.user_high_id = $1)
           AND peer.status = 'active'
           AND m.deleted_at IS NULL
           AND m.sender_id <> $1
           AND m.id > CASE WHEN c.user_low_id = $1 THEN c.last_read_low_id ELSE c.last_read_high_id END
           AND EXISTS (
             SELECT 1 FROM playground_friendships f
             WHERE f.status = 'accepted'
               AND LEAST(f.requester_id, f.addressee_id) = LEAST($1, peer.id)
               AND GREATEST(f.requester_id, f.addressee_id) = GREATEST($1, peer.id)
           )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn latest_unread(pool: &PgPool, user_id: i32) -> Result<Option<LatestUnreadRow>, sqlx::Error> {
    let row = sqlx::query(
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
           AND m.deleted_at IS NULL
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
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| LatestUnreadRow {
        id: r.try_get("id").unwrap_or(0),
        conversation_id: r.try_get("conversation_id").unwrap_or(0),
        sender_id: r.try_get("sender_id").unwrap_or(0),
        sender_name: r.try_get("sender_name").unwrap_or_default(),
        sender_avatar_url: r.try_get("sender_avatar_url").unwrap_or_default(),
        message_type: r.try_get("message_type").unwrap_or_default(),
        content_text: r.try_get("content_text").unwrap_or_default(),
        viewed_at: r.try_get("viewed_at").ok().flatten(),
        created_at: r
            .try_get("created_at")
            .unwrap_or_else(|_| Utc::now()),
        my_last_read: r.try_get("my_last_read").unwrap_or(0),
    }))
}

pub async fn find_message_media(
    pool: &PgPool,
    message_id: i64,
) -> Result<Option<MessageMediaRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT conversation_id, message_type, media_file_id
         FROM playground_inbox_messages
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(message_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| MessageMediaRow {
        conversation_id: r.try_get("conversation_id").unwrap_or(0),
        message_type: r.try_get("message_type").unwrap_or_default(),
        media_file_id: r.try_get("media_file_id").unwrap_or_default(),
    }))
}

pub async fn find_view_once(
    pool: &PgPool,
    message_id: i64,
) -> Result<Option<ViewOnceRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT conversation_id, sender_id, message_type, viewed_at
         FROM playground_inbox_messages
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(message_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| ViewOnceRow {
        conversation_id: r.try_get("conversation_id").unwrap_or(0),
        sender_id: r.try_get("sender_id").unwrap_or(0),
        message_type: r.try_get("message_type").unwrap_or_default(),
        viewed_at: r.try_get("viewed_at").ok().flatten(),
    }))
}

pub async fn claim_view_once(
    pool: &PgPool,
    message_id: i64,
    user_id: i32,
) -> Result<Option<ClaimedViewOnceRow>, sqlx::Error> {
    let row = sqlx::query(
        "UPDATE playground_inbox_messages
         SET viewed_at = NOW(), viewed_by = $2
         WHERE id = $1
           AND message_type = 'view_once'
           AND viewed_at IS NULL
           AND deleted_at IS NULL
           AND sender_id <> $2
         RETURNING media_file_id, media_mime",
    )
    .bind(message_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| ClaimedViewOnceRow {
        media_file_id: r.try_get("media_file_id").unwrap_or_default(),
        media_mime: r
            .try_get("media_mime")
            .unwrap_or_else(|_| "application/octet-stream".to_string()),
    }))
}

pub async fn release_view_once(pool: &PgPool, message_id: i64, user_id: i32) {
    let _ = sqlx::query(
        "UPDATE playground_inbox_messages
         SET viewed_at = NULL, viewed_by = NULL
         WHERE id = $1 AND viewed_by = $2",
    )
    .bind(message_id)
    .bind(user_id)
    .execute(pool)
    .await;
}

pub async fn find_message_access(
    pool: &PgPool,
    message_id: i64,
) -> Result<Option<MessageAccessRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT conversation_id, sender_id, message_type, media_file_id, deleted_at
         FROM playground_inbox_messages
         WHERE id = $1",
    )
    .bind(message_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| MessageAccessRow {
        conversation_id: r.try_get("conversation_id").unwrap_or(0),
        sender_id: r.try_get("sender_id").unwrap_or(0),
        message_type: r.try_get("message_type").unwrap_or_default(),
        media_file_id: r.try_get("media_file_id").unwrap_or_default(),
        deleted_at: r.try_get("deleted_at").ok().flatten(),
    }))
}

pub async fn update_message_text(
    pool: &PgPool,
    message_id: i64,
    sender_id: i32,
    content_text: &str,
) -> Result<Option<InboxMessageRow>, sqlx::Error> {
    sqlx::query_as::<_, InboxMessageRow>(
        "UPDATE playground_inbox_messages
         SET content_text = $3, edited_at = NOW()
         WHERE id = $1
           AND sender_id = $2
           AND message_type = 'text'
           AND deleted_at IS NULL
         RETURNING id, conversation_id, sender_id, message_type, content_text,
                   media_file_id, viewed_at, edited_at, deleted_at, created_at",
    )
    .bind(message_id)
    .bind(sender_id)
    .bind(content_text)
    .fetch_optional(pool)
    .await
}

pub async fn soft_delete_message(
    pool: &PgPool,
    message_id: i64,
    sender_id: i32,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE playground_inbox_messages
         SET deleted_at = COALESCE(deleted_at, NOW()),
             content_text = '',
             media_file_id = '',
             media_mime = '',
             media_size = 0
         WHERE id = $1 AND sender_id = $2",
    )
    .bind(message_id)
    .bind(sender_id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn resync_conversation_last_message(
    pool: &PgPool,
    conversation_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE playground_inbox_conversations c
         SET last_message_id = COALESCE((
               SELECT MAX(m.id) FROM playground_inbox_messages m
               WHERE m.conversation_id = c.id AND m.deleted_at IS NULL
             ), 0),
             last_message_at = COALESCE((
               SELECT MAX(m.created_at) FROM playground_inbox_messages m
               WHERE m.conversation_id = c.id AND m.deleted_at IS NULL
             ), c.created_at)
         WHERE c.id = $1",
    )
    .bind(conversation_id)
    .execute(pool)
    .await
    .map(|_| ())
}
