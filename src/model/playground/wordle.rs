use serde::{Deserialize, Serialize};

pub const WORDLE_MAX_GUESSES: i32 = 6;
pub const WORDLE_WORD_LEN: usize = 5;

#[derive(Deserialize)]
pub struct WordleGuessRequest {
    pub guess: String,
}

#[derive(Serialize)]
pub struct WordleTile {
    pub letter: char,
    /// absent | present | correct
    pub state: String,
}

#[derive(Serialize)]
pub struct WordleGuessItem {
    pub guess: String,
    pub tiles: Vec<WordleTile>,
}

#[derive(Serialize)]
pub struct WordleStateResponse {
    pub ok: bool,
    pub day: String,
    pub word_len: usize,
    pub max_guesses: i32,
    pub guesses: Vec<WordleGuessItem>,
    pub won: bool,
    pub solved: bool,
    /// Only revealed when solved (or after all guesses are used).
    pub answer: Option<String>,
    pub winners_today: i64,
    pub share_text: Option<String>,
}

#[derive(Serialize)]
pub struct WordleGuessResponse {
    pub ok: bool,
    pub tiles: Vec<WordleTile>,
    pub guess_number: i32,
    pub won: bool,
    pub solved: bool,
    pub answer: Option<String>,
    pub winners_today: i64,
    pub share_text: Option<String>,
}
