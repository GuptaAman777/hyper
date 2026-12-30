use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::error::FailureKind;
use crate::media::{MediaProbe, PlaylistEntry};
use crate::quality::DownloadOptions;
use crate::settings::AppSettings;
use crate::state::{DownloadId, DownloadProgress, DownloadStatus, PlaylistGroupMeta};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolInfo {
    pub name: String,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EngineStatus {
    pub ytdlp: Option<ToolInfo>,
    pub ffmpeg: Option<ToolInfo>,
}

impl EngineStatus {
    pub fn ready(&self) -> bool {
        self.ytdlp.as_ref().is_some_and(|t| t.available)
    }

    pub fn ffmpeg_ready(&self) -> bool {
        self.ffmpeg.as_ref().is_some_and(|t| t.available)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryStatus {
    Completed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub url: String,
    pub title: String,
    pub uploader: String,
    pub thumbnail_url: Option<String>,
    pub duration_secs: Option<f64>,
    pub output_path: Option<PathBuf>,
    pub file_size_bytes: Option<u64>,
    pub format_label: String,
    pub completed_at: DateTime<Utc>,
    pub status: HistoryStatus,
    pub error_message: Option<String>,
}

/// Commands sent from the UI thread to the background Tokio engine over a bounded mpsc channel.
#[derive(Debug, Clone)]
pub enum UiCommand {
    ProbeUrl {
        url: String,
    },
    EnqueueDownload {
        url: String,
        title: String,
        uploader: String,
        thumbnail_url: Option<String>,
        duration_secs: Option<f64>,
        options: DownloadOptions,
        format_label: String,
        estimated_bytes: Option<u64>,
    },
    EnqueuePlaylist {
        group_title: String,
        uploader: String,
        thumbnail_url: Option<String>,
        entries: Vec<PlaylistEntry>,
        options: DownloadOptions,
        format_label: String,
    },
    PauseDownload {
        id: DownloadId,
    },
    ResumeDownload {
        id: DownloadId,
    },
    CancelDownload {
        id: DownloadId,
    },
    RetryDownload {
        id: DownloadId,
    },
    RemoveDownload {
        id: DownloadId,
    },
    PauseGroup {
        group_id: String,
    },
    ResumeGroup {
        group_id: String,
    },
    CancelGroup {
        group_id: String,
    },
    RemoveGroup {
        group_id: String,
    },
    PauseAll,
    ResumeAll,
    ClearFinished,
    DeleteHistoryEntry {
        id: String,
    },
    ClearHistory,
    UpdateSettings {
        settings: AppSettings,
    },
    RecheckTools,
    FetchThumbnail {
        key: String,
        url: String,
    },
    Shutdown,
}

/// Lightweight, immutable snapshot of one queue item sent to the UI at 30 Hz.
#[derive(Debug, Clone)]
pub struct DownloadItemSnapshot {
    pub id: DownloadId,
    pub url: String,
    pub title: String,
    pub uploader: String,
    pub thumbnail_url: Option<String>,
    pub duration_secs: Option<f64>,
    pub status: DownloadStatus,
    pub progress: DownloadProgress,
    pub output_path: Option<PathBuf>,
    pub format_label: String,
    pub estimated_bytes: Option<u64>,
    pub group: Option<PlaylistGroupMeta>,
    pub error_message: Option<String>,
    pub failure_kind: Option<FailureKind>,
}

/// Decoded RGBA image bytes pushed from the background thumbnail fetcher to the UI thread.
#[derive(Debug, Clone)]
pub struct DecodedThumbnail {
    pub key: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Throttled UI update payloads emitted from the background core/engine.
#[derive(Debug, Clone)]
pub enum AppEvent {
    Snapshot(UiSnapshot),
    ProbeStarted {
        url: String,
    },
    ProbeSucceeded {
        probe: MediaProbe,
    },
    ProbeFailed {
        url: String,
        kind: FailureKind,
        message: String,
    },
    ThumbnailReady(DecodedThumbnail),
    Toast {
        message: String,
        is_error: bool,
    },
}

#[derive(Debug, Clone)]
pub struct UiSnapshot {
    pub queue: Vec<DownloadItemSnapshot>,
    pub history: Vec<HistoryEntry>,
    pub settings: AppSettings,
    pub engine: EngineStatus,
    pub active_count: usize,
    pub aggregate_speed_bps: f64,
}
