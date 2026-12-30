use std::collections::HashMap;
use std::path::Path;

use hyper_core::{
    validate_media_url, Chapter, FormatStream, MediaInfo, MediaProbe, PlaylistEntry, SubtitleTrack,
};
use serde::Deserialize;
use tokio::process::Command;

use crate::error::EngineError;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Raw typed schema matching `yt-dlp --dump-single-json --no-warnings`.
#[derive(Debug, Deserialize)]
struct RawYtDlpOutput {
    #[serde(rename = "_type")]
    kind: Option<String>,
    id: Option<String>,
    title: Option<String>,
    webpage_url: Option<String>,
    original_url: Option<String>,
    uploader: Option<String>,
    channel: Option<String>,
    duration: Option<f64>,
    thumbnail: Option<String>,
    thumbnails: Option<Vec<RawThumbnail>>,
    extractor_key: Option<String>,
    extractor: Option<String>,
    is_live: Option<bool>,
    #[serde(rename = "_has_drm")]
    has_drm_underscore: Option<bool>,
    drm: Option<serde_json::Value>,
    formats: Option<Vec<RawFormat>>,
    subtitles: Option<HashMap<String, Vec<RawSubtitle>>>,
    automatic_captions: Option<HashMap<String, Vec<RawSubtitle>>>,
    chapters: Option<Vec<RawChapter>>,
    entries: Option<Vec<Option<RawPlaylistEntry>>>,
}

