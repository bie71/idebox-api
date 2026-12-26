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

/// Wordle harian: daftar kata tepat 5 huruf bahasa Indonesia sehari-hari.
pub const WORDLE_WORDS: &[&str] = &[
    "absen", "angin", "badai", "bakso", "batuk", "berat", "besar", "besok",
    "bibir", "bunga", "cepat", "cuaca", "dapur", "darah", "detik", "dunia",
    "fajar", "garam", "gitar", "hujan", "hutan", "iklim", "ingat", "jeruk",
    "jujur", "kamar", "kapal", "kasur", "kecil", "kelas", "keras", "kerja",
    "kirim", "kulit", "kurma", "kursi", "lemon", "lihat", "malam", "mandi",
    "melon", "menit", "minum", "mobil", "mulai", "mulut", "paham", "pasar",
    "pasir", "perut", "petir", "pikir", "pintu", "pohon", "ramah", "rapat",
    "resep", "resto", "rumah", "sabun", "sakit", "sawah", "sedih", "sehat",
    "senja", "siang", "sikat", "sisir", "taksi", "takut", "tanah", "tanam",
    "tempe", "tidur", "turun", "udara",
];
