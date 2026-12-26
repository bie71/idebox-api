use serde::Serialize;

#[derive(Serialize)]
pub struct StreakResponse {
    pub ok: bool,
    pub current_streak: i32,
    pub best_streak: i32,
    pub total_days: i64,
    pub achievements: Vec<AchievementItem>,
}

#[derive(Serialize)]
pub struct AchievementItem {
    pub id: String,
    pub label: String,
    pub description: String,
    pub emoji: String,
    pub unlocked_at: String,
}

/// Internal: full achievement catalog (id -> metadata).
pub struct AchievementDef {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub emoji: &'static str,
}

pub const ACHIEVEMENTS: &[AchievementDef] = &[
    AchievementDef {
        id: "first_post",
        label: "Suara Pertama",
        description: "Membuat postingan pertama di Playground.",
        emoji: "📝",
    },
    AchievementDef {
        id: "first_comment",
        label: "Pembicara",
        description: "Berkomentar untuk pertama kali.",
        emoji: "💬",
    },
    AchievementDef {
        id: "first_reaction",
        label: "Dukungan Pertama",
        description: "Memberi reaction pertama.",
        emoji: "❤️",
    },
    AchievementDef {
        id: "first_friend",
        label: "Teman Pertama",
        description: "Menjalin pertemanan mutual pertama.",
        emoji: "👥",
    },
    AchievementDef {
        id: "first_chat",
        label: "Pesan Pertama",
        description: "Mengirim pesan di Inbox.",
        emoji: "✉️",
    },
    AchievementDef {
        id: "streak_3",
        label: "Konsisten 3 Hari",
        description: "Login & aktif 3 hari berturut-turut.",
        emoji: "🔥",
    },
    AchievementDef {
        id: "streak_7",
        label: "Setia Seminggu",
        description: "Aktif 7 hari berturut-turut.",
        emoji: "🏆",
    },
    AchievementDef {
        id: "streak_30",
        label: "Legenda 30 Hari",
        description: "Aktif 30 hari berturut-turut.",
        emoji: "👑",
    },
    AchievementDef {
        id: "wordle_win",
        label: "Kata Terpecahkan",
        description: "Menyelesaikan Wordle harian.",
        emoji: "🟩",
    },
    AchievementDef {
        id: "wordle_hard_win",
        label: "Master Kata",
        description: "Menang Wordle dalam 3 tebakan atau kurang.",
        emoji: "🧠",
    },
    AchievementDef {
        id: "arcade_record",
        label: "Pemecah Rekor",
        description: "Mencatat skor di leaderboard arcade.",
        emoji: "🎮",
    },
];
