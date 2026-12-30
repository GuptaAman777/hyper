use serde::{Deserialize, Serialize};

/// Top-level result returned when probing a URL with `yt-dlp`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MediaProbe {
    Single(MediaInfo),
    Playlist {
        id: String,
        title: String,
        uploader: Option<String>,
        webpage_url: String,
        thumbnail_url: Option<String>,
        extractor: Option<String>,
        entries: Vec<PlaylistEntry>,
    },
}

impl MediaProbe {
    pub fn title(&self) -> &str {
        match self {
            Self::Single(m) => &m.title,
            Self::Playlist { title, .. } => title,
        }
    }

    pub fn uploader(&self) -> Option<&str> {
        match self {
            Self::Single(m) => m.uploader.as_deref(),
            Self::Playlist { uploader, .. } => uploader.as_deref(),
        }
    }

    pub fn thumbnail_url(&self) -> Option<&str> {
        match self {
            Self::Single(m) => m.thumbnail_url.as_deref(),
            Self::Playlist { thumbnail_url, .. } => thumbnail_url.as_deref(),
        }
    }

    pub fn extractor(&self) -> Option<&str> {
        match self {
            Self::Single(m) => m.extractor.as_deref(),
            Self::Playlist { extractor, .. } => extractor.as_deref(),
        }
    }

    pub fn webpage_url(&self) -> &str {
        match self {
            Self::Single(m) => &m.webpage_url,
            Self::Playlist { webpage_url, .. } => webpage_url,
        }
    }

    pub fn is_playlist(&self) -> bool {
        matches!(self, Self::Playlist { .. })
    }
}

/// Normalized metadata for a single public media item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaInfo {
    pub id: String,
    pub title: String,
    pub webpage_url: String,
    pub uploader: Option<String>,
    pub channel: Option<String>,
    pub duration_secs: Option<f64>,
    pub thumbnail_url: Option<String>,
    pub extractor: Option<String>,
    pub is_live: bool,
    pub has_drm: bool,
    pub formats: Vec<FormatStream>,
    pub subtitles: Vec<SubtitleTrack>,
    pub chapters: Vec<Chapter>,
}

impl MediaInfo {
    pub fn display_author(&self) -> &str {
        self.channel
            .as_deref()
            .or(self.uploader.as_deref())
            .unwrap_or("Unknown creator")
    }

    /// Returns the highest video resolution available across non-DRM streams.
    pub fn max_height(&self) -> Option<u32> {
        self.formats
            .iter()
            .filter(|f| !f.has_drm && !f.is_audio_only())
            .filter_map(|f| f.height)
            .max()
    }

    /// Returns distinct available video codec families ordered by modern efficiency.
    pub fn available_video_codecs(&self) -> Vec<VideoCodec> {
        let mut codecs = Vec::new();
        for candidate in [VideoCodec::Av1, VideoCodec::Vp9, VideoCodec::H264] {
            if self
                .formats
                .iter()
                .any(|f| !f.has_drm && !f.is_audio_only() && f.video_codec_family() == candidate)
            {
                codecs.push(candidate);
            }
        }
        codecs
    }

    /// Returns unique subtitle languages (manual tracks first, then auto-generated).
    pub fn preferred_subtitle_langs(&self) -> Vec<&SubtitleTrack> {
        let mut manual: Vec<&SubtitleTrack> = self.subtitles.iter().filter(|s| !s.is_auto).collect();
        let mut auto: Vec<&SubtitleTrack> = self.subtitles.iter().filter(|s| s.is_auto).collect();
        manual.sort_by(|a, b| a.lang.cmp(&b.lang));
        auto.sort_by(|a, b| a.lang.cmp(&b.lang));
        manual.extend(auto);
        manual
    }
}

/// Represents one downloadable video, audio, or muxed stream format.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormatStream {
    pub format_id: String,
    pub ext: String,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f32>,
    pub tbr: Option<f64>,
    pub vbr: Option<f64>,
    pub abr: Option<f64>,
    pub filesize: Option<u64>,
    pub filesize_approx: Option<u64>,
    pub format_note: Option<String>,
    pub protocol: Option<String>,
    pub dynamic_range: Option<String>,
    pub audio_channels: Option<u32>,
    pub asr: Option<u32>,
    pub has_drm: bool,
}

impl FormatStream {
    pub fn is_video_only(&self) -> bool {
        let has_video = self.has_video_codec();
        let has_audio = self.has_audio_codec();
        has_video && !has_audio
    }

    pub fn is_audio_only(&self) -> bool {
        let has_video = self.has_video_codec();
        let has_audio = self.has_audio_codec();
        !has_video && has_audio
    }

    pub fn is_muxed(&self) -> bool {
        self.has_video_codec() && self.has_audio_codec()
    }

    pub fn has_video_codec(&self) -> bool {
        match self.vcodec.as_deref() {
            Some(v) => !v.is_empty() && !v.eq_ignore_ascii_case("none"),
            None => self.height.is_some_and(|h| h > 0),
        }
    }

    pub fn has_audio_codec(&self) -> bool {
        match self.acodec.as_deref() {
            Some(a) => !a.is_empty() && !a.eq_ignore_ascii_case("none"),
            None => false,
        }
    }

