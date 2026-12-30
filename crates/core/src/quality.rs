use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::error::CoreError;
use crate::format::format_resolution;
use crate::media::{
    AudioBitrate, AudioFormat, Container, FormatStream, FrameRatePreference, MediaInfo, VideoCodec,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum QualityPreset {
    #[default]
    Best,
    Uhd4k,
    Qhd1440,
    Fhd1080,
    Hd720,
    Sd480,
    AudioOnly,
}

impl QualityPreset {
    pub const ALL: [QualityPreset; 7] = [
        Self::Best,
        Self::Uhd4k,
        Self::Qhd1440,
        Self::Fhd1080,
        Self::Hd720,
        Self::Sd480,
        Self::AudioOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Best => "Best",
            Self::Uhd4k => "4K",
            Self::Qhd1440 => "1440p",
            Self::Fhd1080 => "1080p",
            Self::Hd720 => "720p",
            Self::Sd480 => "480p",
            Self::AudioOnly => "Audio",
        }
    }

    pub fn max_height(self) -> Option<u32> {
        match self {
            Self::Best => None,
            Self::Uhd4k => Some(2160),
            Self::Qhd1440 => Some(1440),
            Self::Fhd1080 => Some(1080),
            Self::Hd720 => Some(720),
            Self::Sd480 => Some(480),
            Self::AudioOnly => Some(0),
        }
    }

    pub fn is_audio_only(self) -> bool {
        matches!(self, Self::AudioOnly)
    }
}

/// Complete user-selected download configuration attached to a job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadOptions {
    pub preset: QualityPreset,
    pub video_codec: VideoCodec,
    pub frame_rate: FrameRatePreference,
    pub container: Container,
    pub audio_format: AudioFormat,
    pub audio_bitrate: AudioBitrate,
    pub embed_thumbnail: bool,
    pub embed_chapters: bool,
    pub download_subtitles: bool,
    pub embed_subtitles: bool,
    pub subtitle_lang: String,
    pub playlist_range: Option<String>,
    pub output_dir: PathBuf,
    pub filename_template: String,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            preset: QualityPreset::Fhd1080,
            video_codec: VideoCodec::Auto,
            frame_rate: FrameRatePreference::Any,
            container: Container::Auto,
            audio_format: AudioFormat::Auto,
            audio_bitrate: AudioBitrate::Best,
            embed_thumbnail: true,
            embed_chapters: true,
            download_subtitles: false,
            embed_subtitles: false,
            subtitle_lang: "en".to_owned(),
            playlist_range: None,
            output_dir: default_downloads_dir(),
            filename_template: "%(title)s [%(id)s].%(ext)s".to_owned(),
        }
    }
}

pub fn default_downloads_dir() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

/// Validates a user-entered playlist range like `"1-5"`, `"1,3,7"`, or `"2-"`.
pub fn validate_playlist_range(raw: &str) -> Result<Option<String>, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    for segment in trimmed.split(',') {
        let seg = segment.trim();
        if seg.is_empty() {
            return Err(CoreError::InvalidPlaylistRange(trimmed.to_owned()));
        }
        if let Some((start, end)) = seg.split_once('-') {
            let start_ok = start.trim().is_empty() || start.trim().parse::<u32>().is_ok_and(|n| n > 0);
            let end_ok = end.trim().is_empty() || end.trim().parse::<u32>().is_ok_and(|n| n > 0);
            if !start_ok || !end_ok || (start.trim().is_empty() && end.trim().is_empty()) {
                return Err(CoreError::InvalidPlaylistRange(trimmed.to_owned()));
            }
        } else if seg.parse::<u32>().is_err_and(|_| true) || seg.parse::<u32>().ok() == Some(0) {
            return Err(CoreError::InvalidPlaylistRange(trimmed.to_owned()));
        }
    }
    Ok(Some(trimmed.to_owned()))
}

