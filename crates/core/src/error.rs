use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Coarse failure classification used for user-friendly messaging and retry policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FailureKind {
    DrmProtected,
    UnsupportedUrl,
    InvalidUrl,
    GeoOrAgeRestricted,
    NetworkError,
    BinaryMissing,
    DiskOrPermission,
    Cancelled,
    ProcessFailed,
    Unknown,
}

impl FailureKind {
    pub fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::NetworkError | Self::ProcessFailed | Self::Unknown | Self::Cancelled
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::DrmProtected => "DRM Protected",
            Self::UnsupportedUrl => "Unsupported Site",
            Self::InvalidUrl => "Invalid URL",
            Self::GeoOrAgeRestricted => "Restricted",
            Self::NetworkError => "Network Error",
            Self::BinaryMissing => "Missing Engine",
            Self::DiskOrPermission => "Storage Error",
            Self::Cancelled => "Cancelled",
            Self::ProcessFailed => "Failed",
            Self::Unknown => "Error",
        }
    }
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),

    #[error("this stream is DRM-protected and cannot be downloaded")]
    DrmProtected,

    #[error("unsupported or unplayable media URL: {0}")]
    UnsupportedUrl(String),

    #[error("no playable streams match the selected format options")]
    NoMatchingStreams,

    #[error("invalid download state transition from {from} to {to}")]
    InvalidTransition { from: String, to: String },

    #[error("invalid playlist range '{0}'; use formats like 1-5 or 1,3,5-8")]
    InvalidPlaylistRange(String),
}

impl CoreError {
    pub fn kind(&self) -> FailureKind {
        match self {
            Self::InvalidUrl(_) => FailureKind::InvalidUrl,
            Self::DrmProtected => FailureKind::DrmProtected,
            Self::UnsupportedUrl(_) => FailureKind::UnsupportedUrl,
            Self::NoMatchingStreams => FailureKind::UnsupportedUrl,
            Self::InvalidTransition { .. } => FailureKind::Unknown,
            Self::InvalidPlaylistRange(_) => FailureKind::InvalidUrl,
        }
    }

    pub fn user_message(&self) -> String {
        match self {
            Self::InvalidUrl(_) => {
                "Please enter a valid web link starting with http:// or https://.".to_owned()
            }
            Self::DrmProtected => {
                "This video is protected by DRM copy protection. Hyper only supports publicly accessible, non-DRM media streams."
                    .to_owned()
            }
            Self::UnsupportedUrl(_) => {
                "This link doesn't point to a supported public video or audio stream.".to_owned()
            }
            Self::NoMatchingStreams => {
                "No streams matched your custom codec and format settings. Try switching codec or container to Auto."
                    .to_owned()
            }
            Self::InvalidTransition { .. } => {
                "That action isn't available for this download right now.".to_owned()
            }
            Self::InvalidPlaylistRange(range) => {
                format!("Playlist range \"{range}\" isn't valid. Try something like 1-5 or 1,3,7.")
            }
        }
    }
}

/// Validates and trims a user-entered media URL.
pub fn validate_media_url(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidUrl("URL is empty".to_owned()));
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| CoreError::InvalidUrl(trimmed.to_owned()))?;
    match parsed.scheme() {
        "http" | "https" => {
            if parsed.host_str().is_none() {
                return Err(CoreError::InvalidUrl(trimmed.to_owned()));
            }
            Ok(parsed.to_string())
        }
        _ => Err(CoreError::InvalidUrl(trimmed.to_owned())),
    }
}