    pub fn video_codec_family(&self) -> VideoCodec {
        let Some(v) = self.vcodec.as_deref() else {
            return VideoCodec::Auto;
        };
        let lower = v.to_ascii_lowercase();
        if lower.starts_with("av01") || lower.contains("av1") {
            VideoCodec::Av1
        } else if lower.starts_with("vp9") || lower.starts_with("vp09") {
            VideoCodec::Vp9
        } else if lower.starts_with("avc1") || lower.starts_with("h264") || lower.contains("x264") {
            VideoCodec::H264
        } else {
            VideoCodec::Auto
        }
    }

    pub fn audio_codec_family(&self) -> AudioFormat {
        let Some(a) = self.acodec.as_deref() else {
            return AudioFormat::Auto;
        };
        let lower = a.to_ascii_lowercase();
        if lower.contains("opus") {
            AudioFormat::Opus
        } else if lower.contains("mp4a") || lower.contains("aac") {
            AudioFormat::M4a
        } else if lower.contains("mp3") {
            AudioFormat::Mp3
        } else if lower.contains("flac") {
            AudioFormat::Flac
        } else {
            AudioFormat::Auto
        }
    }

    /// Estimates the stream's byte size using exact size, approximate size, or bitrate * duration.
    pub fn estimated_bytes(&self, duration_secs: Option<f64>) -> Option<u64> {
        if let Some(exact) = self.filesize.filter(|&n| n > 0) {
            return Some(exact);
        }
        if let Some(approx) = self.filesize_approx.filter(|&n| n > 0) {
            return Some(approx);
        }
        let dur = duration_secs.filter(|&d| d.is_finite() && d > 0.0)?;
        let kbps = self
            .tbr
            .or(self.vbr)
            .or(self.abr)
            .filter(|&b| b.is_finite() && b > 0.0)?;
        // kbps * 1000 / 8 = bytes/sec
        Some((kbps * 125.0 * dur).round() as u64)
    }

    pub fn video_bitrate_score(&self) -> f64 {
        self.vbr.or(self.tbr).unwrap_or(0.0)
    }

    pub fn audio_bitrate_score(&self) -> f64 {
        self.abr.or(self.tbr).unwrap_or(0.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum VideoCodec {
    #[default]
    Auto,
    Av1,
    Vp9,
    H264,
}

impl VideoCodec {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Av1 => "AV1",
            Self::Vp9 => "VP9",
            Self::H264 => "H.264",
        }
    }

    pub fn ytdlp_prefix(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Av1 => Some("av01"),
            Self::Vp9 => Some("vp9"),
            Self::H264 => Some("avc1"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum AudioCodec {
    #[default]
    Auto,
    Opus,
    Aac,
    Mp3,
    Flac,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum AudioFormat {
    #[default]
    Auto,
    Opus,
    M4a,
    Mp3,
    Flac,
}

impl AudioFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Opus => "Opus",
            Self::M4a => "M4A / AAC",
            Self::Mp3 => "MP3",
            Self::Flac => "FLAC",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Opus => "Opus",
            Self::M4a => "M4A",
            Self::Mp3 => "MP3",
            Self::Flac => "FLAC",
        }
    }

    pub fn ytdlp_audio_format(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Opus => Some("opus"),
            Self::M4a => Some("m4a"),
            Self::Mp3 => Some("mp3"),
            Self::Flac => Some("flac"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Container {
    #[default]
    Auto,
    Mp4,
    Mkv,
    Webm,
}

impl Container {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Mp4 => "MP4",
            Self::Mkv => "MKV",
            Self::Webm => "WEBM",
        }
    }

    pub fn extension(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Mp4 => Some("mp4"),
            Self::Mkv => Some("mkv"),
            Self::Webm => Some("webm"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum FrameRatePreference {
    #[default]
    Any,
    Fps60,
    Fps30,
}

impl FrameRatePreference {
    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Any",
            Self::Fps60 => "60 fps",
            Self::Fps30 => "30 fps",
        }
    }

    pub fn max_fps(self) -> Option<u32> {
        match self {
            Self::Any => None,
            Self::Fps60 => Some(60),
            Self::Fps30 => Some(30),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum AudioBitrate {
    #[default]
    Best,
    K320,
    K256,
    K192,
    K128,
}

impl AudioBitrate {
    pub fn label(self) -> &'static str {
        match self {
            Self::Best => "Best",
            Self::K320 => "320 kbps",
            Self::K256 => "256 kbps",
            Self::K192 => "192 kbps",
            Self::K128 => "128 kbps",
        }
    }

    pub fn ytdlp_quality(self) -> &'static str {
        match self {
            Self::Best => "0",
            Self::K320 => "320K",
            Self::K256 => "256K",
            Self::K192 => "192K",
            Self::K128 => "128K",
        }
    }

    pub fn approx_kbps(self) -> Option<f64> {
        match self {
            Self::Best => None,
            Self::K320 => Some(320.0),
            Self::K256 => Some(256.0),
            Self::K192 => Some(192.0),
            Self::K128 => Some(128.0),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleTrack {
    pub lang: String,
    pub name: Option<String>,
    pub is_auto: bool,
}

impl SubtitleTrack {
    pub fn display_label(&self) -> String {
        let base = self.name.as_deref().unwrap_or(&self.lang);
        if self.is_auto {
            format!("{base} (auto)")
        } else {
            base.to_owned()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chapter {
    pub start_time: f64,
    pub end_time: f64,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistEntry {
    pub index: usize,
    pub id: String,
    pub title: String,
    pub url: String,
    pub duration_secs: Option<f64>,
    pub uploader: Option<String>,
}
