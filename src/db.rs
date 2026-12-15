use rusqlite::Connection;
use std::sync::{Arc, Mutex};

pub type DbPool = Arc<Mutex<Connection>>;

pub fn init_db(path: &str) -> Result<DbPool, rusqlite::Error> {
    if let Some(parent) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;

        CREATE TABLE IF NOT EXISTS webhook_bins (
            id TEXT PRIMARY KEY,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS webhook_requests (
            id TEXT PRIMARY KEY,
            bin_id TEXT NOT NULL,
            method TEXT NOT NULL,
            path TEXT NOT NULL,
            query TEXT NOT NULL,
            headers_json TEXT NOT NULL,
            body TEXT NOT NULL,
            remote_ip TEXT NOT NULL,
            created_at TEXT NOT NULL,
            FOREIGN KEY (bin_id) REFERENCES webhook_bins(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_webhook_requests_bin_created
            ON webhook_requests(bin_id, created_at DESC);

        CREATE TABLE IF NOT EXISTS short_links (
            code TEXT PRIMARY KEY,
            target_url TEXT NOT NULL,
            clicks INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            last_clicked_at TEXT
        );
        ",
    )?;
    Ok(Arc::new(Mutex::new(conn)))
}
