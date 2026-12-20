use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use std::collections::HashMap;

use crate::model::playground::posts::ReactionBreakdown;

pub struct ListPostRow {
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
    pub author_avatar_url: String,
    pub author_email: String,
    pub author_email_visibility: String,
    pub comments_count: i64,
}

pub struct InsertedPostRow {
    pub id: i32,
    pub created_at: DateTime<Utc>,
}

pub struct PostDeleteRow {
    pub user_id: i32,
    pub media_file_id: String,
}

pub struct PostVisibilityRow {
    pub user_id: i32,
    pub visibility: String,
    pub media_file_id: String,
}

pub struct PostAccessRow {
    pub user_id: i32,
    pub visibility: String,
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
        let entry = map
            .entry(pid)
            .or_insert_with(|| (0, ReactionBreakdown::default()));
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
    pool: &PgPool,
    cursor: Option<i32>,
    user_id: Option<i32>,
    viewer_id: Option<i32>,
    filter: &str,
    limit: i64,
) -> Result<Vec<ListPostRow>, sqlx::Error> {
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
    .bind(cursor)
    .bind(user_id)
    .bind(viewer_id)
    .bind(filter)
    .bind(limit + 1)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| ListPostRow {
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
            created_at: r.try_get("created_at").unwrap_or_else(|_| Utc::now()),
            author_name: r.try_get("author_name").unwrap_or_default(),
            author_avatar_url: r.try_get("author_avatar_url").unwrap_or_default(),
            author_email: r.try_get("author_email").unwrap_or_default(),
            author_email_visibility: r
                .try_get("author_email_visibility")
                .unwrap_or_else(|_| "private".to_string()),
            comments_count: r.try_get("comments_count").unwrap_or(0),
        })
        .collect())
}

pub async fn load_viewer_reactions(
    pool: &PgPool,
    viewer_id: i32,
    post_ids: &[i32],
) -> HashMap<i32, String> {
    let mut viewer_reactions: HashMap<i32, String> = HashMap::new();
    let vrows = sqlx::query(
        "SELECT post_id, reaction_type
         FROM playground_reactions
         WHERE user_id = $1 AND post_id = ANY($2)",
    )
    .bind(viewer_id)
    .bind(post_ids)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    for vr in vrows {
        if let (Ok(pid), Ok(rt)) = (
            vr.try_get::<i32, _>("post_id"),
            vr.try_get::<String, _>("reaction_type"),
        ) {
            viewer_reactions.insert(pid, rt);
        }
    }
    viewer_reactions
}

pub async fn find_owned_unattached_media_visibility(
    pool: &PgPool,
    drive_file_id: &str,
    user_id: i32,
) -> Result<Option<String>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, visibility FROM playground_media
         WHERE drive_file_id = $1 AND user_id = $2 AND attached_post_id IS NULL",
    )
    .bind(drive_file_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|media_row| {
        media_row
            .try_get("visibility")
            .unwrap_or_else(|_| "public".to_string())
    }))
}

pub async fn is_duplicate_post(pool: &PgPool, user_id: i32, content_text: &str) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM playground_posts
            WHERE user_id = $1
              AND content_text = $2
              AND created_at > NOW() - INTERVAL '5 minutes'
        )",
    )
    .bind(user_id)
    .bind(content_text)
    .fetch_one(pool)
    .await
    .unwrap_or(false)
}

