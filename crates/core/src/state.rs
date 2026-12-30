use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

use crate::error::{CoreError, FailureKind};
use crate::quality::DownloadOptions;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DownloadId(pub String);

impl DownloadId {
    pub fn new() -> Self {
        Self(Uuid::new_v4().to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for DownloadId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for DownloadId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PostProcessStage {
    Merging,
    ExtractingAudio,
    EmbeddingThumbnail,
    EmbeddingMetadata,
    EmbeddingSubtitles,
    Converting,
    Other(String),
}

impl PostProcessStage {
    pub fn label(&self) -> &str {
        match self {
            Self::Merging => "Merging streams",
            Self::ExtractingAudio => "Extracting audio",
            Self::EmbeddingThumbnail => "Embedding cover",
            Self::EmbeddingMetadata => "Writing metadata",
            Self::EmbeddingSubtitles => "Embedding subtitles",
            Self::Converting => "Converting format",
            Self::Other(s) => s.as_str(),
        }
    }
}

/// Deterministic lifecycle state machine for every download job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadStatus {
    Queued,
    Probing,
    Downloading,
    PostProcessing { stage: PostProcessStage },
    Paused,
    Completed,
    Failed { reason: String, kind: FailureKind },
    Cancelled,
}

impl DownloadStatus {
    pub fn label(&self) -> String {
        match self {
            Self::Queued => "Queued".to_owned(),
            Self::Probing => "Preparing".to_owned(),
            Self::Downloading => "Downloading".to_owned(),
            Self::PostProcessing { stage } => stage.label().to_owned(),
            Self::Paused => "Paused".to_owned(),
            Self::Completed => "Completed".to_owned(),
            Self::Failed { kind, .. } => kind.label().to_owned(),
            Self::Cancelled => "Cancelled".to_owned(),
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Probing | Self::Downloading | Self::PostProcessing { .. }
        )
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed { .. } | Self::Cancelled)
    }

    pub fn is_resumable(&self) -> bool {
        matches!(self, Self::Paused | Self::Failed { .. } | Self::Cancelled)
    }

    /// Strict transition rules preventing impossible states (e.g. Completed -> Downloading).
    pub fn can_transition_to(&self, next: &Self) -> bool {
        if self == next {
            return true;
        }
        use DownloadStatus::*;
        matches!(
            (self, next),
            // From Queued
            (Queued, Probing)
                | (Queued, Downloading)
                | (Queued, Paused)
                | (Queued, Cancelled)
                | (Queued, Failed { .. })
                // From Probing
                | (Probing, Downloading)
                | (Probing, Paused)
                | (Probing, Cancelled)
                | (Probing, Failed { .. })
                // From Downloading
                | (Downloading, PostProcessing { .. })
                | (Downloading, Completed)
                | (Downloading, Paused)
                | (Downloading, Cancelled)
                | (Downloading, Failed { .. })
                // From PostProcessing
                | (PostProcessing { .. }, PostProcessing { .. })
                | (PostProcessing { .. }, Completed)
                | (PostProcessing { .. }, Paused)
                | (PostProcessing { .. }, Cancelled)
                | (PostProcessing { .. }, Failed { .. })
                // From Paused (resume or cancel)
                | (Paused, Queued)
                | (Paused, Downloading)
                | (Paused, Cancelled)
                // From Failed / Cancelled (explicit user retry)
                | (Failed { .. }, Queued)
                | (Cancelled, Queued)
        )
    }

    pub fn transition_to(&mut self, next: Self) -> Result<(), CoreError> {
        if !self.can_transition_to(&next) {
            return Err(CoreError::InvalidTransition {
                from: self.label(),
                to: next.label(),
            });
        }
        *self = next;
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DownloadProgress {
    pub percent: f32,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bytes_per_sec: Option<f64>,
    pub eta_secs: Option<u64>,
    pub fragment_index: Option<u32>,
    pub fragment_count: Option<u32>,
}

/// Optional playlist grouping metadata linking individual queued video jobs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistGroupMeta {
    pub id: String,
    pub title: String,
    pub item_index: usize,
    pub item_count: usize,
}

/// Persisted domain record for a download job in the queue.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadJob {
    pub id: DownloadId,
    pub url: String,
    pub title: String,
    pub uploader: String,
    pub thumbnail_url: Option<String>,
    pub duration_secs: Option<f64>,
    pub options: DownloadOptions,
    pub status: DownloadStatus,
    pub progress: DownloadProgress,
    pub output_path: Option<PathBuf>,
    pub selected_format_label: String,
    pub estimated_bytes: Option<u64>,
    #[serde(default)]
    pub group: Option<PlaylistGroupMeta>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl DownloadJob {
    pub fn set_status(&mut self, next: DownloadStatus) -> Result<(), CoreError> {
        self.status.transition_to(next)?;
        self.updated_at = Utc::now();
        Ok(())
    }

    pub fn reset_for_retry(&mut self) -> Result<(), CoreError> {
        self.set_status(DownloadStatus::Queued)?;
        self.progress.speed_bytes_per_sec = None;
        self.progress.eta_secs = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_state_machine_transitions() {
        let mut status = DownloadStatus::Queued;
        assert!(status.transition_to(DownloadStatus::Downloading).is_ok());
        assert!(status
            .transition_to(DownloadStatus::PostProcessing {
                stage: PostProcessStage::Merging
            })
            .is_ok());
        assert!(status.transition_to(DownloadStatus::Completed).is_ok());
        // Completed cannot jump directly back to Downloading.
        assert!(status.transition_to(DownloadStatus::Downloading).is_err());
        assert!(status.transition_to(DownloadStatus::Paused).is_err());
    }

    #[test]
    fn allows_pause_and_resume() {
        let mut status = DownloadStatus::Downloading;
        assert!(status.transition_to(DownloadStatus::Paused).is_ok());
        assert!(status.transition_to(DownloadStatus::Queued).is_ok());
        assert!(status.transition_to(DownloadStatus::Downloading).is_ok());
    }
}
