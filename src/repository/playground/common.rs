use sqlx::PgPool;
use std::collections::HashSet;

pub async fn are_mutual_friends(pool: &PgPool, user_a: i32, user_b: i32) -> bool {
    if user_a == user_b {
        return true;
    }
    let (low, high) = if user_a < user_b {
        (user_a, user_b)
    } else {
        (user_b, user_a)
    };
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM playground_friendships
            WHERE status = 'accepted'
              AND LEAST(requester_id, addressee_id) = $1
              AND GREATEST(requester_id, addressee_id) = $2
        )",
    )
    .bind(low)
    .bind(high)
    .fetch_one(pool)
    .await
    .unwrap_or(false)
}

pub async fn load_accepted_friend_ids(pool: &PgPool, viewer_id: i32) -> HashSet<i32> {
    let rows = sqlx::query_scalar::<_, i32>(
        "SELECT CASE WHEN requester_id = $1 THEN addressee_id ELSE requester_id END
         FROM playground_friendships
         WHERE status = 'accepted' AND (requester_id = $1 OR addressee_id = $1)",
    )
    .bind(viewer_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    rows.into_iter().collect()
}

pub async fn find_active_playground_user_by_token(
    pool: &PgPool,
    token: &str,
) -> Option<crate::model::playground::common::PlaygroundUserInfo> {
    use chrono::{DateTime, Utc};
    use sqlx::Row;

    let row = sqlx::query(
        "SELECT u.id, u.email, u.email_visibility, u.name, u.avatar_url, u.status, u.created_at
         FROM playground_sessions s
         JOIN playground_users u ON u.id = s.user_id
         WHERE s.token = $1 AND s.expires_at > NOW()",
    )
    .bind(token)
    .fetch_optional(pool)
    .await
    .ok()??;

    let status: String = row.try_get("status").unwrap_or_default();
    if status != "active" {
        return None;
    }

    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    Some(crate::model::playground::common::PlaygroundUserInfo {
        id: row.try_get("id").unwrap_or(0),
        email: row.try_get("email").unwrap_or_default(),
        email_visibility: row
            .try_get("email_visibility")
            .unwrap_or_else(|_| "private".to_string()),
        name: row.try_get("name").unwrap_or_default(),
        avatar_url: row.try_get("avatar_url").unwrap_or_default(),
        status,
        created_at: created_at.to_rfc3339(),
    })
}
