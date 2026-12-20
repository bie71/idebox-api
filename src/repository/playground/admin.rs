use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use std::collections::HashMap;

use crate::model::playground::admin::ReactionBreakdown;

pub struct AdminUserRow {
    pub id: i32,
    pub email: String,
    pub name: String,
    pub avatar_url: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub last_login_at: DateTime<Utc>,
    pub posts_count: i64,
    pub comments_count: i64,
    pub reactions_given_count: i64,
    pub reactions_received_count: i64,
}

pub struct UpdatedUserRow {
    pub id: i32,
    pub email: String,
    pub name: String,
    pub avatar_url: String,
    pub created_at: DateTime<Utc>,
    pub last_login_at: DateTime<Utc>,
}

pub struct AdminPostRow {
    pub id: i32,
    pub user_id: i32,
    pub post_type: String,
    pub content_text: String,
    pub style_preset: String,
    pub text_style: String,
    pub text_align: String,
    pub visibility: String,
    pub media_file_id: String,
    pub created_at: DateTime<Utc>,
    pub author_name: String,
    pub author_email: String,
    pub author_avatar_url: String,
    pub author_status: String,
}

pub struct ReactionUserRow {
    pub post_id: i32,
    pub user_id: i32,
    pub name: String,
    pub email: String,
    pub avatar_url: String,
    pub reaction_type: String,
    pub created_at: DateTime<Utc>,
}

pub struct CommentRow {
    pub id: i32,
    pub post_id: i32,
    pub user_id: i32,
    pub author_name: String,
    pub author_email: String,
    pub author_avatar_url: String,
    pub content_text: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,
}

pub async fn list_users(
    pool: &PgPool,
    cursor_ts: Option<i64>,
    cursor_id: Option<i32>,
    limit: i64,
) -> Result<Vec<AdminUserRow>, sqlx::Error> {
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
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| AdminUserRow {
            id: r.try_get("id").unwrap_or(0),
            email: r.try_get("email").unwrap_or_default(),
            name: r.try_get("name").unwrap_or_default(),
            avatar_url: r.try_get("avatar_url").unwrap_or_default(),
            status: r.try_get("status").unwrap_or_default(),
            created_at: r
                .try_get("created_at")
                .unwrap_or_else(|_| Utc::now()),
            last_login_at: r
                .try_get("last_login_at")
                .unwrap_or_else(|_| Utc::now()),
            posts_count: r.try_get("posts_count").unwrap_or(0),
            comments_count: r.try_get("comments_count").unwrap_or(0),
            reactions_given_count: r.try_get("reactions_given_count").unwrap_or(0),
            reactions_received_count: r.try_get("reactions_received_count").unwrap_or(0),
        })
        .collect())
}

pub async fn update_user_status(
    pool: &PgPool,
    user_id: i32,
    status: &str,
) -> Result<Option<UpdatedUserRow>, sqlx::Error> {
    let row = sqlx::query(
        "UPDATE playground_users SET status = $1 WHERE id = $2
         RETURNING id, email, name, avatar_url, status, created_at, last_login_at",
    )
    .bind(status)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| UpdatedUserRow {
        id: r.try_get("id").unwrap_or(user_id),
        email: r.try_get("email").unwrap_or_default(),
        name: r.try_get("name").unwrap_or_default(),
        avatar_url: r.try_get("avatar_url").unwrap_or_default(),
        created_at: r
            .try_get("created_at")
            .unwrap_or_else(|_| Utc::now()),
        last_login_at: r
            .try_get("last_login_at")
            .unwrap_or_else(|_| Utc::now()),
    }))
}

pub async fn delete_user_sessions(pool: &PgPool, user_id: i32) {
    let _ = sqlx::query("DELETE FROM playground_sessions WHERE user_id = $1")
        .bind(user_id)
        .execute(pool)
        .await;
}

