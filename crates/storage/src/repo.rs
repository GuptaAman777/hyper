use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};

use hyper_core::{
    AppSettings, DownloadId, DownloadJob, DownloadOptions, DownloadProgress, DownloadStatus,
    HistoryEntry, HistoryStatus, PlaylistGroupMeta,
};

use crate::error::StorageError;
use crate::migrations::run_migrations;

const SETTINGS_KEY: &str = "app_settings";

/// Computes the platform-standard path for the SQLite database file.
pub fn default_db_path() -> PathBuf {
    if let Some(proj) = directories::ProjectDirs::from("com", "hyper", "Hyper") {
        proj.data_local_dir().join("hyper.db")
    } else {
        PathBuf::from("hyper.db")
    }
}

/// Thread-safe SQLite repository backed by bundled SQLite.
#[derive(Clone)]
pub struct Repository {
    conn: Arc<Mutex<Connection>>,
}

impl Repository {
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        run_migrations(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        run_migrations(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn load_settings(&self) -> Result<AppSettings, StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                params![SETTINGS_KEY],
                |row| row.get(0),
            )
            .optional()?;
        match raw {
            Some(json) => Ok(serde_json::from_str(&json).unwrap_or_default()),
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let json = serde_json::to_string(settings)?;
        conn.execute(
            "INSERT INTO settings (key, value_json) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            params![SETTINGS_KEY, json],
        )?;
        Ok(())
    }

    pub fn upsert_job(&self, job: &DownloadJob) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let options_json = serde_json::to_string(&job.options)?;
        let status_json = serde_json::to_string(&job.status)?;
        let output_path = job
            .output_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string());
        let (group_id, group_title, group_index, group_total) = match &job.group {
            Some(g) => (
                Some(g.id.as_str()),
                Some(g.title.as_str()),
                Some(g.item_index as i64),
                Some(g.item_count as i64),
            ),
            None => (None, None, None, None),
        };
        conn.execute(
            "INSERT INTO queue_jobs (
                id, url, title, uploader, thumbnail_url, duration_secs,
                options_json, status_json, progress_percent, downloaded_bytes,
                total_bytes, output_path, selected_format_label, estimated_bytes,
                group_id, group_title, group_index, group_total,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                uploader = excluded.uploader,
                thumbnail_url = excluded.thumbnail_url,
                duration_secs = excluded.duration_secs,
                options_json = excluded.options_json,
                status_json = excluded.status_json,
                progress_percent = excluded.progress_percent,
                downloaded_bytes = excluded.downloaded_bytes,
                total_bytes = excluded.total_bytes,
                output_path = excluded.output_path,
                selected_format_label = excluded.selected_format_label,
                estimated_bytes = excluded.estimated_bytes,
                group_id = excluded.group_id,
                group_title = excluded.group_title,
                group_index = excluded.group_index,
                group_total = excluded.group_total,
                updated_at = excluded.updated_at",
            params![
                job.id.as_str(),
                job.url,
                job.title,
                job.uploader,
                job.thumbnail_url,
                job.duration_secs,
                options_json,
                status_json,
                job.progress.percent as f64,
                job.progress.downloaded_bytes.map(|v| v as i64),
                job.progress.total_bytes.map(|v| v as i64),
                output_path,
                job.selected_format_label,
                job.estimated_bytes.map(|v| v as i64),
                group_id,
                group_title,
                group_index,
                group_total,
                job.created_at.to_rfc3339(),
                job.updated_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_job(&self, id: &DownloadId) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        conn.execute("DELETE FROM queue_jobs WHERE id = ?1", params![id.as_str()])?;
        Ok(())
    }

    /// Loads persisted queue jobs and deterministically recovers any interrupted active job to `Paused`.
    pub fn load_queue(&self) -> Result<Vec<DownloadJob>, StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT
                id, url, title, uploader, thumbnail_url, duration_secs,
                options_json, status_json, progress_percent, downloaded_bytes,
                total_bytes, output_path, selected_format_label, estimated_bytes,
                group_id, group_title, group_index, group_total,
                created_at, updated_at
             FROM queue_jobs
             ORDER BY created_at DESC",
        )?;

