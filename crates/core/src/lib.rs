pub mod channel;
pub mod error;
pub mod format;
pub mod media;
pub mod quality;
pub mod settings;
pub mod state;

pub use channel::{
    AppEvent, DecodedThumbnail, DownloadItemSnapshot, EngineStatus, HistoryEntry, HistoryStatus,
    ToolInfo, UiCommand, UiSnapshot,
};
pub use error::{validate_media_url, CoreError, FailureKind};
pub use format::{format_bytes, format_duration, format_eta, format_resolution, format_speed};
pub use media::{
    AudioBitrate, AudioCodec, AudioFormat, Chapter, Container, FormatStream, FrameRatePreference,
    MediaInfo, MediaProbe, PlaylistEntry, SubtitleTrack, VideoCodec,
};
pub use quality::{
    build_yt_dlp_download_args, parse_playlist_indices, select_best_streams,
    validate_playlist_range, DownloadOptions, QualityPreset, StreamSelection,
};
pub use settings::{AppSettings, ThemeMode};
pub use state::{
    DownloadId, DownloadJob, DownloadProgress, DownloadStatus, PlaylistGroupMeta, PostProcessStage,
};