pub async fn list_posts(
    pool: &PgPool,
    user_id: Option<i32>,
    q_pattern: Option<&str>,
    cursor: Option<i32>,
    limit: i64,
) -> Result<Vec<AdminPostRow>, sqlx::Error> {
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
    .bind(user_id)
    .bind(q_pattern)
    .bind(cursor)
    .bind(limit + 1)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| AdminPostRow {
            id: r.try_get("id").unwrap_or(0),
            user_id: r.try_get("user_id").unwrap_or(0),
            post_type: r.try_get("post_type").unwrap_or_default(),
            content_text: r.try_get("content_text").unwrap_or_default(),
            style_preset: r.try_get("style_preset").unwrap_or_default(),
            text_style: r
                .try_get("text_style")
                .unwrap_or_else(|_| "classic".to_string()),
            text_align: r
                .try_get("text_align")
                .unwrap_or_else(|_| "center".to_string()),
            visibility: r
                .try_get("visibility")
                .unwrap_or_else(|_| "public".to_string()),
            media_file_id: r.try_get("media_file_id").unwrap_or_default(),
            created_at: r
                .try_get("created_at")
                .unwrap_or_else(|_| Utc::now()),
            author_name: r.try_get("author_name").unwrap_or_default(),
            author_email: r.try_get("author_email").unwrap_or_default(),
            author_avatar_url: r.try_get("author_avatar_url").unwrap_or_default(),
            author_status: r.try_get("author_status").unwrap_or_default(),
        })
        .collect())
}

pub async fn list_reactions_for_posts(
    pool: &PgPool,
    post_ids: &[i32],
) -> Result<Vec<ReactionUserRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT r.post_id, r.user_id, r.reaction_type, r.created_at,
                u.name, u.email, u.avatar_url
         FROM playground_reactions r
         JOIN playground_users u ON u.id = r.user_id
         WHERE r.post_id = ANY($1)
         ORDER BY r.created_at DESC",
    )
    .bind(post_ids)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|rr| ReactionUserRow {
            post_id: rr.try_get("post_id").unwrap_or(0),
            user_id: rr.try_get("user_id").unwrap_or(0),
            name: rr.try_get("name").unwrap_or_default(),
            email: rr.try_get("email").unwrap_or_default(),
            avatar_url: rr.try_get("avatar_url").unwrap_or_default(),
            reaction_type: rr.try_get("reaction_type").unwrap_or_default(),
            created_at: rr
                .try_get("created_at")
                .unwrap_or_else(|_| Utc::now()),
        })
        .collect())
}

pub async fn list_comments_for_posts(
    pool: &PgPool,
    post_ids: &[i32],
) -> Result<Vec<CommentRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT c.id, c.post_id, c.user_id, c.content_text, c.created_at, c.updated_at,
                u.name AS author_name, u.email AS author_email, u.avatar_url AS author_avatar_url
         FROM playground_comments c
         JOIN playground_users u ON u.id = c.user_id
         WHERE c.post_id = ANY($1)
         ORDER BY c.created_at ASC, c.id ASC",
    )
    .bind(post_ids)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|cr| CommentRow {
            id: cr.try_get("id").unwrap_or(0),
            post_id: cr.try_get("post_id").unwrap_or(0),
            user_id: cr.try_get("user_id").unwrap_or(0),
            author_name: cr.try_get("author_name").unwrap_or_default(),
            author_email: cr.try_get("author_email").unwrap_or_default(),
            author_avatar_url: cr.try_get("author_avatar_url").unwrap_or_default(),
            content_text: cr.try_get("content_text").unwrap_or_default(),
            created_at: cr
                .try_get("created_at")
                .unwrap_or_else(|_| Utc::now()),
            updated_at: cr.try_get("updated_at").ok().flatten(),
        })
        .collect())
}

pub async fn load_reaction_breakdowns(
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

pub async fn find_post_media(
    pool: &PgPool,
    post_id: i32,
) -> Result<Option<String>, sqlx::Error> {
    let row = sqlx::query("SELECT media_file_id FROM playground_posts WHERE id = $1")
        .bind(post_id)
        .fetch_optional(pool)
        .await?;

    Ok(row.map(|r| r.try_get("media_file_id").unwrap_or_default()))
}

pub async fn delete_post(pool: &PgPool, post_id: i32) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM playground_posts WHERE id = $1")
        .bind(post_id)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn delete_media_by_file_id(pool: &PgPool, drive_file_id: &str) {
    let _ = sqlx::query("DELETE FROM playground_media WHERE drive_file_id = $1")
        .bind(drive_file_id)
        .execute(pool)
        .await;
}

pub async fn delete_comment(pool: &PgPool, comment_id: i32) -> Result<u64, sqlx::Error> {
    sqlx::query("DELETE FROM playground_comments WHERE id = $1")
        .bind(comment_id)
        .execute(pool)
        .await
        .map(|res| res.rows_affected())
}