        let rows = stmt.query_map([], |row| {
            let id: String = row.get(0)?;
            let url: String = row.get(1)?;
            let title: String = row.get(2)?;
            let uploader: String = row.get(3)?;
            let thumbnail_url: Option<String> = row.get(4)?;
            let duration_secs: Option<f64> = row.get(5)?;
            let options_json: String = row.get(6)?;
            let status_json: String = row.get(7)?;
            let progress_percent: f64 = row.get(8)?;
            let downloaded_bytes: Option<i64> = row.get(9)?;
            let total_bytes: Option<i64> = row.get(10)?;
            let output_path: Option<String> = row.get(11)?;
            let selected_format_label: String = row.get(12)?;
            let estimated_bytes: Option<i64> = row.get(13)?;
            let group_id: Option<String> = row.get(14)?;
            let group_title: Option<String> = row.get(15)?;
            let group_index: Option<i64> = row.get(16)?;
            let group_total: Option<i64> = row.get(17)?;
            let created_at_raw: String = row.get(18)?;
            let updated_at_raw: String = row.get(19)?;

            Ok((
                id,
                url,
                title,
                uploader,
                thumbnail_url,
                duration_secs,
                options_json,
                status_json,
                progress_percent,
                downloaded_bytes,
                total_bytes,
                output_path,
                selected_format_label,
                estimated_bytes,
                group_id,
                group_title,
                group_index,
                group_total,
                created_at_raw,
                updated_at_raw,
            ))
        })?;

