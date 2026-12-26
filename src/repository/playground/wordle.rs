use chrono::NaiveDate;
use sqlx::{PgPool, Row};

pub struct WordleGuessRow {
    pub guess: String,
}

pub async fn get_day_answer(pool: &PgPool, day: NaiveDate) -> Option<String> {
    let row = sqlx::query("SELECT answer FROM playground_wordle_days WHERE day = $1")
        .bind(day)
        .fetch_optional(pool)
        .await
        .ok()??;
    row.try_get("answer").ok()
}

pub async fn upsert_day_answer(pool: &PgPool, day: NaiveDate, answer: &str) {
    let _ = sqlx::query(
        "INSERT INTO playground_wordle_days (day, answer) VALUES ($1, $2)
         ON CONFLICT (day) DO NOTHING",
    )
    .bind(day)
    .bind(answer)
    .execute(pool)
    .await;
}

pub async fn list_guesses(pool: &PgPool, user_id: i32, day: NaiveDate) -> Vec<WordleGuessRow> {
    sqlx::query(
        "SELECT guess FROM playground_wordle_guesses
         WHERE user_id = $1 AND day = $2 ORDER BY guess_number ASC",
    )
    .bind(user_id)
    .bind(day)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|row| WordleGuessRow {
        guess: row.try_get("guess").unwrap_or_default(),
    })
    .collect()
}

pub async fn next_guess_number(pool: &PgPool, user_id: i32, day: NaiveDate) -> i32 {
    sqlx::query_scalar::<_, i32>(
        "SELECT COALESCE(MAX(guess_number), 0) FROM playground_wordle_guesses
         WHERE user_id = $1 AND day = $2",
    )
    .bind(user_id)
    .bind(day)
    .fetch_one(pool)
    .await
    .unwrap_or(0)
        + 1
}

pub async fn insert_guess(
    pool: &PgPool,
    user_id: i32,
    day: NaiveDate,
    guess_number: i32,
    guess: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO playground_wordle_guesses (user_id, day, guess_number, guess)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(user_id)
    .bind(day)
    .bind(guess_number)
    .bind(guess)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn count_winners_today(pool: &PgPool, day: NaiveDate) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(DISTINCT user_id) FROM playground_wordle_guesses
         WHERE day = $1 AND guess = (SELECT answer FROM playground_wordle_days WHERE day = $1)",
    )
    .bind(day)
    .fetch_one(pool)
    .await
    .unwrap_or(0)
}
