use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use hyper_core::{
    format_bytes, format_duration, format_eta, format_resolution, format_speed, select_best_streams,
    AppSettings, AudioBitrate, AudioFormat, Container, DecodedThumbnail, DownloadItemSnapshot,
    DownloadOptions, DownloadStatus, FrameRatePreference, HistoryEntry, HistoryStatus, MediaProbe,
    QualityPreset, ThemeMode, UiSnapshot, VideoCodec,
};
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};

use crate::{HistoryItemData, MainWindow, PlaylistItemData, QueueEntryData, QueueItemData};

/// UI-local view state owned exclusively on the Slint event loop thread.
pub struct AppViewState {
    pub initialized: bool,
    pub current_probe: Option<MediaProbe>,
    pub settings: AppSettings,
    pub history_all: Vec<HistoryEntry>,
    pub history_filter: String,
    pub thumbs: HashMap<String, Image>,
    pub output_paths: HashMap<String, PathBuf>,
    pub history_paths: HashMap<String, PathBuf>,
    pub last_queue_thumb_keys: HashMap<String, String>,
    pub expanded_groups: HashSet<String>,
    pub last_snapshot: Option<UiSnapshot>,
}

impl Default for AppViewState {
    fn default() -> Self {
        Self {
            initialized: false,
            current_probe: None,
            settings: AppSettings::default(),
            history_all: Vec::new(),
            history_filter: String::new(),
            thumbs: HashMap::new(),
            output_paths: HashMap::new(),
            history_paths: HashMap::new(),
            last_queue_thumb_keys: HashMap::new(),
            expanded_groups: HashSet::new(),
            last_snapshot: None,
        }
    }
}

pub fn preset_from_index(idx: i32) -> QualityPreset {
    match idx {
        0 => QualityPreset::Best,
        1 => QualityPreset::Uhd4k,
        2 => QualityPreset::Qhd1440,
        3 => QualityPreset::Fhd1080,
        4 => QualityPreset::Hd720,
        5 => QualityPreset::Sd480,
        6 => QualityPreset::AudioOnly,
        _ => QualityPreset::Fhd1080,
    }
}

pub fn preset_to_index(preset: QualityPreset) -> i32 {
    match preset {
        QualityPreset::Best => 0,
        QualityPreset::Uhd4k => 1,
        QualityPreset::Qhd1440 => 2,
        QualityPreset::Fhd1080 => 3,
        QualityPreset::Hd720 => 4,
        QualityPreset::Sd480 => 5,
        QualityPreset::AudioOnly => 6,
    }
}

pub fn container_from_index(idx: i32) -> Container {
    match idx {
        1 => Container::Mp4,
        2 => Container::Mkv,
        3 => Container::Webm,
        _ => Container::Auto,
    }
}

pub fn container_to_index(c: Container) -> i32 {
    match c {
        Container::Auto => 0,
        Container::Mp4 => 1,
        Container::Mkv => 2,
        Container::Webm => 3,
    }
}

pub fn video_codec_from_index(idx: i32) -> VideoCodec {
    match idx {
        1 => VideoCodec::Av1,
        2 => VideoCodec::Vp9,
        3 => VideoCodec::H264,
        _ => VideoCodec::Auto,
    }
}

pub fn fps_from_index(idx: i32) -> FrameRatePreference {
    match idx {
        1 => FrameRatePreference::Fps60,
        2 => FrameRatePreference::Fps30,
        _ => FrameRatePreference::Any,
    }
}

pub fn audio_format_from_index(idx: i32) -> AudioFormat {
    match idx {
        1 => AudioFormat::Opus,
        2 => AudioFormat::M4a,
        3 => AudioFormat::Mp3,
        4 => AudioFormat::Flac,
        _ => AudioFormat::Auto,
    }
}

