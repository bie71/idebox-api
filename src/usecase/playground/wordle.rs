use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use chrono::{Datelike, NaiveDate};
use std::collections::HashMap;

use crate::{
    constant::playground::WORDLE_WORDS,
    model::{
        error::{action_err, ActionError},
        playground::wordle::{
            WordleGuessItem, WordleGuessRequest, WordleGuessResponse, WordleStateResponse,
            WordleTile, WORDLE_MAX_GUESSES, WORDLE_WORD_LEN,
        },
    },
    repository::playground::wordle as wordle_repo,
    usecase::playground::{common::verify_playground_user, streak},
    AppState,
};

type ActionErr = (StatusCode, Json<ActionError>);

/// Deterministic answer per calendar day: seeded by days-since-epoch so every
/// visitor sees the same word without a cron job.
fn day_index(day: NaiveDate) -> i64 {
    day.num_days_from_ce() as i64
}

pub async fn ensure_day(state: &AppState, day: NaiveDate) -> String {
    if let Some(existing) = wordle_repo::get_day_answer(&state.db, day).await {
        return existing;
    }
    let words = WORDLE_WORDS;
    let idx = (day_index(day).rem_euclid(words.len() as i64)) as usize;
    let answer = words[idx];
    wordle_repo::upsert_day_answer(&state.db, day, answer).await;
    answer.to_string()
}

fn score_guess(guess: &str, answer: &str) -> Vec<WordleTile> {
    let g: Vec<char> = guess.chars().collect();
    let a: Vec<char> = answer.chars().collect();
    let mut remaining: HashMap<char, i32> = HashMap::new();
    for &c in &a {
        *remaining.entry(c).or_insert(0) += 1;
    }

    let mut tiles = Vec::with_capacity(g.len());
    for (i, &c) in g.iter().enumerate() {
        if i < a.len() && a[i] == c {
            tiles.push(WordleTile {
                letter: c,
                state: "correct".to_string(),
            });
            remaining.entry(c).and_modify(|n| *n -= 1);
        } else {
            tiles.push(WordleTile {
                letter: c,
                state: "absent".to_string(),
            });
        }
    }
    for tile in tiles.iter_mut() {
        if tile.state == "absent" {
            if remaining.get(&tile.letter).copied().unwrap_or(0) > 0 {
                tile.state = "present".to_string();
                remaining.entry(tile.letter).and_modify(|n| *n -= 1);
            }
        }
    }
    tiles
}

fn share_grid(tiles: &[WordleTile]) -> String {
    tiles
        .iter()
        .map(|t| match t.state.as_str() {
            "correct" => "🟩",
            "present" => "🟨",
            _ => "⬛",
        })
        .collect()
}

fn is_won(tiles: &[WordleTile]) -> bool {
    tiles.iter().all(|t| t.state == "correct")
}

fn validate_guess(raw: &str) -> Result<String, ActionErr> {
    let guess: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect();
    if guess.chars().count() != WORDLE_WORD_LEN {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            format!("Tebakan harus {WORDLE_WORD_LEN} huruf."),
        ));
    }
    Ok(guess)
}

pub async fn get_state(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Json<WordleStateResponse>, ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let day = streak::today_utc();
    let answer = ensure_day(state, day).await;
    let rows = wordle_repo::list_guesses(&state.db, user.id, day).await;
    let winners = wordle_repo::count_winners_today(&state.db, day).await;

    let mut items = Vec::new();
    let mut won = false;
    let mut solved = false;
    let mut share_text: Option<String> = None;
    for (idx, row) in rows.iter().enumerate() {
        let tiles = score_guess(&row.guess, &answer);
        if is_won(&tiles) {
            won = true;
            solved = true;
            let grid: Vec<String> = rows[..=idx]
                .iter()
                .map(|r| share_grid(&score_guess(&r.guess, &answer)))
                .collect();
            share_text = Some(format!(
                "Idebox Wordle {day} — {} / {}\n{}",
                idx + 1,
                WORDLE_MAX_GUESSES,
                grid.join("\n")
            ));
        }
        items.push(WordleGuessItem {
            guess: row.guess.clone(),
            tiles,
        });
    }

    let answer_out = if solved || items.len() >= WORDLE_MAX_GUESSES as usize {
        Some(answer.clone())
    } else {
        None
    };

    Ok(Json(WordleStateResponse {
        ok: true,
        day: day.to_string(),
        word_len: WORDLE_WORD_LEN,
        max_guesses: WORDLE_MAX_GUESSES,
        guesses: items,
        won,
        solved,
        answer: answer_out,
        winners_today: winners,
        share_text,
    }))
}

pub async fn submit_guess(
    state: &AppState,
    headers: &HeaderMap,
    payload: WordleGuessRequest,
) -> Result<Json<WordleGuessResponse>, ActionErr> {
    let Some(user) = verify_playground_user(state, headers).await else {
        return Err(action_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    if let Err(msg) = crate::infrastructure::rate_limit::allow_with_cooldown(
        &state.playground_rate_limiter,
        &format!("wordle:user:{}", user.id),
        std::time::Duration::from_secs(3600),
        40,
        Some(std::time::Duration::from_millis(600)),
    )
    .await
    {
        return Err(action_err(StatusCode::TOO_MANY_REQUESTS, msg));
    }

    let guess = validate_guess(&payload.guess)?;
    let day = streak::today_utc();
    let answer = ensure_day(state, day).await;

    let existing = wordle_repo::list_guesses(&state.db, user.id, day).await;
    let already_solved = existing
        .iter()
        .any(|r| is_won(&score_guess(&r.guess, &answer)));

    if already_solved {
        return Err(action_err(
            StatusCode::CONFLICT,
            "Kata hari ini sudah kamu pecahkan. Kembali besok!",
        ));
    }
    if existing.len() >= WORDLE_MAX_GUESSES as usize {
        return Err(action_err(
            StatusCode::CONFLICT,
            "Kesempatan tebak hari ini sudah habis.",
        ));
    }

    // Invalid word: reject without consuming a guess.
    if !WORDLE_WORDS.contains(&guess.as_str()) {
        return Err(action_err(
            StatusCode::BAD_REQUEST,
            "Kata tidak ada dalam kamus Idebox.",
        ));
    }

    let guess_number = wordle_repo::next_guess_number(&state.db, user.id, day).await;
    wordle_repo::insert_guess(&state.db, user.id, day, guess_number, &guess)
        .await
        .map_err(|e| {
            tracing::error!("insert wordle guess failed: {e}");
            action_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menyimpan tebakan.")
        })?;

    let tiles = score_guess(&guess, &answer);
    let won = is_won(&tiles);
    let winners = wordle_repo::count_winners_today(&state.db, day).await;

    let mut share_text: Option<String> = None;
    if won {
        streak::unlock(state, user.id, "wordle_win").await;
        if guess_number <= 3 {
            streak::unlock(state, user.id, "wordle_hard_win").await;
        }
        let grid: Vec<String> = {
            let mut rows: Vec<String> = existing
                .iter()
                .map(|r| share_grid(&score_guess(&r.guess, &answer)))
                .collect();
            rows.push(share_grid(&tiles));
            rows
        };
        share_text = Some(format!(
            "Idebox Wordle {day} — {} / {}\n{}",
            guess_number, WORDLE_MAX_GUESSES,
            grid.join("\n")
        ));
    }

    Ok(Json(WordleGuessResponse {
        ok: true,
        tiles,
        guess_number,
        won,
        solved: won,
        answer: if won { Some(answer) } else { None },
        winners_today: winners,
        share_text,
    }))
}