/// Resolves a playlist range string into sorted, deduplicated 1-based item indices within `1..=total_len`.
pub fn parse_playlist_indices(range: Option<&str>, total_len: usize) -> Result<Vec<usize>, CoreError> {
    if total_len == 0 {
        return Ok(Vec::new());
    }
    let Some(raw) = range.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok((1..=total_len).collect());
    };
    let mut indices = Vec::new();
    for segment in raw.split(',') {
        let seg = segment.trim();
        if seg.is_empty() {
            return Err(CoreError::InvalidPlaylistRange(raw.to_owned()));
        }
        if let Some((start_s, end_s)) = seg.split_once('-') {
            let start = if start_s.trim().is_empty() {
                1usize
            } else {
                start_s
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| CoreError::InvalidPlaylistRange(raw.to_owned()))?
            };
            let end = if end_s.trim().is_empty() {
                total_len
            } else {
                end_s
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| CoreError::InvalidPlaylistRange(raw.to_owned()))?
            };
            if start == 0 || end == 0 || start > end {
                return Err(CoreError::InvalidPlaylistRange(raw.to_owned()));
            }
            for i in start..=end.min(total_len) {
                indices.push(i);
            }
        } else {
            let idx = seg
                .parse::<usize>()
                .map_err(|_| CoreError::InvalidPlaylistRange(raw.to_owned()))?;
            if idx == 0 {
                return Err(CoreError::InvalidPlaylistRange(raw.to_owned()));
            }
            if idx <= total_len {
                indices.push(idx);
            }
        }
    }
    indices.sort_unstable();
    indices.dedup();
    Ok(indices)
}

/// Result of resolving `DownloadOptions` against a probed `MediaInfo`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamSelection {
    pub video_format_id: Option<String>,
    pub audio_format_id: Option<String>,
    pub is_muxed: bool,
    pub estimated_bytes: Option<u64>,
    pub summary_label: String,
    pub matched_height: Option<u32>,
    pub matched_fps: Option<f32>,
    pub used_fallback_codec: bool,
}

