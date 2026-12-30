use hyper_core::{CoreError, FailureKind};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("{0}")]
    Core(#[from] CoreError),

    #[error("required binary '{name}' was not found")]
    BinaryMissing { name: String },

    #[error("this stream is protected by DRM")]
    DrmProtected,

    #[error("unsupported URL: {0}")]
    UnsupportedUrl(String),

    #[error("restricted content: {0}")]
    GeoOrAgeRestricted(String),

    #[error("network error: {0}")]
    NetworkError(String),

    #[error("download cancelled")]
    Cancelled,

    #[error("subprocess failed (exit {code:?}): {detail}")]
    ProcessFailed { code: Option<i32>, detail: String },

    #[error("failed to parse metadata JSON: {0}")]
    ParseError(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

impl EngineError {
    pub fn kind(&self) -> FailureKind {
        match self {
            Self::Core(e) => e.kind(),
            Self::BinaryMissing { .. } => FailureKind::BinaryMissing,
            Self::DrmProtected => FailureKind::DrmProtected,
            Self::UnsupportedUrl(_) => FailureKind::UnsupportedUrl,
            Self::GeoOrAgeRestricted(_) => FailureKind::GeoOrAgeRestricted,
            Self::NetworkError(_) => FailureKind::NetworkError,
            Self::Cancelled => FailureKind::Cancelled,
            Self::ProcessFailed { .. } => FailureKind::ProcessFailed,
            Self::ParseError(_) => FailureKind::ProcessFailed,
            Self::Io(_) => FailureKind::DiskOrPermission,
        }
    }

    pub fn user_message(&self) -> String {
        match self {
            Self::Core(e) => e.user_message(),
            Self::BinaryMissing { name } => format!(
                "{name} wasn't found on this computer. Install {name} or choose its path in Settings."
            ),
            Self::DrmProtected => {
                "This video uses DRM copy protection and cannot be downloaded. Hyper only supports publicly accessible, non-DRM media streams."
                    .to_owned()
            }
            Self::UnsupportedUrl(_) => {
                "This site or link isn't currently supported, or no playable public stream was found."
                    .to_owned()
            }
            Self::GeoOrAgeRestricted(_) => {
                "This media is restricted (age-gated, private, or unavailable in your region)."
                    .to_owned()
            }
            Self::NetworkError(_) => {
                "Couldn't reach the site. Check your internet connection and try again.".to_owned()
            }
            Self::Cancelled => "Download cancelled.".to_owned(),
            Self::ProcessFailed { detail, .. } => {
                let first_line = detail
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("The media engine reported an unexpected error.")
                    .trim()
                    .trim_start_matches("ERROR:")
                    .trim();
                if first_line.chars().count() > 180 {
                    let truncated: String = first_line.chars().take(177).collect();
                    format!("{truncated}...")
                } else {
                    first_line.to_owned()
                }
            }
            Self::ParseError(_) => {
                "The site returned metadata Hyper couldn't understand. Try updating yt-dlp."
                    .to_owned()
            }
            Self::Io(_) => {
                "Couldn't write to the destination folder. Check free space and folder permissions."
                    .to_owned()
            }
        }
    }

    /// Classifies raw `yt-dlp` stderr text into a typed, user-friendly `EngineError`.
    pub fn from_stderr(code: Option<i32>, stderr: &str) -> Self {
        let lower = stderr.to_ascii_lowercase();

        if lower.contains("drm")
            || lower.contains("widevine")
            || lower.contains("playready")
            || lower.contains("fairplay")
            || lower.contains("this video is protected")
        {
            return Self::DrmProtected;
        }

        if lower.contains("unsupported url")
            || lower.contains("no suitable extractor")
            || lower.contains("is not a valid url")
        {
            return Self::UnsupportedUrl(stderr.trim().to_owned());
        }

        if lower.contains("sign in to confirm your age")
            || lower.contains("geo-restricted")
            || lower.contains("not available in your country")
            || lower.contains("private video")
            || lower.contains("members-only")
            || lower.contains("join this channel")
            || lower.contains("video is unavailable")
        {
            return Self::GeoOrAgeRestricted(stderr.trim().to_owned());
        }

        if lower.contains("timed out")
            || lower.contains("connection reset")
            || lower.contains("network is unreachable")
            || lower.contains("temporary failure in name resolution")
            || lower.contains("getaddrinfo failed")
            || lower.contains("unable to download webpage")
            || lower.contains("ssl")
        {
            return Self::NetworkError(stderr.trim().to_owned());
        }

        if lower.contains("permission denied")
            || lower.contains("no space left on device")
            || lower.contains("cannot find the path specified")
        {
            return Self::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                stderr.trim().to_owned(),
            ));
        }

        Self::ProcessFailed {
            code,
            detail: stderr.trim().to_owned(),
        }
    }
}