pub fn audio_bitrate_from_index(idx: i32) -> AudioBitrate {
    match idx {
        1 => AudioBitrate::K320,
        2 => AudioBitrate::K256,
        3 => AudioBitrate::K192,
        4 => AudioBitrate::K128,
        _ => AudioBitrate::Best,
    }
}

pub fn read_download_options(win: &MainWindow, state: &AppViewState) -> DownloadOptions {
    let range_raw = win.get_playlist_range().to_string();
    let playlist_range = if range_raw.trim().is_empty() {
        None
    } else {
        Some(range_raw.trim().to_owned())
    };
    DownloadOptions {
        preset: preset_from_index(win.get_preset_index()),
        video_codec: video_codec_from_index(win.get_video_codec_index()),
        frame_rate: fps_from_index(win.get_fps_index()),
        container: container_from_index(win.get_container_index()),
        audio_format: audio_format_from_index(win.get_audio_format_index()),
        audio_bitrate: audio_bitrate_from_index(win.get_audio_bitrate_index()),
        embed_thumbnail: win.get_embed_thumbnail(),
        embed_chapters: win.get_embed_chapters(),
        download_subtitles: win.get_download_subtitles(),
        embed_subtitles: win.get_embed_subtitles(),
        subtitle_lang: win.get_subtitle_lang().to_string(),
        playlist_range,
        output_dir: state.settings.download_dir.clone(),
        filename_template: "%(title)s [%(id)s].%(ext)s".to_owned(),
    }
}

pub fn refresh_stream_preview(win: &MainWindow, state: &AppViewState) {
    let Some(probe) = &state.current_probe else {
        win.set_selected_summary(SharedString::default());
        win.set_estimated_size_text("—".into());
        win.set_fallback_codec_used(false);
        return;
    };
    let opts = read_download_options(win, state);
    match probe {
        MediaProbe::Single(info) => {
            let sel = select_best_streams(info, &opts);
            win.set_selected_summary(sel.summary_label.into());
            win.set_estimated_size_text(
                sel.estimated_bytes
                    .map(format_bytes)
                    .unwrap_or_else(|| "—".to_owned())
                    .into(),
            );
            win.set_fallback_codec_used(sel.used_fallback_codec);
        }
        MediaProbe::Playlist { entries, .. } => {
            let label = format!(
                "{} · {} · {} items",
                opts.preset.label(),
                opts.container.label(),
                entries.len()
            );
            win.set_selected_summary(label.into());
            win.set_estimated_size_text("Varies".into());
            win.set_fallback_codec_used(false);
        }
    }
}

pub fn apply_probe_to_window(win: &MainWindow, state: &mut AppViewState, probe: MediaProbe) {
    win.set_probing(false);
    win.set_has_probe_error(false);
    win.set_has_probe(true);
    win.set_probe_title(probe.title().into());
    win.set_probe_author(probe.uploader().unwrap_or("Unknown creator").into());
    win.set_probe_source(probe.extractor().unwrap_or("Web").into());

    match &probe {
        MediaProbe::Single(info) => {
            win.set_probe_is_playlist(false);
            win.set_probe_duration(
                info.duration_secs
                    .map(format_duration)
                    .unwrap_or_default()
                    .into(),
            );
            win.set_probe_resolution_badge(
                info.max_height()
                    .map(|h| format_resolution(h, None))
                    .unwrap_or_default()
                    .into(),
            );
            win.set_probe_chapter_count(info.chapters.len() as i32);
            win.set_probe_subtitle_count(info.subtitles.len() as i32);
            win.set_probe_playlist_count(0);
            win.set_playlist_entries(ModelRc::default());
        }
        MediaProbe::Playlist { entries, .. } => {
            win.set_probe_is_playlist(true);
            win.set_probe_duration(SharedString::default());
            win.set_probe_resolution_badge(SharedString::default());
            win.set_probe_chapter_count(0);
            win.set_probe_subtitle_count(0);
            win.set_probe_playlist_count(entries.len() as i32);
            let rows: Vec<PlaylistItemData> = entries
                .iter()
                .take(40)
                .map(|e| PlaylistItemData {
                    index: e.index as i32,
                    title: e.title.clone().into(),
                    duration: e
                        .duration_secs
                        .map(format_duration)
                        .unwrap_or_default()
                        .into(),
                    uploader: e.uploader.clone().unwrap_or_default().into(),
                })
                .collect();
            win.set_playlist_entries(ModelRc::from(Rc::new(VecModel::from(rows))));
        }
    }

    if let Some(img) = state.thumbs.get("probe") {
        win.set_probe_thumb(img.clone());
        win.set_probe_has_thumb(true);
    } else {
        win.set_probe_has_thumb(false);
    }

    state.current_probe = Some(probe);
    refresh_stream_preview(win, state);
}

