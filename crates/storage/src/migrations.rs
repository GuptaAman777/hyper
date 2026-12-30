use rusqlite::Connection;

use crate::error::StorageError;

const CURRENT_SCHEMA_VERSION: i64 = 2;

/// Applies idempotent SQLite pragmas and versioned schema migrations.
pub fn run_migrations(conn: &Connection) -> Result<(), StorageError> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;

    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version < 1 {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value_json TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS queue_jobs (
                id TEXT PRIMARY KEY,
                url TEXT NOT NULL,
                title TEXT NOT NULL,
                uploader TEXT NOT NULL,
                thumbnail_url TEXT,
                duration_secs REAL,
                options_json TEXT NOT NULL,
                status_json TEXT NOT NULL,
                progress_percent REAL NOT NULL DEFAULT 0.0,
                downloaded_bytes INTEGER,
                total_bytes INTEGER,
                output_path TEXT,
                selected_format_label TEXT NOT NULL,
                estimated_bytes INTEGER,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_queue_created_at
                ON queue_jobs (created_at DESC);

            CREATE TABLE IF NOT EXISTS history (
                id TEXT PRIMARY KEY,
                url TEXT NOT NULL,
                title TEXT NOT NULL,
                uploader TEXT NOT NULL,
                thumbnail_url TEXT,
                duration_secs REAL,
                output_path TEXT,
                file_size_bytes INTEGER,
                format_label TEXT NOT NULL,
                completed_at TEXT NOT NULL,
                status TEXT NOT NULL,
                error_message TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_history_completed_at
                ON history (completed_at DESC);
            ",
        )?;
    }

    if version < 2 {
        // Ignore errors only if columns were already added manually.
        let _ = conn.execute("ALTER TABLE queue_jobs ADD COLUMN group_id TEXT", []);
        let _ = conn.execute("ALTER TABLE queue_jobs ADD COLUMN group_title TEXT", []);
        let _ = conn.execute("ALTER TABLE queue_jobs ADD COLUMN group_index INTEGER", []);
        let _ = conn.execute("ALTER TABLE queue_jobs ADD COLUMN group_total INTEGER", []);
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_queue_group_id ON queue_jobs (group_id)",
            [],
        )?;
    }

    if version < CURRENT_SCHEMA_VERSION {
        conn.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
    }

    Ok(())
}
