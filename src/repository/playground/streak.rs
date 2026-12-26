use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

pub struct StreakRow {
    pub current_streak: i32,
    pub best_streak: i32,
    pub total_days: i64,
}

pub async fn get_streak(pool: &PgPool, user_id: i32) -> Option<StreakRow> {
    let row = sqlx::query(
        "SELECT current_streak, best_streak, total_days
         FROM playground_streaks WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .ok()??;

    Some(StreakRow {
        current_streak: row.try_get("current_streak").unwrap_or(0),
        best_streak: row.try_get("best_streak").unwrap_or(0),
        total_days: row.try_get("total_days").unwrap_or(0),
    })
}

/// Returns (current_streak, best_streak, is_new_day, streak_increased).
pub async fn touch_streak(
    pool: &PgPool,
    user_id: i32,
    today: chrono::NaiveDate,
) -> Result<(i32, i32, bool, bool), sqlx::Error> {
    let row = sqlx::query(
        "INSERT INTO playground_streaks (user_id, current_streak, best_streak, last_active_date, total_days)
         VALUES ($1, 1, 1, $2, 1)
         ON CONFLICT (user_id) DO UPDATE SET
            current_streak = CASE
                WHEN playground_streaks.last_active_date = $2 THEN playground_streaks.current_streak
                WHEN playground_streaks.last_active_date = $2 - INTERVAL '1 day'
                    THEN playground_streaks.current_streak + 1
                ELSE 1
            END,
            best_streak = GREATEST(
                playground_streaks.best_streak,
                CASE
                    WHEN playground_streaks.last_active_date = $2 THEN playground_streaks.current_streak
                    WHEN playground_streaks.last_active_date = $2 - INTERVAL '1 day'
                        THEN playground_streaks.current_streak + 1
                    ELSE 1
                END
            ),
            total_days = CASE
                WHEN playground_streaks.last_active_date = $2 THEN playground_streaks.total_days
                ELSE playground_streaks.total_days + 1
            END,
            last_active_date = $2
         RETURNING current_streak, best_streak,
                   (playground_streaks.last_active_date = $2) AS touched_today",
    )
    .bind(user_id)
    .bind(today)
    .fetch_one(pool)
    .await?;

    let current: i32 = row.try_get("current_streak").unwrap_or(1);
    let best: i32 = row.try_get("best_streak").unwrap_or(1);
    let touched_today: bool = row.try_get("touched_today").unwrap_or(true);
    // streak_increased: touched today AND current == best means we just set a new best or extended
    let increased = touched_today && current > 0;
    Ok((current, best, touched_today, increased))
}

pub struct AchievementRow {
    pub achievement_id: String,
    pub unlocked_at: DateTime<Utc>,
}

impl<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> for AchievementRow {
    fn from_row(row: &'r sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            achievement_id: row.try_get("achievement_id")?,
            unlocked_at: row.try_get("unlocked_at")?,
        })
    }
}

pub async fn list_achievements(pool: &PgPool, user_id: i32) -> Vec<AchievementRow> {
    sqlx::query_as::<_, AchievementRow>(
        "SELECT achievement_id, unlocked_at FROM playground_achievements
         WHERE user_id = $1 ORDER BY unlocked_at ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
}

pub async fn unlock_achievement(pool: &PgPool, user_id: i32, achievement_id: &str) -> bool {
    sqlx::query(
        "INSERT INTO playground_achievements (user_id, achievement_id)
         VALUES ($1, $2)
         ON CONFLICT (user_id, achievement_id) DO NOTHING",
    )
    .bind(user_id)
    .bind(achievement_id)
    .execute(pool)
    .await
    .map(|r| r.rows_affected() > 0)
    .unwrap_or(false)
}
