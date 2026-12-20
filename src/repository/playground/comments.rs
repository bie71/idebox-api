use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

pub struct PostAccessRow {
    pub user_id: i32,
    pub visibility: String,
}

pub struct CommentListRow {
    pub id: Option<i32>,
    pub post_id: Option<i32>,
    pub user_id: Option<i32>,
    pub content_text: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    pub author_name: String,
    pub author_avatar_url: String,
    pub author_email: String,
    pub author_email_visibility: String,
}

pub struct InsertedCommentRow {
    pub id: i32,
    pub created_at: DateTime<Utc>,
}

pub struct CommentEditRow {
    pub user_id: i32,
    pub post_id: i32,
    pub created_at: Option<DateTime<Utc>>,
}

pub struct CommentPermissionRow {
    pub comment_owner_id: i32,
    pub post_owner_id: i32,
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

pub async fn list_comments(
    pool: &PgPool,
    post_id: i32,
    cursor: Option<i32>,
    limit: i64,
) -> Result<Vec<CommentListRow>, sqlx::Error> {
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
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| CommentListRow {
            id: r.try_get("id").ok(),
            post_id: r.try_get("post_id").ok(),
            user_id: r.try_get("user_id").ok(),
            content_text: r.try_get("content_text").ok(),
            created_at: r.try_get("created_at").ok(),
            updated_at: r.try_get("updated_at").ok().flatten(),
            author_name: r.try_get("author_name").unwrap_or_default(),
            author_avatar_url: r.try_get("author_avatar_url").unwrap_or_default(),
            author_email: r.try_get("author_email").unwrap_or_default(),
            author_email_visibility: r
                .try_get("author_email_visibility")
                .unwrap_or_else(|_| "private".to_string()),
        })
        .collect())
}

pub async fn is_duplicate_comment(
    pool: &PgPool,
    post_id: i32,
    user_id: i32,
    content_text: &str,
) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM playground_comments
            WHERE post_id = $1 AND user_id = $2
              AND content_text = $3
              AND created_at > NOW() - INTERVAL '2 minutes'
        )",
    )
    .bind(post_id)
    .bind(user_id)
    .bind(content_text)
    .fetch_one(pool)
    .await
    .unwrap_or(false)
}

pub async fn insert_comment(
    pool: &PgPool,
    post_id: i32,
    user_id: i32,
    content_text: &str,
) -> Result<InsertedCommentRow, sqlx::Error> {
    let row = sqlx::query(
        "INSERT INTO playground_comments (post_id, user_id, content_text)
         VALUES ($1, $2, $3)
         RETURNING id, created_at",
    )
    .bind(post_id)
    .bind(user_id)
    .bind(content_text)
    .fetch_one(pool)
    .await?;

    Ok(InsertedCommentRow {
        id: row.try_get("id").unwrap_or(0),
        created_at: row.try_get("created_at").unwrap_or_else(|_| Utc::now()),
    })
}

pub async fn find_comment_for_edit(
    pool: &PgPool,
    comment_id: i32,
) -> Result<Option<CommentEditRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT c.id, c.post_id, c.user_id, c.created_at, p.user_id AS post_owner_id
         FROM playground_comments c
         JOIN playground_posts p ON p.id = c.post_id
         WHERE c.id = $1",
    )
    .bind(comment_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|row| CommentEditRow {
        user_id: row.try_get("user_id").unwrap_or(0),
        post_id: row.try_get("post_id").unwrap_or(0),
        created_at: row.try_get("created_at").ok(),
    }))
}

pub async fn update_comment_content(
    pool: &PgPool,
    comment_id: i32,
    content_text: &str,
    updated_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE playground_comments
         SET content_text = $1, updated_at = $2
         WHERE id = $3",
    )
    .bind(content_text)
    .bind(updated_at)
    .bind(comment_id)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn find_comment_permissions(
    pool: &PgPool,
    comment_id: i32,
) -> Result<Option<CommentPermissionRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT c.user_id AS comment_owner_id, p.user_id AS post_owner_id
         FROM playground_comments c
         JOIN playground_posts p ON p.id = c.post_id
         WHERE c.id = $1",
    )
    .bind(comment_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| CommentPermissionRow {
        comment_owner_id: r.try_get("comment_owner_id").unwrap_or(0),
        post_owner_id: r.try_get("post_owner_id").unwrap_or(0),
    }))
}

pub async fn delete_comment_row(pool: &PgPool, comment_id: i32) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM playground_comments WHERE id = $1")
        .bind(comment_id)
        .execute(pool)
        .await
        .map(|_| ())
}
