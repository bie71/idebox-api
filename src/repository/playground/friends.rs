use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

pub struct FriendshipListRow {
    pub id: i32,
    pub requester_id: i32,
    pub status: String,
    pub updated_at: DateTime<Utc>,
    pub peer_id: i32,
    pub name: String,
    pub avatar_url: String,
}

pub struct DiscoverUserRow {
    pub id: i32,
    pub name: String,
    pub avatar_url: String,
    pub last_login_at: DateTime<Utc>,
    pub rel_status: Option<String>,
    pub requester_id: Option<i32>,
}

pub struct ExistingFriendshipRow {
    pub id: i32,
    pub requester_id: i32,
    pub status: String,
}

pub async fn list_friendships(
    pool: &PgPool,
    user_id: i32,
    cursor_ts: Option<i64>,
    cursor_id: Option<i32>,
    limit: i64,
) -> Result<Vec<FriendshipListRow>, sqlx::Error> {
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
    .bind(user_id)
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| FriendshipListRow {
            id: r.try_get("id").unwrap_or(0),
            requester_id: r.try_get("requester_id").unwrap_or(0),
            status: r.try_get("status").unwrap_or_default(),
            updated_at: r.try_get("updated_at").unwrap_or_else(|_| Utc::now()),
            peer_id: r.try_get("peer_id").unwrap_or(0),
            name: r.try_get("peer_name").unwrap_or_default(),
            avatar_url: r.try_get("peer_avatar_url").unwrap_or_default(),
        })
        .collect())
}

pub async fn list_discover_users(
    pool: &PgPool,
    user_id: i32,
    q_pattern: Option<&str>,
    cursor_ts: Option<i64>,
    cursor_id: Option<i32>,
    limit: i64,
) -> Result<Vec<DiscoverUserRow>, sqlx::Error> {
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
    .bind(user_id)
    .bind(q_pattern)
    .bind(cursor_ts)
    .bind(cursor_id)
    .bind(limit + 1)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| DiscoverUserRow {
            id: r.try_get("id").unwrap_or(0),
            name: r.try_get("name").unwrap_or_default(),
            avatar_url: r.try_get("avatar_url").unwrap_or_default(),
            last_login_at: r.try_get("last_login_at").unwrap_or_else(|_| Utc::now()),
            rel_status: r.try_get("rel_status").ok().flatten(),
            requester_id: r.try_get("requester_id").ok().flatten(),
        })
        .collect())
}

pub async fn target_is_active(pool: &PgPool, target_id: i32) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM playground_users WHERE id = $1 AND status = 'active')",
    )
    .bind(target_id)
    .fetch_one(pool)
    .await
    .unwrap_or(false)
}

pub async fn find_existing_friendship(
    pool: &PgPool,
    low: i32,
    high: i32,
) -> Result<Option<ExistingFriendshipRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, requester_id, status
         FROM playground_friendships
         WHERE LEAST(requester_id, addressee_id) = $1
           AND GREATEST(requester_id, addressee_id) = $2",
    )
    .bind(low)
    .bind(high)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| ExistingFriendshipRow {
        id: r.try_get("id").unwrap_or(0),
        requester_id: r.try_get("requester_id").unwrap_or(0),
        status: r.try_get("status").unwrap_or_default(),
    }))
}

pub async fn accept_friendship_by_id(pool: &PgPool, friendship_id: i32) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE playground_friendships SET status = 'accepted', updated_at = NOW() WHERE id = $1",
    )
    .bind(friendship_id)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn insert_friend_request(
    pool: &PgPool,
    requester_id: i32,
    addressee_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO playground_friendships (requester_id, addressee_id, status)
         VALUES ($1, $2, 'pending')",
    )
    .bind(requester_id)
    .bind(addressee_id)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn accept_friend_request(
    pool: &PgPool,
    requester_id: i32,
    addressee_id: i32,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE playground_friendships
         SET status = 'accepted', updated_at = NOW()
         WHERE requester_id = $1 AND addressee_id = $2 AND status = 'pending'",
    )
    .bind(requester_id)
    .bind(addressee_id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

pub async fn delete_friendship(
    pool: &PgPool,
    user_id: i32,
    other_user_id: i32,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "DELETE FROM playground_friendships
         WHERE (requester_id = $1 AND addressee_id = $2)
            OR (requester_id = $2 AND addressee_id = $1)",
    )
    .bind(user_id)
    .bind(other_user_id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}