pub async fn insert_post(
    pool: &PgPool,
    user_id: i32,
    post_type: &str,
    content_text: &str,
    style_preset: &str,
    text_style: &str,
    text_align: &str,
    visibility: &str,
    media_file_id: &str,
) -> Result<InsertedPostRow, sqlx::Error> {
    let row = sqlx::query(
        "INSERT INTO playground_posts
            (user_id, post_type, content_text, style_preset, text_style, text_align, visibility, media_file_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING id, created_at",
    )
    .bind(user_id)
    .bind(post_type)
    .bind(content_text)
    .bind(style_preset)
    .bind(text_style)
    .bind(text_align)
    .bind(visibility)
    .bind(media_file_id)
    .fetch_one(pool)
    .await?;

    Ok(InsertedPostRow {
        id: row.try_get("id").unwrap_or(0),
        created_at: row.try_get("created_at").unwrap_or_else(|_| Utc::now()),
    })
}

pub async fn attach_post_media(
    pool: &PgPool,
    post_id: i32,
    visibility: &str,
    drive_file_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE playground_media SET attached_post_id = $1, visibility = $2 WHERE drive_file_id = $3",
    )
    .bind(post_id)
    .bind(visibility)
    .bind(drive_file_id)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn find_post_for_delete(
    pool: &PgPool,
    post_id: i32,
) -> Result<Option<PostDeleteRow>, sqlx::Error> {
    let row = sqlx::query("SELECT user_id, media_file_id FROM playground_posts WHERE id = $1")
        .bind(post_id)
        .fetch_optional(pool)
        .await?;

    Ok(row.map(|r| PostDeleteRow {
        user_id: r.try_get("user_id").unwrap_or(0),
        media_file_id: r.try_get("media_file_id").unwrap_or_default(),
    }))
}

pub async fn delete_post_row(pool: &PgPool, post_id: i32) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM playground_posts WHERE id = $1")
        .bind(post_id)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn delete_media_by_drive_id(pool: &PgPool, drive_file_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM playground_media WHERE drive_file_id = $1")
        .bind(drive_file_id)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn find_post_for_visibility(
    pool: &PgPool,
    post_id: i32,
) -> Result<Option<PostVisibilityRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT user_id, visibility, media_file_id FROM playground_posts WHERE id = $1",
    )
    .bind(post_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| PostVisibilityRow {
        user_id: r.try_get("user_id").unwrap_or(0),
        visibility: r
            .try_get("visibility")
            .unwrap_or_else(|_| "public".to_string()),
        media_file_id: r.try_get("media_file_id").unwrap_or_default(),
    }))
}

pub async fn update_post_visibility(
    pool: &PgPool,
    post_id: i32,
    visibility: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE playground_posts SET visibility = $1 WHERE id = $2")
        .bind(visibility)
        .bind(post_id)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn update_media_visibility(
    pool: &PgPool,
    drive_file_id: &str,
    visibility: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE playground_media SET visibility = $1 WHERE drive_file_id = $2")
        .bind(visibility)
        .bind(drive_file_id)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn find_post_access(
    pool: &PgPool,
    post_id: i32,
) -> Result<Option<PostAccessRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT p.user_id, p.visibility
         FROM playground_posts p
         JOIN playground_users u ON u.id = p.user_id
         WHERE p.id = $1 AND u.status = 'active'",
    )
    .bind(post_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| PostAccessRow {
        user_id: r.try_get("user_id").unwrap_or(0),
        visibility: r
            .try_get("visibility")
            .unwrap_or_else(|_| "public".to_string()),
    }))
}

pub async fn find_reaction(pool: &PgPool, post_id: i32, user_id: i32) -> Option<String> {
    sqlx::query_scalar(
        "SELECT reaction_type FROM playground_reactions WHERE post_id = $1 AND user_id = $2",
    )
    .bind(post_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .unwrap_or(None)
}

pub async fn delete_reaction(pool: &PgPool, post_id: i32, user_id: i32) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM playground_reactions WHERE post_id = $1 AND user_id = $2")
        .bind(post_id)
        .bind(user_id)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn upsert_reaction(
    pool: &PgPool,
    post_id: i32,
    user_id: i32,
    reaction_type: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO playground_reactions (post_id, user_id, reaction_type, created_at)
         VALUES ($1, $2, $3, NOW())
         ON CONFLICT (post_id, user_id) DO UPDATE
         SET reaction_type = EXCLUDED.reaction_type, created_at = NOW()",
    )
    .bind(post_id)
    .bind(user_id)
    .bind(reaction_type)
    .execute(pool)
    .await
    .map(|_| ())
}