pub fn apply_decoded_thumbnail(win: &MainWindow, state: &mut AppViewState, thumb: DecodedThumbnail) {
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        &thumb.rgba,
        thumb.width,
        thumb.height,
    );
    let image = Image::from_rgba8(buffer);
    if thumb.key == "probe" {
        win.set_probe_thumb(image.clone());
        win.set_probe_has_thumb(true);
    }
    state.thumbs.insert(thumb.key, image);
}

pub fn apply_snapshot(
    win: &MainWindow,
    state: &mut AppViewState,
    snap: UiSnapshot,
) -> Vec<(String, String)> {
    // Track newly discovered thumbnail URLs to fetch lazily.
    let mut thumbs_to_fetch = Vec::new();

    // Update settings mirror (sync Fetch defaults on initial load only).
    let first_sync = !state.initialized;
    state.initialized = true;
    state.settings = snap.settings.clone();
    let dark = snap.settings.theme_mode == ThemeMode::Dark;
    win.set_settings_dark_mode(dark);
    win.global::<crate::Palette>().set_dark(dark);
    win.set_download_dir_display(snap.settings.download_dir.to_string_lossy().to_string().into());
    win.set_settings_max_concurrent(snap.settings.max_concurrent_downloads as i32);
    win.set_settings_default_preset(preset_to_index(snap.settings.default_preset));
    win.set_settings_default_container(container_to_index(snap.settings.default_container));
    win.set_settings_embed_thumb(snap.settings.default_embed_thumbnail);
    win.set_settings_embed_chapters(snap.settings.default_embed_chapters);
    win.set_settings_embed_subs(snap.settings.default_embed_subtitles);
    if first_sync {
        win.set_preset_index(preset_to_index(snap.settings.default_preset));
        win.set_container_index(container_to_index(snap.settings.default_container));
        win.set_embed_thumbnail(snap.settings.default_embed_thumbnail);
        win.set_embed_chapters(snap.settings.default_embed_chapters);
    }

    // Engine tool status
    if let Some(yt) = &snap.engine.ytdlp {
        win.set_ytdlp_ready(yt.available);
        win.set_ytdlp_version(yt.version.as_deref().unwrap_or("Ready").into());
        win.set_ytdlp_path_display(
            yt.path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default()
                .into(),
        );
    }
    if let Some(ff) = &snap.engine.ffmpeg {
        win.set_ffmpeg_ready(ff.available);
        win.set_ffmpeg_version(ff.version.as_deref().unwrap_or("Ready").into());
        win.set_ffmpeg_path_display(
            ff.path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default()
                .into(),
        );
    }

    // Queue items (grouped for playlists)
    win.set_active_download_count(snap.active_count as i32);
    win.set_aggregate_speed_text(format_speed(snap.aggregate_speed_bps).into());

    state.output_paths.clear();
    for item in &snap.queue {
        let id_str = item.id.as_str().to_owned();
        if let Some(p) = &item.output_path {
            state.output_paths.insert(id_str.clone(), p.clone());
        }
        if let Some(url) = &item.thumbnail_url {
            let thumb_key = format!("job:{id_str}");
            if !state.thumbs.contains_key(&thumb_key)
                && state.last_queue_thumb_keys.get(&id_str).map(String::as_str)
                    != Some(url.as_str())
            {
                state
                    .last_queue_thumb_keys
                    .insert(id_str.clone(), url.clone());
                thumbs_to_fetch.push((thumb_key, url.clone()));
            }
        }
    }

    state.last_snapshot = Some(snap.clone());
    rebuild_queue_model(win, state);

    // History items
    state.history_all = snap.history;
    rebuild_history_model(win, state);

    thumbs_to_fetch
}