        let mut jobs = Vec::new();
        for row in rows {
            let (
                id,
                url,
                title,
                uploader,
                thumbnail_url,
                duration_secs,
                options_json,
                status_json,
                progress_percent,
                downloaded_bytes,
                total_bytes,
                output_path,
                selected_format_label,
                estimated_bytes,
                group_id,
                group_title,
                group_index,
                group_total,
                created_at_raw,
                updated_at_raw,
            ) = row?;

            let group = match (group_id, group_title) {
                (Some(gid), Some(gt)) => Some(PlaylistGroupMeta {
                    id: gid,
                    title: gt,
                    item_index: group_index.unwrap_or(1).max(1) as usize,
                    item_count: group_total.unwrap_or(1).max(1) as usize,
                }),
                _ => None,
            };

            let options: DownloadOptions =
                serde_json::from_str(&options_json).unwrap_or_default();
            let mut status: DownloadStatus =
                serde_json::from_str(&status_json).unwrap_or(DownloadStatus::Paused);
            // Active jobs interrupted by app exit become resumable Paused jobs on restart.
            if status.is_active() || status == DownloadStatus::Queued {
                status = DownloadStatus::Paused;
            }
            let created_at = DateTime::parse_from_rfc3339(&created_at_raw)
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now());
            let updated_at = DateTime::parse_from_rfc3339(&updated_at_raw)
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now());

            jobs.push(DownloadJob {
                id: DownloadId(id),
                url,
                title,
                uploader,
                thumbnail_url,
                duration_secs,
                options,
                status,
                progress: DownloadProgress {
                    percent: progress_percent.clamp(0.0, 100.0) as f32,
                    downloaded_bytes: downloaded_bytes.map(|v| v.max(0) as u64),
                    total_bytes: total_bytes.map(|v| v.max(0) as u64),
                    speed_bytes_per_sec: None,
                    eta_secs: None,
                    fragment_index: None,
                    fragment_count: None,
                },
                output_path: output_path.map(PathBuf::from),
                selected_format_label,
                estimated_bytes: estimated_bytes.map(|v| v.max(0) as u64),
                group,
                created_at,
                updated_at,
            });
        }
        Ok(jobs)
    }

    pub fn insert_history(&self, entry: &HistoryEntry) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let status_str = match entry.status {
            HistoryStatus::Completed => "completed",
            HistoryStatus::Failed => "failed",
        };
        let output_path = entry
            .output_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string());
        conn.execute(
            "INSERT INTO history (
                id, url, title, uploader, thumbnail_url, duration_secs,
                output_path, file_size_bytes, format_label, completed_at,
                status, error_message
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(id) DO UPDATE SET
                output_path = excluded.output_path,
                file_size_bytes = excluded.file_size_bytes,
                completed_at = excluded.completed_at,
                status = excluded.status,
                error_message = excluded.error_message",
            params![
                entry.id,
                entry.url,
                entry.title,
                entry.uploader,
                entry.thumbnail_url,
                entry.duration_secs,
                output_path,
                entry.file_size_bytes.map(|v| v as i64),
                entry.format_label,
                entry.completed_at.to_rfc3339(),
                status_str,
                entry.error_message,
            ],
        )?;
        Ok(())
    }

    pub fn load_history(&self, limit: usize) -> Result<Vec<HistoryEntry>, StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT
                id, url, title, uploader, thumbnail_url, duration_secs,
                output_path, file_size_bytes, format_label, completed_at,
                status, error_message
             FROM history
             ORDER BY completed_at DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            let id: String = row.get(0)?;
            let url: String = row.get(1)?;
            let title: String = row.get(2)?;
            let uploader: String = row.get(3)?;
            let thumbnail_url: Option<String> = row.get(4)?;
            let duration_secs: Option<f64> = row.get(5)?;
            let output_path: Option<String> = row.get(6)?;
            let file_size_bytes: Option<i64> = row.get(7)?;
            let format_label: String = row.get(8)?;
            let completed_at_raw: String = row.get(9)?;
            let status_str: String = row.get(10)?;
            let error_message: Option<String> = row.get(11)?;

            let completed_at = DateTime::parse_from_rfc3339(&completed_at_raw)
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now());
            let status = if status_str == "completed" {
                HistoryStatus::Completed
            } else {
                HistoryStatus::Failed
            };

            Ok(HistoryEntry {
                id,
                url,
                title,
                uploader,
                thumbnail_url,
                duration_secs,
                output_path: output_path.map(PathBuf::from),
                file_size_bytes: file_size_bytes.map(|v| v.max(0) as u64),
                format_label,
                completed_at,
                status,
                error_message,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn delete_history_entry(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        conn.execute("DELETE FROM history WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn clear_history(&self) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        conn.execute("DELETE FROM history", [])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper_core::{QualityPreset, ThemeMode};

    #[test]
    fn persists_settings_roundtrip() {
        let repo = Repository::open_in_memory().unwrap();
        let mut settings = AppSettings::default();
        settings.max_concurrent_downloads = 5;
        settings.default_preset = QualityPreset::Uhd4k;
        settings.theme_mode = ThemeMode::Light;
        repo.save_settings(&settings).unwrap();

        let loaded = repo.load_settings().unwrap();
        assert_eq!(loaded.max_concurrent_downloads, 5);
        assert_eq!(loaded.default_preset, QualityPreset::Uhd4k);
        assert_eq!(loaded.theme_mode, ThemeMode::Light);
    }

    #[test]
    fn recovers_interrupted_jobs_to_paused() {
        let repo = Repository::open_in_memory().unwrap();
        let job = DownloadJob {
            id: DownloadId("job-1".into()),
            url: "https://example.com/video".into(),
            title: "Test Video".into(),
            uploader: "Channel".into(),
            thumbnail_url: None,
            duration_secs: Some(120.0),
            options: DownloadOptions::default(),
            status: DownloadStatus::Downloading,
            progress: DownloadProgress {
                percent: 42.5,
                downloaded_bytes: Some(10_000_000),
                total_bytes: Some(25_000_000),
                ..Default::default()
            },
            output_path: None,
            selected_format_label: "1080p · VP9 + Opus · MKV".into(),
            estimated_bytes: Some(25_000_000),
            group: Some(PlaylistGroupMeta {
                id: "pl-1".into(),
                title: "Systems Lectures".into(),
                item_index: 1,
                item_count: 5,
            }),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        repo.upsert_job(&job).unwrap();

        let loaded = repo.load_queue().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].status, DownloadStatus::Paused);
        assert!((loaded[0].progress.percent - 42.5).abs() < 0.01);
        assert_eq!(loaded[0].group.as_ref().unwrap().title, "Systems Lectures");
        assert_eq!(loaded[0].group.as_ref().unwrap().item_count, 5);
    }

    #[test]
    fn manages_history_crud() {
        let repo = Repository::open_in_memory().unwrap();
        let entry = HistoryEntry {
            id: "h-1".into(),
            url: "https://example.com/v".into(),
            title: "Done Video".into(),
            uploader: "Creator".into(),
            thumbnail_url: None,
            duration_secs: Some(60.0),
            output_path: Some(PathBuf::from("C:/Downloads/done.mkv")),
            file_size_bytes: Some(12_000_000),
            format_label: "1080p".into(),
            completed_at: Utc::now(),
            status: HistoryStatus::Completed,
            error_message: None,
        };
        repo.insert_history(&entry).unwrap();
        assert_eq!(repo.load_history(50).unwrap().len(), 1);
        repo.delete_history_entry("h-1").unwrap();
        assert!(repo.load_history(50).unwrap().is_empty());
    }
}
