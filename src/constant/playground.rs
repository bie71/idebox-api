pub const SESSION_TTL_DAYS: i64 = 14;
pub const MAX_TEXT_CHARS: usize = 2000;
pub const MAX_STYLED_TEXT_CHARS: usize = 220;
pub const MAX_COMMENT_CHARS: usize = 500;

pub const ALLOWED_STYLE_PRESETS: &[&str] = &[
    "ocean",
    "sunset",
    "emerald",
    "violet",
    "midnight",
    "coral",
];

pub const ALLOWED_TEXT_STYLES: &[&str] = &["classic", "serif", "mono", "script", "neon"];
pub const ALLOWED_TEXT_ALIGNS: &[&str] = &["center", "left"];
pub const ALLOWED_VISIBILITIES: &[&str] = &["public", "friends", "private"];
pub const ALLOWED_REACTIONS: &[&str] = &["like", "love", "haha", "wow", "fire"];