/// Rebuilds the Slint queue model, collapsing playlist items sharing the same `group.id` into one expandable row.
pub fn rebuild_queue_model(win: &MainWindow, state: &AppViewState) {
    let Some(snap) = &state.last_snapshot else {
        win.set_queue_items(ModelRc::default());
        win.set_queue_total_count(0);
        return;
    };

    let mut entries: Vec<QueueEntryData> = Vec::new();
    let mut group_positions: HashMap<String, usize> = HashMap::new();
    let mut group_items: HashMap<String, Vec<&DownloadItemSnapshot>> = HashMap::new();
    let mut group_titles: HashMap<String, String> = HashMap::new();

    // First pass: preserve top-level order and bucket playlist items by group_id.
    enum Slot<'a> {
        Single(&'a DownloadItemSnapshot),
        Group(String),
    }
    let mut slots: Vec<Slot<'_>> = Vec::new();

    for item in &snap.queue {
        if let Some(g) = &item.group {
            if !group_positions.contains_key(&g.id) {
                group_positions.insert(g.id.clone(), slots.len());
                group_titles.insert(g.id.clone(), g.title.clone());
                slots.push(Slot::Group(g.id.clone()));
            }
            group_items.entry(g.id.clone()).or_default().push(item);
        } else {
            slots.push(Slot::Single(item));
        }
    }

    for slot in slots {
        match slot {
            Slot::Single(item) => {
                let thumb = state.thumbs.get(&format!("job:{}", item.id.as_str()));
                let q = map_queue_item(item, thumb);
                entries.push(QueueEntryData {
                    is_group: false,
                    key: q.id.clone(),
                    title: q.title,
                    subtitle: format!("{} · {}", item.uploader, item.format_label).into(),
                    status_label: q.status_label,
                    status_kind: q.status_kind,
                    progress: q.progress,
                    percent_text: q.percent_text,
                    speed_text: q.speed_text,
                    eta_text: q.eta_text,
                    bytes_text: q.bytes_text,
                    error_message: q.error_message,
                    total_count: 1,
                    completed_count: if item.status == DownloadStatus::Completed { 1 } else { 0 },
                    expanded: false,
                    can_pause: q.can_pause,
                    can_resume: q.can_resume,
                    can_retry: q.can_retry,
                    can_cancel: q.can_cancel,
                    can_reveal: q.can_reveal,
                    has_thumb: q.has_thumb,
                    thumb: q.thumb,
                    children: ModelRc::default(),
                });
            }
            Slot::Group(gid) => {
                let Some(mut members) = group_items.remove(&gid) else { continue };
                members.sort_by_key(|m| m.group.as_ref().map(|g| g.item_index).unwrap_or(0));

                let total = members.len();
                let mut completed = 0usize;
                let mut active = 0usize;
                let mut paused = 0usize;
                let mut failed = 0usize;
                let mut cancelled = 0usize;
                let mut queued = 0usize;
                let mut sum_pct = 0.0f32;
                let mut total_speed = 0.0f64;
                let mut first_thumb: Option<&Image> = None;

                let child_rows: Vec<QueueItemData> = members
                    .iter()
                    .map(|m| {
                        match m.status {
                            DownloadStatus::Completed => {
                                completed += 1;
                                sum_pct += 100.0;
                            }
                            DownloadStatus::Probing
                            | DownloadStatus::Downloading
                            | DownloadStatus::PostProcessing { .. } => {
                                active += 1;
                                sum_pct += m.progress.percent.clamp(0.0, 100.0);
                            }
                            DownloadStatus::Paused => {
                                paused += 1;
                                sum_pct += m.progress.percent.clamp(0.0, 100.0);
                            }
                            DownloadStatus::Failed { .. } => {
                                failed += 1;
                                sum_pct += m.progress.percent.clamp(0.0, 100.0);
                            }
                            DownloadStatus::Cancelled => {
                                cancelled += 1;
                            }
                            DownloadStatus::Queued => {
                                queued += 1;
                            }
                        }
                        if let Some(spd) = m.progress.speed_bytes_per_sec {
                            total_speed += spd;
                        }
                        let t = state.thumbs.get(&format!("job:{}", m.id.as_str()));
                        if first_thumb.is_none() && t.is_some() {
                            first_thumb = t;
                        }
                        map_queue_item(m, t)
                    })
                    .collect();

                let avg_pct = if total > 0 {
                    (sum_pct / total as f32).clamp(0.0, 100.0)
                } else {
                    0.0
                };

                let (status_label, status_kind) = if active > 0 {
                    ("Downloading", "active")
                } else if queued > 0 {
                    ("Queued", "queued")
                } else if completed == total {
                    ("Completed", "completed")
                } else if paused > 0 {
                    ("Paused", "paused")
                } else if failed > 0 {
                    ("Needs attention", "failed")
                } else if cancelled == total {
                    ("Cancelled", "cancelled")
                } else {
                    ("Completed", "completed")
                };

                let title = group_titles
                    .remove(&gid)
                    .unwrap_or_else(|| "Playlist".to_owned());
                let format_label = members
                    .first()
                    .map(|m| m.format_label.as_str())
                    .unwrap_or("");
                let subtitle = format!(
                    "Playlist · {completed} of {total} completed{}",
                    if format_label.is_empty() {
                        String::new()
                    } else {
                        format!(" · {format_label}")
                    }
                );

                let can_pause = active > 0 || queued > 0;
                let can_resume = paused > 0 || failed > 0 || cancelled > 0;
                let can_cancel = active > 0 || queued > 0 || paused > 0;
                let expanded = state.expanded_groups.contains(&gid);

                entries.push(QueueEntryData {
                    is_group: true,
                    key: gid.into(),
                    title: title.into(),
                    subtitle: subtitle.into(),
                    status_label: status_label.into(),
                    status_kind: status_kind.into(),
                    progress: avg_pct / 100.0,
                    percent_text: format!("{avg_pct:.0}%").into(),
                    speed_text: if total_speed > 0.0 {
                        format_speed(total_speed).into()
                    } else {
                        SharedString::default()
                    },
                    eta_text: SharedString::default(),
                    bytes_text: format!("{completed}/{total}").into(),
                    error_message: if failed > 0 && active == 0 {
                        format!("{failed} item(s) failed — expand to retry").into()
                    } else {
                        SharedString::default()
                    },
                    total_count: total as i32,
                    completed_count: completed as i32,
                    expanded,
                    can_pause,
                    can_resume,
                    can_retry: false,
                    can_cancel,
                    can_reveal: false,
                    has_thumb: first_thumb.is_some(),
                    thumb: first_thumb.cloned().unwrap_or_default(),
                    children: ModelRc::from(Rc::new(VecModel::from(child_rows))),
                });
            }
        }
    }

    win.set_queue_total_count(snap.queue.len() as i32);
    win.set_queue_items(ModelRc::from(Rc::new(VecModel::from(entries))));
}

