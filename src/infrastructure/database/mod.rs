use sqlx::{postgres::PgPoolOptions, PgPool};
use std::time::Duration;

pub type DbPool = PgPool;

pub async fn init_db(database_url: &str) -> Result<DbPool, sqlx::Error> {
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(10))
        .connect(database_url)
        .await?;

    run_migrations(&pool).await?;
    Ok(pool)
}

async fn run_migrations(pool: &PgPool) -> Result<(), sqlx::Error> {
    let statements = [
        "CREATE TABLE IF NOT EXISTS webhook_bins (
            id TEXT PRIMARY KEY,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE TABLE IF NOT EXISTS webhook_requests (
            id TEXT PRIMARY KEY,
            bin_id TEXT NOT NULL REFERENCES webhook_bins(id) ON DELETE CASCADE,
            method TEXT NOT NULL,
            path TEXT NOT NULL,
            query TEXT NOT NULL,
            headers_json TEXT NOT NULL,
            body TEXT NOT NULL,
            remote_ip TEXT NOT NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE INDEX IF NOT EXISTS idx_webhook_requests_bin_created
            ON webhook_requests(bin_id, created_at DESC)",
        "CREATE TABLE IF NOT EXISTS short_links (
            code TEXT PRIMARY KEY,
            target_url TEXT NOT NULL,
            clicks BIGINT NOT NULL DEFAULT 0,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            last_clicked_at TIMESTAMPTZ
        )",
        "CREATE TABLE IF NOT EXISTS contact_messages (
            id TEXT PRIMARY KEY,
            nama TEXT NOT NULL,
            email TEXT NOT NULL,
            telepon TEXT NOT NULL,
            pesan TEXT NOT NULL,
            remote_ip TEXT NOT NULL,
            user_agent TEXT NOT NULL,
            telegram_sent BOOLEAN NOT NULL DEFAULT FALSE,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE INDEX IF NOT EXISTS idx_contact_messages_created
            ON contact_messages(created_at DESC)",
        "CREATE TABLE IF NOT EXISTS burn_secrets (
            id TEXT PRIMARY KEY,
            ciphertext TEXT NOT NULL,
            iv TEXT NOT NULL,
            expires_at TIMESTAMPTZ NOT NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE INDEX IF NOT EXISTS idx_burn_secrets_expires
            ON burn_secrets(expires_at)",
        "CREATE TABLE IF NOT EXISTS admin_users (
            id SERIAL PRIMARY KEY,
            username TEXT UNIQUE NOT NULL,
            password_hash TEXT NOT NULL,
            role TEXT NOT NULL DEFAULT 'admin',
            permissions JSONB NOT NULL DEFAULT '{}'::jsonb,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "ALTER TABLE admin_users ADD COLUMN IF NOT EXISTS role TEXT NOT NULL DEFAULT 'admin'",
        "ALTER TABLE admin_users ADD COLUMN IF NOT EXISTS permissions JSONB NOT NULL DEFAULT '{}'::jsonb",
        "CREATE TABLE IF NOT EXISTS admin_sessions (
            token TEXT PRIMARY KEY,
            user_id INTEGER NOT NULL REFERENCES admin_users(id) ON DELETE CASCADE,
            expires_at TIMESTAMPTZ NOT NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE INDEX IF NOT EXISTS idx_admin_sessions_expires
            ON admin_sessions(expires_at)",
        "CREATE TABLE IF NOT EXISTS activity_logs (
            id BIGSERIAL PRIMARY KEY,
            event_type TEXT NOT NULL,
            actor TEXT NOT NULL,
            remote_ip TEXT NOT NULL,
            detail TEXT NOT NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE INDEX IF NOT EXISTS idx_activity_logs_created
            ON activity_logs(created_at DESC)",
        "CREATE TABLE IF NOT EXISTS site_config (
            key TEXT PRIMARY KEY,
            value_json JSONB NOT NULL,
            updated_by TEXT NOT NULL,
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE TABLE IF NOT EXISTS media_config (
            key TEXT PRIMARY KEY,
            value_cipher TEXT NOT NULL,
            updated_by TEXT NOT NULL,
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE TABLE IF NOT EXISTS docs_sections (
            id SERIAL PRIMARY KEY,
            slug TEXT UNIQUE NOT NULL,
            title TEXT NOT NULL,
            category TEXT NOT NULL DEFAULT 'Umum',
            badge TEXT NOT NULL DEFAULT 'DOC',
            summary TEXT NOT NULL DEFAULT '',
            content_md TEXT NOT NULL,
            sort_order INTEGER NOT NULL DEFAULT 0,
            published BOOLEAN NOT NULL DEFAULT TRUE,
            updated_by TEXT NOT NULL DEFAULT 'system',
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE INDEX IF NOT EXISTS idx_docs_sections_order
            ON docs_sections(sort_order ASC, id ASC)",
        "CREATE TABLE IF NOT EXISTS playground_users (
            id SERIAL PRIMARY KEY,
            google_sub TEXT UNIQUE NOT NULL,
            email TEXT UNIQUE NOT NULL,
            name TEXT NOT NULL,
            avatar_url TEXT NOT NULL DEFAULT '',
            avatar_file_id TEXT NOT NULL DEFAULT '',
            custom_name BOOLEAN NOT NULL DEFAULT FALSE,
            custom_avatar BOOLEAN NOT NULL DEFAULT FALSE,
            status TEXT NOT NULL DEFAULT 'active',
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            last_login_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "ALTER TABLE playground_users ADD COLUMN IF NOT EXISTS avatar_file_id TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE playground_users ADD COLUMN IF NOT EXISTS custom_name BOOLEAN NOT NULL DEFAULT FALSE",
        "ALTER TABLE playground_users ADD COLUMN IF NOT EXISTS custom_avatar BOOLEAN NOT NULL DEFAULT FALSE",
        "ALTER TABLE playground_users ADD COLUMN IF NOT EXISTS email_visibility TEXT NOT NULL DEFAULT 'private'",
        "ALTER TABLE playground_users ADD COLUMN IF NOT EXISTS password_hash TEXT NOT NULL DEFAULT ''",
        "CREATE TABLE IF NOT EXISTS playground_sessions (
            token TEXT PRIMARY KEY,
            user_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            expires_at TIMESTAMPTZ NOT NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE INDEX IF NOT EXISTS idx_playground_sessions_expires
            ON playground_sessions(expires_at)",
        "CREATE TABLE IF NOT EXISTS media_objects (
            seq BIGSERIAL PRIMARY KEY,
            id TEXT UNIQUE NOT NULL,
            name TEXT NOT NULL,
            object_key TEXT UNIQUE NOT NULL,
            mime_type TEXT NOT NULL,
            size_bytes BIGINT NOT NULL,
            is_public BOOLEAN NOT NULL DEFAULT TRUE,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE INDEX IF NOT EXISTS idx_media_objects_created
            ON media_objects(seq DESC)",
        "CREATE TABLE IF NOT EXISTS playground_media (
            id SERIAL PRIMARY KEY,
            drive_file_id TEXT UNIQUE NOT NULL,
            user_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            mime_type TEXT NOT NULL,
            size_bytes BIGINT NOT NULL,
            attached_post_id INTEGER,
            visibility TEXT NOT NULL DEFAULT 'public',
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "ALTER TABLE playground_media ADD COLUMN IF NOT EXISTS visibility TEXT NOT NULL DEFAULT 'public'",
        "CREATE INDEX IF NOT EXISTS idx_playground_media_user_created
            ON playground_media(user_id, created_at DESC)",
        "CREATE TABLE IF NOT EXISTS playground_posts (
            id SERIAL PRIMARY KEY,
            user_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            post_type TEXT NOT NULL,
            content_text TEXT NOT NULL DEFAULT '',
            style_preset TEXT NOT NULL DEFAULT '',
            text_style TEXT NOT NULL DEFAULT 'classic',
            text_align TEXT NOT NULL DEFAULT 'center',
            visibility TEXT NOT NULL DEFAULT 'public',
            media_file_id TEXT NOT NULL DEFAULT '',
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "ALTER TABLE playground_posts ADD COLUMN IF NOT EXISTS text_style TEXT NOT NULL DEFAULT 'classic'",
        "ALTER TABLE playground_posts ADD COLUMN IF NOT EXISTS text_align TEXT NOT NULL DEFAULT 'center'",
        "ALTER TABLE playground_posts ADD COLUMN IF NOT EXISTS visibility TEXT NOT NULL DEFAULT 'public'",
        "CREATE INDEX IF NOT EXISTS idx_playground_posts_created
            ON playground_posts(created_at DESC, id DESC)",
        "CREATE INDEX IF NOT EXISTS idx_playground_posts_user_created
            ON playground_posts(user_id, created_at DESC)",
        "CREATE INDEX IF NOT EXISTS idx_playground_posts_visibility_id
            ON playground_posts(visibility, id DESC)",
        "CREATE TABLE IF NOT EXISTS playground_friendships (
            id SERIAL PRIMARY KEY,
            requester_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            addressee_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            status TEXT NOT NULL DEFAULT 'pending',
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            CHECK (requester_id <> addressee_id)
        )",
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_playground_friendships_pair
            ON playground_friendships(LEAST(requester_id, addressee_id), GREATEST(requester_id, addressee_id))",
        "CREATE INDEX IF NOT EXISTS idx_playground_friendships_users
            ON playground_friendships(requester_id, addressee_id, status)",
        "CREATE TABLE IF NOT EXISTS playground_reactions (
            post_id INTEGER NOT NULL REFERENCES playground_posts(id) ON DELETE CASCADE,
            user_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            reaction_type TEXT NOT NULL DEFAULT 'like',
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            PRIMARY KEY (post_id, user_id)
        )",
        "CREATE TABLE IF NOT EXISTS playground_comments (
            id SERIAL PRIMARY KEY,
            post_id INTEGER NOT NULL REFERENCES playground_posts(id) ON DELETE CASCADE,
            user_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            content_text TEXT NOT NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            updated_at TIMESTAMPTZ
        )",
        "ALTER TABLE playground_comments ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ",
        "CREATE INDEX IF NOT EXISTS idx_playground_comments_post_created
            ON playground_comments(post_id, created_at ASC)",
        "CREATE TABLE IF NOT EXISTS playground_inbox_conversations (
            id BIGSERIAL PRIMARY KEY,
            user_low_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            user_high_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            last_message_id BIGINT NOT NULL DEFAULT 0,
            last_message_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            last_read_low_id BIGINT NOT NULL DEFAULT 0,
            last_read_high_id BIGINT NOT NULL DEFAULT 0,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            CHECK (user_low_id < user_high_id)
        )",
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_playground_inbox_conversations_pair
            ON playground_inbox_conversations(user_low_id, user_high_id)",
        "CREATE INDEX IF NOT EXISTS idx_playground_inbox_conversations_low_recent
            ON playground_inbox_conversations(user_low_id, last_message_at DESC, id DESC)",
        "CREATE INDEX IF NOT EXISTS idx_playground_inbox_conversations_high_recent
            ON playground_inbox_conversations(user_high_id, last_message_at DESC, id DESC)",
        "CREATE TABLE IF NOT EXISTS playground_inbox_messages (
            id BIGSERIAL PRIMARY KEY,
            conversation_id BIGINT NOT NULL REFERENCES playground_inbox_conversations(id) ON DELETE CASCADE,
            sender_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            message_type TEXT NOT NULL DEFAULT 'text',
            content_text TEXT NOT NULL DEFAULT '',
            media_file_id TEXT NOT NULL DEFAULT '',
            media_mime TEXT NOT NULL DEFAULT '',
            media_size BIGINT NOT NULL DEFAULT 0,
            viewed_at TIMESTAMPTZ,
            viewed_by INTEGER,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE INDEX IF NOT EXISTS idx_playground_inbox_messages_conv_id
            ON playground_inbox_messages(conversation_id, id DESC)",
        "CREATE INDEX IF NOT EXISTS idx_playground_inbox_messages_sender_created
            ON playground_inbox_messages(sender_id, created_at DESC)",
        "ALTER TABLE playground_inbox_messages
            ADD COLUMN IF NOT EXISTS edited_at TIMESTAMPTZ",
        "ALTER TABLE playground_inbox_messages
            ADD COLUMN IF NOT EXISTS deleted_at TIMESTAMPTZ",
        "CREATE TABLE IF NOT EXISTS arcade_scores (
            id BIGSERIAL PRIMARY KEY,
            user_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            game_id TEXT NOT NULL,
            score BIGINT NOT NULL,
            meta JSONB,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE INDEX IF NOT EXISTS idx_arcade_scores_game_score
            ON arcade_scores(game_id, score DESC, created_at ASC)",
        "CREATE INDEX IF NOT EXISTS idx_arcade_scores_user
            ON arcade_scores(user_id)",
        "CREATE TABLE IF NOT EXISTS arcade_progress (
            user_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            game_id TEXT NOT NULL,
            state JSONB NOT NULL DEFAULT '{}'::jsonb,
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            PRIMARY KEY (user_id, game_id)
        )",
        "CREATE TABLE IF NOT EXISTS playground_streaks (
            user_id INTEGER PRIMARY KEY REFERENCES playground_users(id) ON DELETE CASCADE,
            current_streak INTEGER NOT NULL DEFAULT 0,
            best_streak INTEGER NOT NULL DEFAULT 0,
            last_active_date DATE,
            total_days BIGINT NOT NULL DEFAULT 0,
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
        "CREATE TABLE IF NOT EXISTS playground_achievements (
            user_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            achievement_id TEXT NOT NULL,
            unlocked_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            PRIMARY KEY (user_id, achievement_id)
        )",
        "CREATE TABLE IF NOT EXISTS playground_wordle_days (
            day DATE PRIMARY KEY,
            answer TEXT NOT NULL
        )",
        "CREATE TABLE IF NOT EXISTS playground_wordle_guesses (
            user_id INTEGER NOT NULL REFERENCES playground_users(id) ON DELETE CASCADE,
            day DATE NOT NULL REFERENCES playground_wordle_days(day) ON DELETE CASCADE,
            guess_number INTEGER NOT NULL,
            guess TEXT NOT NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            PRIMARY KEY (user_id, day, guess_number)
        )",
        "CREATE INDEX IF NOT EXISTS idx_playground_wordle_guesses_day
            ON playground_wordle_guesses(day, guess_number)",
    ];

    for sql in statements {
        sqlx::query(sql).execute(pool).await?;
    }

    Ok(())
}