/// Picks the best matching streams from probed metadata to display accurate previews and size estimates.
pub fn select_best_streams(media: &MediaInfo, opts: &DownloadOptions) -> StreamSelection {
    let usable: Vec<&FormatStream> = media.formats.iter().filter(|f| !f.has_drm).collect();

    if opts.preset.is_audio_only() {
        let audio = pick_best_audio(&usable, opts.audio_format, opts.audio_bitrate);
        let estimated = audio.and_then(|a| {
            // If transcoding to a specific fixed bitrate (e.g. 192k MP3), compute estimate from duration.
            if let (Some(kbps), Some(dur)) = (opts.audio_bitrate.approx_kbps(), media.duration_secs)
            {
                if opts.audio_format != AudioFormat::Auto && opts.audio_format != AudioFormat::Flac
                {
                    return Some((kbps * 125.0 * dur).round() as u64);
                }
            }
            if opts.audio_format == AudioFormat::Flac {
                // Lossless FLAC averages ~900 kbps for typical stereo audio.
                if let Some(dur) = media.duration_secs {
                    return Some((900.0 * 125.0 * dur).round() as u64);
                }
            }
            a.estimated_bytes(media.duration_secs)
        });

        let fmt_label = match opts.audio_format {
            AudioFormat::Auto => audio
                .map(|a| a.audio_codec_family().short_label())
                .unwrap_or("Audio"),
            other => other.short_label(),
        };
        let br_label = match (opts.audio_format, opts.audio_bitrate) {
            (AudioFormat::Flac, _) => "Lossless".to_owned(),
            (_, AudioBitrate::Best) => audio
                .and_then(|a| a.abr)
                .map(|b| format!("{b:.0} kbps"))
                .unwrap_or_else(|| "Best".to_owned()),
            (_, br) => br.label().to_owned(),
        };

        return StreamSelection {
            video_format_id: None,
            audio_format_id: audio.map(|a| a.format_id.clone()),
            is_muxed: false,
            estimated_bytes: estimated,
            summary_label: format!("Audio · {fmt_label} · {br_label}"),
            matched_height: None,
            matched_fps: None,
            used_fallback_codec: false,
        };
    }

    let max_h = opts.preset.max_height();
    let max_fps = opts.frame_rate.max_fps();

    let mut video_candidates: Vec<&FormatStream> = usable
        .iter()
        .copied()
        .filter(|f| f.has_video_codec())
        .filter(|f| match (max_h, f.height) {
            (Some(limit), Some(h)) => h <= limit,
            (Some(_), None) => false,
            (None, _) => true,
        })
        .collect();

    if video_candidates.is_empty() {
        // Fallback to any available video stream if requested preset exceeds source.
        video_candidates = usable
            .iter()
            .copied()
            .filter(|f| f.has_video_codec())
            .collect();
    }

    let mut used_fallback_codec = false;
    let codec_filtered: Vec<&FormatStream> = if opts.video_codec != VideoCodec::Auto {
        let exact: Vec<&FormatStream> = video_candidates
            .iter()
            .copied()
            .filter(|f| f.video_codec_family() == opts.video_codec)
            .collect();
        if exact.is_empty() {
            used_fallback_codec = true;
            video_candidates
        } else {
            exact
        }
    } else {
        video_candidates
    };

    let fps_filtered: Vec<&FormatStream> = if let Some(limit_fps) = max_fps {
        let matched: Vec<&FormatStream> = codec_filtered
            .iter()
            .copied()
            .filter(|f| match limit_fps {
                60 => f.fps.is_some_and(|fps| fps >= 48.0),
                30 => f.fps.is_none_or(|fps| fps <= 32.0),
                _ => true,
            })
            .collect();
        if matched.is_empty() {
            codec_filtered
        } else {
            matched
        }
    } else {
        codec_filtered
    };

    let best_video = fps_filtered.into_iter().max_by(|a, b| {
        a.height
            .unwrap_or(0)
            .cmp(&b.height.unwrap_or(0))
            .then_with(|| {
                a.fps
                    .unwrap_or(0.0)
                    .partial_cmp(&b.fps.unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| {
                // Prefer separate high-quality streams over low-bitrate muxed when tying on height.
                a.is_video_only().cmp(&b.is_video_only())
            })
            .then_with(|| {
                a.video_bitrate_score()
                    .partial_cmp(&b.video_bitrate_score())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    let Some(video) = best_video else {
        return StreamSelection {
            video_format_id: None,
            audio_format_id: None,
            is_muxed: false,
            estimated_bytes: None,
            summary_label: "Best available".to_owned(),
            matched_height: None,
            matched_fps: None,
            used_fallback_codec: false,
        };
    };

    let best_audio = if video.is_muxed() {
        None
    } else {
        pick_best_audio(&usable, opts.audio_format, opts.audio_bitrate)
    };

    let video_bytes = video.estimated_bytes(media.duration_secs);
    let audio_bytes = best_audio.and_then(|a| a.estimated_bytes(media.duration_secs));
    let estimated_bytes = match (video_bytes, audio_bytes) {
        (Some(v), Some(a)) => Some(v + a),
        (Some(v), None) => Some(v),
        (None, Some(a)) => Some(a),
        (None, None) => None,
    };

    let res_label = format_resolution(video.height.unwrap_or(0), video.fps);
    let vcodec_label = match video.video_codec_family() {
        VideoCodec::Auto => video
            .vcodec
            .as_deref()
            .unwrap_or("Video")
            .split('.')
            .next()
            .unwrap_or("Video")
            .to_ascii_uppercase(),
        c => c.label().to_owned(),
    };
    let acodec_label = if video.is_muxed() {
        "Muxed".to_owned()
    } else {
        best_audio
            .map(|a| a.audio_codec_family().short_label().to_owned())
            .unwrap_or_else(|| "Audio".to_owned())
    };
    let container_label = match opts.container {
        Container::Auto => match (video.ext.as_str(), best_audio.map(|a| a.ext.as_str())) {
            ("mp4", Some("m4a")) | ("mp4", None) => "MP4",
            ("webm", Some("webm")) | ("webm", None) => "WEBM",
            _ => "MKV",
        },
        c => c.label(),
    };

    StreamSelection {
        video_format_id: Some(video.format_id.clone()),
        audio_format_id: best_audio.map(|a| a.format_id.clone()),
        is_muxed: video.is_muxed(),
        estimated_bytes,
        summary_label: format!("{res_label} · {vcodec_label} + {acodec_label} · {container_label}"),
        matched_height: video.height,
        matched_fps: video.fps,
        used_fallback_codec,
    }
}

fn pick_best_audio<'a>(
    usable: &[&'a FormatStream],
    preferred: AudioFormat,
    _bitrate: AudioBitrate,
) -> Option<&'a FormatStream> {
    let audio_only: Vec<&FormatStream> = usable
        .iter()
        .copied()
        .filter(|f| f.is_audio_only())
        .collect();
    if audio_only.is_empty() {
        return usable.iter().copied().find(|f| f.has_audio_codec());
    }

    let preferred_matches: Vec<&FormatStream> = match preferred {
        AudioFormat::Auto | AudioFormat::Mp3 | AudioFormat::Flac => audio_only.clone(),
        p => {
            let exact: Vec<&FormatStream> = audio_only
                .iter()
                .copied()
                .filter(|f| f.audio_codec_family() == p)
                .collect();
            if exact.is_empty() {
                audio_only
            } else {
                exact
            }
        }
    };

    preferred_matches.into_iter().max_by(|a, b| {
        a.audio_bitrate_score()
            .partial_cmp(&b.audio_bitrate_score())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.asr.unwrap_or(0).cmp(&b.asr.unwrap_or(0)))
    })
}

/// Builds deterministic `yt-dlp` format & post-processing CLI arguments from `DownloadOptions`.
pub fn build_yt_dlp_download_args(opts: &DownloadOptions) -> Vec<String> {
    let mut args = Vec::new();

    if opts.preset.is_audio_only() {
        args.push("-x".to_owned());
        args.push("-f".to_owned());
        match opts.audio_format {
            AudioFormat::Opus => args.push("bestaudio[acodec*=opus]/bestaudio/best".to_owned()),
            AudioFormat::M4a => args.push("bestaudio[ext=m4a]/bestaudio[acodec*=mp4a]/bestaudio/best".to_owned()),
            _ => args.push("bestaudio/best".to_owned()),
        }
        if let Some(fmt) = opts.audio_format.ytdlp_audio_format() {
            args.push("--audio-format".to_owned());
            args.push(fmt.to_owned());
        } else {
            args.push("--audio-format".to_owned());
            args.push("best".to_owned());
        }
        args.push("--audio-quality".to_owned());
        args.push(opts.audio_bitrate.ytdlp_quality().to_owned());
    } else {
        let mut v_filters = Vec::new();
        if let Some(max_h) = opts.preset.max_height() {
            v_filters.push(format!("height<={max_h}"));
        }
        if let Some(prefix) = opts.video_codec.ytdlp_prefix() {
            v_filters.push(format!("vcodec^={prefix}"));
        }
        match opts.frame_rate {
            FrameRatePreference::Any => {}
            FrameRatePreference::Fps60 => v_filters.push("fps>=48".to_owned()),
            FrameRatePreference::Fps30 => v_filters.push("fps<=32".to_owned()),
        }

        let audio_selector = match opts.audio_format {
            AudioFormat::Opus => "bestaudio[acodec*=opus]/bestaudio",
            AudioFormat::M4a => "bestaudio[ext=m4a]/bestaudio[acodec*=mp4a]/bestaudio",
            _ => "bestaudio",
        };

        let mut fallbacks = Vec::new();
        if !v_filters.is_empty() {
            let filter_expr = v_filters.iter().map(|s| format!("[{s}]")).collect::<String>();
            fallbacks.push(format!("bestvideo{filter_expr}+{audio_selector}"));
        }
        // Always include graceful fallbacks so slight metadata gaps don't cause avoidable failures.
        if let Some(max_h) = opts.preset.max_height() {
            fallbacks.push(format!("bestvideo[height<={max_h}]+{audio_selector}"));
            fallbacks.push(format!("best[height<={max_h}]"));
        }
        fallbacks.push(format!("bestvideo+{audio_selector}"));
        fallbacks.push("best".to_owned());

        args.push("-f".to_owned());
        args.push(fallbacks.join("/"));

        if let Some(ext) = opts.container.extension() {
            args.push("--merge-output-format".to_owned());
            args.push(ext.to_owned());
        } else {
            args.push("--merge-output-format".to_owned());
            args.push("mkv".to_owned());
        }
    }

    if opts.embed_thumbnail {
        args.push("--embed-thumbnail".to_owned());
    }
    if opts.embed_chapters {
        args.push("--embed-chapters".to_owned());
    }
    if opts.download_subtitles || opts.embed_subtitles {
        args.push("--write-subs".to_owned());
        args.push("--write-auto-subs".to_owned());
        let lang = if opts.subtitle_lang.trim().is_empty() {
            "en"
        } else {
            opts.subtitle_lang.trim()
        };
        args.push("--sub-langs".to_owned());
        args.push(lang.to_owned());
        if opts.embed_subtitles && !opts.preset.is_audio_only() {
            args.push("--embed-subs".to_owned());
        }
    }
    if let Some(range) = opts.playlist_range.as_deref().filter(|s| !s.trim().is_empty()) {
        args.push("--yes-playlist".to_owned());
        args.push("--playlist-items".to_owned());
        args.push(range.trim().to_owned());
    } else {
        args.push("--no-playlist".to_owned());
    }

    // Metadata embedding is always helpful and non-destructive.
    args.push("--embed-metadata".to_owned());

    // Output directory & template
    args.push("-P".to_owned());
    args.push(opts.output_dir.to_string_lossy().to_string());
    args.push("-o".to_owned());
    args.push(opts.filename_template.clone());

    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_media() -> MediaInfo {
        MediaInfo {
            id: "abc123".into(),
            title: "Sample".into(),
            webpage_url: "https://example.com/v".into(),
            uploader: Some("Creator".into()),
            channel: None,
            duration_secs: Some(100.0),
            thumbnail_url: None,
            extractor: Some("example".into()),
            is_live: false,
            has_drm: false,
            subtitles: vec![],
            chapters: vec![],
            formats: vec![
                FormatStream {
                    format_id: "399".into(),
                    ext: "mp4".into(),
                    vcodec: Some("av01.0.08M.08".into()),
                    acodec: Some("none".into()),
                    width: Some(1920),
                    height: Some(1080),
                    fps: Some(60.0),
                    tbr: Some(3000.0),
                    vbr: Some(3000.0),
                    abr: None,
                    filesize: Some(37_500_000),
                    filesize_approx: None,
                    format_note: Some("1080p60".into()),
                    protocol: Some("https".into()),
                    dynamic_range: None,
                    audio_channels: None,
                    asr: None,
                    has_drm: false,
                },
                FormatStream {
                    format_id: "248".into(),
                    ext: "webm".into(),
                    vcodec: Some("vp9".into()),
                    acodec: Some("none".into()),
                    width: Some(1920),
                    height: Some(1080),
                    fps: Some(30.0),
                    tbr: Some(2400.0),
                    vbr: Some(2400.0),
                    abr: None,
                    filesize: Some(30_000_000),
                    filesize_approx: None,
                    format_note: Some("1080p".into()),
                    protocol: Some("https".into()),
                    dynamic_range: None,
                    audio_channels: None,
                    asr: None,
                    has_drm: false,
                },
                FormatStream {
                    format_id: "251".into(),
                    ext: "webm".into(),
                    vcodec: Some("none".into()),
                    acodec: Some("opus".into()),
                    width: None,
                    height: None,
                    fps: None,
                    tbr: Some(160.0),
                    vbr: None,
                    abr: Some(160.0),
                    filesize: Some(2_000_000),
                    filesize_approx: None,
                    format_note: Some("medium".into()),
                    protocol: Some("https".into()),
                    dynamic_range: None,
                    audio_channels: Some(2),
                    asr: Some(48000),
                    has_drm: false,
                },
            ],
        }
    }

    #[test]
    fn selects_av1_60_and_estimates_combined_size() {
        let media = sample_media();
        let opts = DownloadOptions {
            preset: QualityPreset::Fhd1080,
            video_codec: VideoCodec::Av1,
            frame_rate: FrameRatePreference::Fps60,
            container: Container::Mkv,
            ..Default::default()
        };
        let sel = select_best_streams(&media, &opts);
        assert_eq!(sel.video_format_id.as_deref(), Some("399"));
        assert_eq!(sel.audio_format_id.as_deref(), Some("251"));
        assert_eq!(sel.estimated_bytes, Some(39_500_000));
        assert!(sel.summary_label.contains("1080p60"));
        assert!(sel.summary_label.contains("AV1"));
        assert!(!sel.used_fallback_codec);
    }

    #[test]
    fn falls_back_gracefully_when_codec_missing() {
        let media = sample_media();
        let opts = DownloadOptions {
            preset: QualityPreset::Fhd1080,
            video_codec: VideoCodec::H264,
            ..Default::default()
        };
        let sel = select_best_streams(&media, &opts);
        assert!(sel.video_format_id.is_some());
        assert!(sel.used_fallback_codec);
    }

    #[test]
    fn validates_playlist_ranges() {
        assert_eq!(validate_playlist_range("").unwrap(), None);
        assert_eq!(validate_playlist_range("1-5").unwrap().as_deref(), Some("1-5"));
        assert_eq!(
            validate_playlist_range("1, 3, 5-8").unwrap().as_deref(),
            Some("1, 3, 5-8")
        );
        assert!(validate_playlist_range("0-3").is_err());
        assert!(validate_playlist_range("abc").is_err());
    }

    #[test]
    fn parses_playlist_indices_cleanly() {
        assert_eq!(parse_playlist_indices(None, 4).unwrap(), vec![1, 2, 3, 4]);
        assert_eq!(
            parse_playlist_indices(Some("1-3, 2, 5"), 6).unwrap(),
            vec![1, 2, 3, 5]
        );
        assert_eq!(
            parse_playlist_indices(Some("3-"), 5).unwrap(),
            vec![3, 4, 5]
        );
        assert_eq!(
            parse_playlist_indices(Some("-2"), 5).unwrap(),
            vec![1, 2]
        );
        assert!(parse_playlist_indices(Some("4-2"), 5).is_err());
    }

    #[test]
    fn builds_audio_args() {
        let opts = DownloadOptions {
            preset: QualityPreset::AudioOnly,
            audio_format: AudioFormat::Mp3,
            audio_bitrate: AudioBitrate::K320,
            embed_thumbnail: true,
            ..Default::default()
        };
        let args = build_yt_dlp_download_args(&opts);
        assert!(args.contains(&"-x".to_owned()));
        assert!(args.contains(&"mp3".to_owned()));
        assert!(args.contains(&"320K".to_owned()));
        assert!(args.contains(&"--embed-thumbnail".to_owned()));
    }
}