pub fn rebuild_history_model(win: &MainWindow, state: &mut AppViewState) {
    let query = state.history_filter.trim().to_ascii_lowercase();
    state.history_paths.clear();
    let rows: Vec<HistoryItemData> = state
        .history_all
        .iter()
        .filter(|h| {
            if query.is_empty() {
                return true;
            }
            h.title.to_ascii_lowercase().contains(&query)
                || h.uploader.to_ascii_lowercase().contains(&query)
                || h.format_label.to_ascii_lowercase().contains(&query)
        })
        .map(|h| {
            if let Some(p) = &h.output_path {
                state.history_paths.insert(h.id.clone(), p.clone());
            }
            let can_open = h.status == HistoryStatus::Completed && h.output_path.is_some();
            HistoryItemData {
                id: h.id.clone().into(),
                url: h.url.clone().into(),
                title: h.title.clone().into(),
                uploader: h.uploader.clone().into(),
                format_label: h.format_label.clone().into(),
                size_text: h
                    .file_size_bytes
                    .map(format_bytes)
                    .unwrap_or_else(|| "—".to_owned())
                    .into(),
                timestamp_text: h.completed_at.format("%b %d, %H:%M").to_string().into(),
                is_completed: h.status == HistoryStatus::Completed,
                error_message: h.error_message.clone().unwrap_or_default().into(),
                can_open,
            }
        })
        .collect();
    win.set_history_items(ModelRc::from(Rc::new(VecModel::from(rows))));
}

