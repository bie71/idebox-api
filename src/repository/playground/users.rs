use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

pub struct UserProfileRow {
    pub id: Option<i32>,
    pub name: String,
    pub avatar_url: String,
    pub email: String,
    pub email_visibility: String,
    pub created_at: Option<DateTime<Utc>>,
}

pub struct RelationRow {
    pub status: String,
    pub requester_id: i32,
    pub addressee_id: i32,
}

pub struct UpdatedUserRow {
    pub id: Option<i32>,
    pub email: Option<String>,
    pub email_visibility: Option<String>,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub status: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
}

fn map_updated_row(row: &sqlx::postgres::PgRow) -> UpdatedUserRow {
    UpdatedUserRow {
        id: row.try_get("id").ok(),
        email: row.try_get("email").ok(),
        email_visibility: row.try_get("email_visibility").ok(),
        name: row.try_get("name").ok(),
        avatar_url: row.try_get("avatar_url").ok(),
        status: row.try_get("status").ok(),
        created_at: row.try_get("created_at").ok(),
    }
}

pub async fn find_active_user_profile(
    pool: &PgPool,
    user_id: i32,
) -> Result<Option<UserProfileRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, name, avatar_url, email, email_visibility, created_at
         FROM playground_users
         WHERE id = $1 AND status = 'active'",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|row| UserProfileRow {
        id: row.try_get("id").ok(),
        name: row.try_get("name").unwrap_or_default(),
        avatar_url: row.try_get("avatar_url").unwrap_or_default(),
        email: row.try_get("email").unwrap_or_default(),
        email_visibility: row
            .try_get("email_visibility")
            .unwrap_or_else(|_| "private".to_string()),
        created_at: row.try_get("created_at").ok(),
    }))
}

pub async fn find_relationship(
    pool: &PgPool,
    low: i32,
    high: i32,
) -> Result<Option<RelationRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT status, requester_id, addressee_id
         FROM playground_friendships
         WHERE LEAST(requester_id, addressee_id) = $1
           AND GREATEST(requester_id, addressee_id) = $2
         LIMIT 1",
    )
    .bind(low)
    .bind(high)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| RelationRow {
        status: r.try_get("status").unwrap_or_default(),
        requester_id: r.try_get("requester_id").unwrap_or(0),
        addressee_id: r.try_get("addressee_id").unwrap_or(0),
    }))
}

pub async fn count_friends(pool: &PgPool, user_id: i32) -> Result<i64, sqlx::Error> {
    let row = sqlx::query(
        "SELECT COUNT(*) AS friends_count
         FROM playground_friendships
         WHERE status = 'accepted' AND (requester_id = $1 OR addressee_id = $1)",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(row.try_get("friends_count").unwrap_or(0))
}

pub async fn count_visible_posts(
    pool: &PgPool,
    user_id: i32,
    viewer_id: Option<i32>,
) -> Result<i64, sqlx::Error> {
    let row = sqlx::query(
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
    .bind(user_id)
    .bind(viewer_id)
    .fetch_one(pool)
    .await?;
    Ok(row.try_get("posts_count").unwrap_or(0))
}

pub async fn update_name(
    pool: &PgPool,
    name: &str,
    user_id: i32,
) -> Result<Option<UpdatedUserRow>, sqlx::Error> {
    let row = sqlx::query(
        "UPDATE playground_users
         SET name = $1, custom_name = TRUE
         WHERE id = $2 AND status = 'active'
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(name)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.as_ref().map(map_updated_row))
}

pub async fn update_email_visibility(
    pool: &PgPool,
    email_visibility: &str,
    user_id: i32,
) -> Result<Option<UpdatedUserRow>, sqlx::Error> {
    let row = sqlx::query(
        "UPDATE playground_users
         SET email_visibility = $1
         WHERE id = $2 AND status = 'active'
         RETURNING id, email, email_visibility, name, avatar_url, status, created_at",
    )
    .bind(email_visibility)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.as_ref().map(map_updated_row))
}

pub async fn select_media_file_ids(pool: &PgPool, user_id: i32) -> Vec<String> {
    sqlx::query_scalar("SELECT drive_file_id FROM playground_media WHERE user_id = $1")
        .bind(user_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
}

pub async fn select_inbox_media_ids(pool: &PgPool, user_id: i32) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT DISTINCT media_file_id
         FROM playground_inbox_messages
         WHERE media_file_id <> ''
           AND (
             sender_id = $1
             OR conversation_id IN (
               SELECT id FROM playground_inbox_conversations
               WHERE user_low_id = $1 OR user_high_id = $1
             )
           )",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
}

pub async fn select_avatar_file_id(pool: &PgPool, user_id: i32) -> String {
    sqlx::query_scalar("SELECT avatar_file_id FROM playground_users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

pub async fn delete_active_user(pool: &PgPool, user_id: i32) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM playground_users WHERE id = $1 AND status = 'active'")
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}