#[derive(Debug, Deserialize)]
struct RawThumbnail {
    url: Option<String>,
    preference: Option<i64>,
    width: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct RawFormat {
    format_id: Option<String>,
    ext: Option<String>,
    vcodec: Option<String>,
    acodec: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<f32>,
    tbr: Option<f64>,
    vbr: Option<f64>,
    abr: Option<f64>,
    filesize: Option<u64>,
    filesize_approx: Option<u64>,
    format_note: Option<String>,
    protocol: Option<String>,
    dynamic_range: Option<String>,
    audio_channels: Option<u32>,
    asr: Option<u32>,
    has_drm: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RawSubtitle {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawChapter {
    start_time: Option<f64>,
    end_time: Option<f64>,
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawPlaylistEntry {
    id: Option<String>,
    title: Option<String>,
    url: Option<String>,
    webpage_url: Option<String>,
    duration: Option<f64>,
    uploader: Option<String>,
    channel: Option<String>,
}

fn value_indicates_drm(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::String(s) => !s.is_empty() && !s.eq_ignore_ascii_case("none"),
        serde_json::Value::Array(arr) => !arr.is_empty(),
        serde_json::Value::Object(map) => !map.is_empty(),
        _ => false,
    }
}

fn pick_best_thumbnail(raw: &RawYtDlpOutput) -> Option<String> {
    if let Some(t) = raw.thumbnail.as_deref().filter(|s| !s.is_empty()) {
        return Some(t.to_owned());
    }
    raw.thumbnails.as_ref().and_then(|list| {
        list.iter()
            .filter(|t| t.url.as_deref().is_some_and(|u| !u.is_empty()))
            .max_by_key(|t| (t.preference.unwrap_or(0), t.width.unwrap_or(0)))
            .and_then(|t| t.url.clone())
    })
}

/// Parses `yt-dlp --dump-single-json` stdout into a strongly typed `MediaProbe`.
pub fn parse_probe_json(json_str: &str, fallback_url: &str) -> Result<MediaProbe, EngineError> {
    let raw: RawYtDlpOutput =
        serde_json::from_str(json_str).map_err(|e| EngineError::ParseError(e.to_string()))?;

    let is_drm = raw.has_drm_underscore.unwrap_or(false)
        || raw.drm.as_ref().is_some_and(value_indicates_drm);

    let thumbnail_url = pick_best_thumbnail(&raw);

    if raw.kind.as_deref() == Some("playlist") {
        let entries: Vec<PlaylistEntry> = raw
            .entries
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, e)| {
                let id = e.id.unwrap_or_else(|| format!("{}", i + 1));
                let entry_url = e
                    .webpage_url
                    .or(e.url)
                    .unwrap_or_else(|| fallback_url.to_owned());
                PlaylistEntry {
                    index: i + 1,
                    id,
                    title: e.title.unwrap_or_else(|| format!("Item {}", i + 1)),
                    url: entry_url,
                    duration_secs: e.duration,
                    uploader: e.channel.or(e.uploader),
                }
            })
            .collect();

        return Ok(MediaProbe::Playlist {
            id: raw.id.unwrap_or_else(|| "playlist".to_owned()),
            title: raw.title.unwrap_or_else(|| "Untitled Playlist".to_owned()),
            uploader: raw.channel.or(raw.uploader),
            webpage_url: raw
                .webpage_url
                .or(raw.original_url)
                .unwrap_or_else(|| fallback_url.to_owned()),
            thumbnail_url,
            extractor: raw.extractor_key.or(raw.extractor),
            entries,
        });
    }

    let formats: Vec<FormatStream> = raw
        .formats
        .unwrap_or_default()
        .into_iter()
        .filter_map(|f| {
            let format_id = f.format_id?;
            Some(FormatStream {
                format_id,
                ext: f.ext.unwrap_or_else(|| "unknown".to_owned()),
                vcodec: f.vcodec,
                acodec: f.acodec,
                width: f.width,
                height: f.height,
                fps: f.fps,
                tbr: f.tbr,
                vbr: f.vbr,
                abr: f.abr,
                filesize: f.filesize,
                filesize_approx: f.filesize_approx,
                format_note: f.format_note,
                protocol: f.protocol,
                dynamic_range: f.dynamic_range,
                audio_channels: f.audio_channels,
                asr: f.asr,
                has_drm: f.has_drm.unwrap_or(false),
            })
        })
        .collect();

    // If every single stream (or the entire item) is marked DRM, surface a clean compliance error.
    let all_formats_drm = !formats.is_empty() && formats.iter().all(|f| f.has_drm);
    if is_drm || all_formats_drm {
        return Err(EngineError::DrmProtected);
    }

    let mut subtitles = Vec::new();
    if let Some(manual) = raw.subtitles {
        for (lang, tracks) in manual {
            if lang == "live_chat" {
                continue;
            }
            let name = tracks.first().and_then(|t| t.name.clone());
            subtitles.push(SubtitleTrack {
                lang,
                name,
                is_auto: false,
            });
        }
    }
    if let Some(auto) = raw.automatic_captions {
        for (lang, tracks) in auto {
            if lang == "live_chat" || subtitles.iter().any(|s| s.lang == lang) {
                continue;
            }
            let name = tracks.first().and_then(|t| t.name.clone());
            subtitles.push(SubtitleTrack {
                lang,
                name,
                is_auto: true,
            });
        }
    }

    let chapters: Vec<Chapter> = raw
        .chapters
        .unwrap_or_default()
        .into_iter()
        .map(|c| Chapter {
            start_time: c.start_time.unwrap_or(0.0),
            end_time: c.end_time.unwrap_or(0.0),
            title: c.title.unwrap_or_default(),
        })
        .collect();

    let info = MediaInfo {
        id: raw.id.unwrap_or_default(),
        title: raw.title.unwrap_or_else(|| "Untitled Media".to_owned()),
        webpage_url: raw
            .webpage_url
            .or(raw.original_url)
            .unwrap_or_else(|| fallback_url.to_owned()),
        uploader: raw.uploader,
        channel: raw.channel,
        duration_secs: raw.duration,
        thumbnail_url,
        extractor: raw.extractor_key.or(raw.extractor),
        is_live: raw.is_live.unwrap_or(false),
        has_drm: false,
        formats,
        subtitles,
        chapters,
    };

    Ok(MediaProbe::Single(info))
}

/// Probes a public URL using `yt-dlp --dump-single-json --no-warnings`.
pub async fn probe_url(
    ytdlp_path: &Path,
    ffmpeg_path: Option<&Path>,
    raw_url: &str,
) -> Result<MediaProbe, EngineError> {
    let url = validate_media_url(raw_url)?;

    let mut cmd = Command::new(ytdlp_path);
    cmd.arg("--dump-single-json")
        .arg("--no-warnings")
        .arg("--no-download")
        .arg("--flat-playlist")
        .arg("--encoding")
        .arg("utf-8");

    if let Some(ff) = ffmpeg_path {
        if let Some(parent) = ff.parent() {
            cmd.arg("--ffmpeg-location").arg(parent);
        }
    }

    cmd.arg("--").arg(&url);

    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let output = tokio::time::timeout(std::time::Duration::from_secs(45), cmd.output())
        .await
        .map_err(|_| EngineError::NetworkError("Metadata probe timed out.".to_owned()))??;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(EngineError::from_stderr(output.status.code(), &stderr));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_probe_json(&stdout, &url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_video_json() {
        let sample = r#"{
            "id": "dQw4w9WgXcQ",
            "title": "Architecture Talk",
            "webpage_url": "https://example.com/watch?v=1",
            "channel": "Systems Channel",
            "duration": 212.5,
            "thumbnail": "https://example.com/thumb.jpg",
            "extractor_key": "Example",
            "formats": [
                {"format_id": "248", "ext": "webm", "vcodec": "vp9", "acodec": "none", "width": 1920, "height": 1080, "fps": 30, "filesize": 15000000},
                {"format_id": "251", "ext": "webm", "vcodec": "none", "acodec": "opus", "abr": 160, "filesize": 4000000}
            ],
            "subtitles": {"en": [{"name": "English"}]},
            "chapters": [{"start_time": 0, "end_time": 60, "title": "Intro"}]
        }"#;
        let probe = parse_probe_json(sample, "https://example.com/watch?v=1").unwrap();
        match probe {
            MediaProbe::Single(info) => {
                assert_eq!(info.title, "Architecture Talk");
                assert_eq!(info.display_author(), "Systems Channel");
                assert_eq!(info.formats.len(), 2);
                assert_eq!(info.subtitles.len(), 1);
                assert_eq!(info.chapters.len(), 1);
            }
            _ => panic!("expected single video"),
        }
    }

    #[test]
    fn detects_drm_protected_media() {
        let sample = r#"{
            "id": "locked",
            "title": "Protected Stream",
            "_has_drm": true,
            "formats": []
        }"#;
        let err = parse_probe_json(sample, "https://example.com/locked").unwrap_err();
        assert!(matches!(err, EngineError::DrmProtected));
    }

    #[test]
    fn parses_playlist_json() {
        let sample = r#"{
            "_type": "playlist",
            "id": "pl-1",
            "title": "Rust Lectures",
            "uploader": "Prof",
            "entries": [
                {"id": "1", "title": "Lecture 1", "url": "https://example.com/1", "duration": 600},
                null,
                {"id": "2", "title": "Lecture 2", "url": "https://example.com/2", "duration": 720}
            ]
        }"#;
        let probe = parse_probe_json(sample, "https://example.com/pl").unwrap();
        match probe {
            MediaProbe::Playlist { title, entries, .. } => {
                assert_eq!(title, "Rust Lectures");
                assert_eq!(entries.len(), 2);
                assert_eq!(entries[1].index, 2);
            }
            _ => panic!("expected playlist"),
        }
    }
}