fn map_queue_item(item: &DownloadItemSnapshot, thumb: Option<&Image>) -> QueueItemData {
    let status_kind = match &item.status {
        DownloadStatus::Queued => "queued",
        DownloadStatus::Probing | DownloadStatus::Downloading => "active",
        DownloadStatus::PostProcessing { .. } => "post",
        DownloadStatus::Paused => "paused",
        DownloadStatus::Completed => "completed",
        DownloadStatus::Failed { .. } => "failed",
        DownloadStatus::Cancelled => "cancelled",
    };

    let bytes_text = match (item.progress.downloaded_bytes, item.progress.total_bytes.or(item.estimated_bytes)) {
        (Some(dl), Some(tot)) if tot > 0 => format!("{} / {}", format_bytes(dl), format_bytes(tot)),
        (Some(dl), _) => format_bytes(dl),
        (None, Some(tot)) => format!("~{}", format_bytes(tot)),
        _ => String::new(),
    };

    let speed_text = item
        .progress
        .speed_bytes_per_sec
        .map(format_speed)
        .unwrap_or_default();
    let eta_text = item.progress.eta_secs.map(format_eta).unwrap_or_default();

    let can_pause = matches!(
        item.status,
        DownloadStatus::Queued | DownloadStatus::Probing | DownloadStatus::Downloading
    );
    let can_resume = matches!(item.status, DownloadStatus::Paused);
    let can_retry = matches!(
        item.status,
        DownloadStatus::Failed { .. } | DownloadStatus::Cancelled
    );
    let can_cancel = item.status.is_active() || matches!(item.status, DownloadStatus::Queued);
    let can_reveal = item.status == DownloadStatus::Completed && item.output_path.is_some();

    QueueItemData {
        id: item.id.as_str().into(),
        item_index: item
            .group
            .as_ref()
            .map(|g| g.item_index as i32)
            .unwrap_or(0),
        title: item.title.clone().into(),
        uploader: item.uploader.clone().into(),
        format_label: item.format_label.clone().into(),
        status_label: item.status.label().into(),
        status_kind: status_kind.into(),
        progress: (item.progress.percent / 100.0).clamp(0.0, 1.0),
        percent_text: format!("{:.0}%", item.progress.percent).into(),
        speed_text: speed_text.into(),
        eta_text: eta_text.into(),
        bytes_text: bytes_text.into(),
        error_message: item.error_message.clone().unwrap_or_default().into(),
        can_pause,
        can_resume,
        can_retry,
        can_cancel,
        can_reveal,
        has_thumb: thumb.is_some(),
        thumb: thumb.cloned().unwrap_or_default(),
    }
}
