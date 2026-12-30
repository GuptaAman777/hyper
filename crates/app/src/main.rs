#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod viewmodel;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use hyper_core::{
    parse_playlist_indices, validate_media_url, validate_playlist_range, AppEvent, DownloadId,
    MediaProbe, ThemeMode, UiCommand,
};
use hyper_engine::EngineManager;
use hyper_storage::{default_db_path, Repository};
use slint::{ComponentHandle, Timer, TimerMode};
use tracing::info;

use crate::viewmodel::{
    apply_decoded_thumbnail, apply_probe_to_window, apply_snapshot, container_from_index,
    preset_from_index, read_download_options, rebuild_history_model, rebuild_queue_model,
    refresh_stream_preview, AppViewState,
};

slint::include_modules!();

fn reveal_in_file_manager(path: &Path) {
    let target = if path.is_file() {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    let _ = open::that_detached(target);
}

fn show_toast(win: &MainWindow, timer: &Timer, message: String, is_error: bool) {
    win.set_toast_message(message.into());
    win.set_toast_is_error(is_error);
    win.set_toast_visible(true);
    let weak = win.as_weak();
    timer.start(TimerMode::SingleShot, Duration::from_secs(4), move || {
        if let Some(w) = weak.upgrade() {
            w.set_toast_visible(false);
        }
    });
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("hyper-engine")
        .build()?;

    let db_path = default_db_path();
    info!("Opening Hyper storage at {}", db_path.display());
    let repo = Repository::open(&db_path)?;

    let (engine, mut event_rx) = EngineManager::spawn(repo, runtime.handle());

    let main_window = MainWindow::new()?;
    let view_state = Rc::new(RefCell::new(AppViewState::default()));
    let toast_timer = Rc::new(Timer::default());

    // Bind UI -> Core callbacks over the bounded mpsc command channel.
    {
        let weak = main_window.as_weak();
        let timer = toast_timer.clone();
        main_window.on_paste_url(move || {
            let Some(win) = weak.upgrade() else { return };
            match arboard::Clipboard::new().and_then(|mut cb| cb.get_text()) {
                Ok(text) => {
                    let trimmed = text.trim().to_owned();
                    win.set_url_input(trimmed.into());
                }
                Err(_) => show_toast(&win, &timer, "Clipboard is empty".to_owned(), false),
            }
        });
    }

    {
        let weak = main_window.as_weak();
        let engine = engine.clone();
        main_window.on_probe_url(move |raw| {
            let Some(win) = weak.upgrade() else { return };
            match validate_media_url(raw.as_str()) {
                Ok(url) => {
                    win.set_has_probe_error(false);
                    win.set_probing(true);
                    engine.send(UiCommand::ProbeUrl { url });
                }
                Err(err) => {
                    win.set_has_probe_error(true);
                    win.set_probe_error_title("Invalid Link".into());
                    win.set_probe_error_message(err.user_message().into());
                }
            }
        });
    }

    {
        let weak = main_window.as_weak();
        let state = view_state.clone();
        main_window.on_clear_probe(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.current_probe = None;
            st.thumbs.remove("probe");
            win.set_has_probe(false);
            win.set_probe_has_thumb(false);
            win.set_has_probe_error(false);
            win.set_url_input("".into());
            win.set_playlist_range("".into());
        });
    }

    {
        let weak = main_window.as_weak();
        main_window.on_dismiss_probe_error(move || {
            if let Some(win) = weak.upgrade() {
                win.set_has_probe_error(false);
            }
        });
    }

    {
        let weak = main_window.as_weak();
        let state = view_state.clone();
        main_window.on_options_changed(move || {
            if let Some(win) = weak.upgrade() {
                refresh_stream_preview(&win, &state.borrow());
            }
        });
    }

    {
        let weak = main_window.as_weak();
        let state = view_state.clone();
        let engine = engine.clone();
        main_window.on_browse_download_dir(move || {
            let Some(win) = weak.upgrade() else { return };
            let current = state.borrow().settings.download_dir.clone();
            if let Some(folder) = rfd::FileDialog::new().set_directory(current).pick_folder() {
                let mut st = state.borrow_mut();
                st.settings.download_dir = folder.clone();
                let updated = st.settings.clone();
                drop(st);
                win.set_download_dir_display(folder.to_string_lossy().to_string().into());
                engine.send(UiCommand::UpdateSettings { settings: updated });
            }
        });
    }

    {
        let weak = main_window.as_weak();
        let state = view_state.clone();
        let engine = engine.clone();
        let timer = toast_timer.clone();
        main_window.on_start_download(move || {
            let Some(win) = weak.upgrade() else { return };
            let st = state.borrow();
            let Some(probe) = st.current_probe.clone() else {
                return;
            };
            let mut opts = read_download_options(&win, &st);
            drop(st);

            if let Some(range) = opts.playlist_range.as_deref() {
                match validate_playlist_range(range) {
                    Ok(valid) => opts.playlist_range = valid,
                    Err(err) => {
                        show_toast(&win, &timer, err.user_message(), true);
                        return;
                    }
                }
            }

            match probe {
                MediaProbe::Single(ref info) => {
                    let sel = hyper_core::select_best_streams(info, &opts);
                    engine.send(UiCommand::EnqueueDownload {
                        url: info.webpage_url.clone(),
                        title: info.title.clone(),
                        uploader: info.display_author().to_owned(),
                        thumbnail_url: info.thumbnail_url.clone(),
                        duration_secs: info.duration_secs,
                        options: opts,
                        format_label: sel.summary_label,
                        estimated_bytes: sel.estimated_bytes,
                    });
                }
                MediaProbe::Playlist {
                    ref title,
                    ref uploader,
                    ref thumbnail_url,
                    ref entries,
                    ..
                } => {
                    let selected_indices =
                        match parse_playlist_indices(opts.playlist_range.as_deref(), entries.len())
                        {
                            Ok(list) => list,
                            Err(err) => {
                                show_toast(&win, &timer, err.user_message(), true);
                                return;
                            }
                        };
                    let selected_entries: Vec<_> = entries
                        .iter()
                        .filter(|e| selected_indices.contains(&e.index))
                        .cloned()
                        .collect();
                    if selected_entries.is_empty() {
                        show_toast(
                            &win,
                            &timer,
                            "No playlist items matched that range.".to_owned(),
                            true,
                        );
                        return;
                    }
                    let format_label = format!(
                        "{} · {}",
                        opts.preset.label(),
                        opts.container.label()
                    );
                    engine.send(UiCommand::EnqueuePlaylist {
                        group_title: title.clone(),
                        uploader: uploader.clone().unwrap_or_else(|| "Playlist".to_owned()),
                        thumbnail_url: thumbnail_url.clone(),
                        entries: selected_entries,
                        options: opts,
                        format_label,
                    });
                }
            }
            win.set_active_tab(1);
        });
    }

    // Queue callbacks
    {
        let e = engine.clone();
        main_window.on_pause_job(move |id| {
            e.send(UiCommand::PauseDownload {
                id: DownloadId(id.to_string()),
            });
        });
    }
    {
        let e = engine.clone();
        main_window.on_resume_job(move |id| {
            e.send(UiCommand::ResumeDownload {
                id: DownloadId(id.to_string()),
            });
        });
    }
    {
        let e = engine.clone();
        main_window.on_retry_job(move |id| {
            e.send(UiCommand::RetryDownload {
                id: DownloadId(id.to_string()),
            });
        });
    }
    {
        let e = engine.clone();
        main_window.on_cancel_job(move |id| {
            e.send(UiCommand::CancelDownload {
                id: DownloadId(id.to_string()),
            });
        });
    }
    {
        let e = engine.clone();
        main_window.on_remove_job(move |id| {
            e.send(UiCommand::RemoveDownload {
                id: DownloadId(id.to_string()),
            });
        });
    }
    {
        let st = view_state.clone();
        main_window.on_reveal_job(move |id| {
            if let Some(p) = st.borrow().output_paths.get(id.as_str()) {
                reveal_in_file_manager(p);
            }
        });
    }
    {
        let e = engine.clone();
        main_window.on_pause_all(move || e.send(UiCommand::PauseAll));
    }
    {
        let e = engine.clone();
        main_window.on_resume_all(move || e.send(UiCommand::ResumeAll));
    }
    {
        let e = engine.clone();
        main_window.on_clear_finished(move || e.send(UiCommand::ClearFinished));
    }

    // Playlist group callbacks
    {
        let weak = main_window.as_weak();
        let st = view_state.clone();
        main_window.on_toggle_group_expanded(move |gid| {
            let Some(win) = weak.upgrade() else { return };
            let mut state = st.borrow_mut();
            let key = gid.to_string();
            if !state.expanded_groups.remove(&key) {
                state.expanded_groups.insert(key);
            }
            rebuild_queue_model(&win, &state);
        });
    }
    {
        let e = engine.clone();
        main_window.on_pause_group(move |gid| {
            e.send(UiCommand::PauseGroup {
                group_id: gid.to_string(),
            });
        });
    }
    {
        let e = engine.clone();
        main_window.on_resume_group(move |gid| {
            e.send(UiCommand::ResumeGroup {
                group_id: gid.to_string(),
            });
        });
    }
    {
        let e = engine.clone();
        main_window.on_cancel_group(move |gid| {
            e.send(UiCommand::CancelGroup {
                group_id: gid.to_string(),
            });
        });
    }
    {
        let e = engine.clone();
        main_window.on_remove_group(move |gid| {
            e.send(UiCommand::RemoveGroup {
                group_id: gid.to_string(),
            });
        });
    }

    // History callbacks
    {
        let weak = main_window.as_weak();
        let st = view_state.clone();
        main_window.on_history_filter_changed(move |query| {
            let Some(win) = weak.upgrade() else { return };
            let mut state = st.borrow_mut();
            state.history_filter = query.to_string();
            rebuild_history_model(&win, &mut state);
        });
    }
    {
        let st = view_state.clone();
        main_window.on_open_history_item(move |id| {
            if let Some(p) = st.borrow().history_paths.get(id.as_str()) {
                let _ = open::that_detached(p);
            }
        });
    }
    {
        let st = view_state.clone();
        main_window.on_reveal_history_item(move |id| {
            if let Some(p) = st.borrow().history_paths.get(id.as_str()) {
                reveal_in_file_manager(p);
            }
        });
    }
    {
        let weak = main_window.as_weak();
        let e = engine.clone();
        main_window.on_redownload_history_item(move |url| {
            let Some(win) = weak.upgrade() else { return };
            win.set_active_tab(0);
            win.set_url_input(url.clone());
            win.set_probing(true);
            win.set_has_probe_error(false);
            e.send(UiCommand::ProbeUrl {
                url: url.to_string(),
            });
        });
    }
    {
        let e = engine.clone();
        main_window.on_delete_history_item(move |id| {
            e.send(UiCommand::DeleteHistoryEntry { id: id.to_string() });
        });
    }
    {
        let e = engine.clone();
        main_window.on_clear_history(move || e.send(UiCommand::ClearHistory));
    }

    // Settings callbacks
    {
        let weak = main_window.as_weak();
        let st = view_state.clone();
        let e = engine.clone();
        main_window.on_save_settings(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut state = st.borrow_mut();
            state.settings.max_concurrent_downloads =
                win.get_settings_max_concurrent().clamp(1, 8) as u32;
            state.settings.default_preset = preset_from_index(win.get_settings_default_preset());
            state.settings.default_container =
                container_from_index(win.get_settings_default_container());
            state.settings.default_embed_thumbnail = win.get_settings_embed_thumb();
            state.settings.default_embed_chapters = win.get_settings_embed_chapters();
            state.settings.default_embed_subtitles = win.get_settings_embed_subs();
            let updated = state.settings.clone();
            drop(state);
            e.send(UiCommand::UpdateSettings { settings: updated });
        });
    }
    {
        let st = view_state.clone();
        let e = engine.clone();
        main_window.on_toggle_theme(move |dark| {
            let mut state = st.borrow_mut();
            state.settings.theme_mode = if dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
            let updated = state.settings.clone();
            drop(state);
            e.send(UiCommand::UpdateSettings { settings: updated });
        });
    }
    {
        let st = view_state.clone();
        let e = engine.clone();
        main_window.on_browse_ytdlp(move || {
            if let Some(path) = rfd::FileDialog::new().pick_file() {
                let mut state = st.borrow_mut();
                state.settings.ytdlp_path = Some(path);
                let updated = state.settings.clone();
                drop(state);
                e.send(UiCommand::UpdateSettings { settings: updated });
            }
        });
    }
    {
        let st = view_state.clone();
        let e = engine.clone();
        main_window.on_browse_ffmpeg(move || {
            if let Some(path) = rfd::FileDialog::new().pick_file() {
                let mut state = st.borrow_mut();
                state.settings.ffmpeg_path = Some(path);
                let updated = state.settings.clone();
                drop(state);
                e.send(UiCommand::UpdateSettings { settings: updated });
            }
        });
    }
    {
        let st = view_state.clone();
        let e = engine.clone();
        main_window.on_reset_tool_paths(move || {
            let mut state = st.borrow_mut();
            state.settings.ytdlp_path = None;
            state.settings.ffmpeg_path = None;
            let updated = state.settings.clone();
            drop(state);
            e.send(UiCommand::UpdateSettings { settings: updated });
        });
    }
    {
        let e = engine.clone();
        main_window.on_recheck_tools(move || e.send(UiCommand::RecheckTools));
    }

    // Bridge Core -> UI events via invoke_from_event_loop without ever blocking the UI thread.
    let weak_loop = main_window.as_weak();
    let engine_thumbs = engine.clone();
    runtime.spawn(async move {
        while let Some(event) = event_rx.recv().await {
            let weak = weak_loop.clone();
            let eng = engine_thumbs.clone();
            // Dispatch onto Slint main thread.
            let state_clone_hack = event;
            let _ = slint::invoke_from_event_loop(move || {
                let Some(_win) = weak.upgrade() else { return };
                // Handled via thread-local registry below.
                EVENT_QUEUE.with(|q| q.borrow_mut().push(state_clone_hack));
                let _ = eng;
            });
        }
    });

    // Drain event queue cleanly on a lightweight 16ms UI timer (60 Hz max cap).
    let drain_timer = Timer::default();
    let weak_drain = main_window.as_weak();
    let state_drain = view_state.clone();
    let engine_drain = engine.clone();
    let toast_drain = toast_timer.clone();
    drain_timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
        let Some(win) = weak_drain.upgrade() else {
            return;
        };
        let events: Vec<AppEvent> = EVENT_QUEUE.with(|q| q.borrow_mut().drain(..).collect());
        if events.is_empty() {
            return;
        }
        let mut st = state_drain.borrow_mut();
        for event in events {
            match event {
                AppEvent::Snapshot(snap) => {
                    let to_fetch = apply_snapshot(&win, &mut st, snap);
                    for (key, url) in to_fetch {
                        engine_drain.send(UiCommand::FetchThumbnail { key, url });
                    }
                }
                AppEvent::ProbeStarted { .. } => {
                    win.set_probing(true);
                    win.set_has_probe_error(false);
                }
                AppEvent::ProbeSucceeded { probe } => {
                    let thumb_url = probe.thumbnail_url().map(str::to_owned);
                    st.thumbs.remove("probe");
                    apply_probe_to_window(&win, &mut st, probe);
                    if let Some(url) = thumb_url {
                        engine_drain.send(UiCommand::FetchThumbnail {
                            key: "probe".to_owned(),
                            url,
                        });
                    }
                }
                AppEvent::ProbeFailed { kind, message, .. } => {
                    win.set_probing(false);
                    win.set_has_probe(false);
                    win.set_has_probe_error(true);
                    win.set_probe_error_title(kind.label().into());
                    win.set_probe_error_message(message.into());
                }
                AppEvent::ThumbnailReady(thumb) => {
                    apply_decoded_thumbnail(&win, &mut st, thumb);
                }
                AppEvent::Toast { message, is_error } => {
                    show_toast(&win, &toast_drain, message, is_error);
                }
            }
        }
    });

    main_window.run()?;

    engine.send(UiCommand::Shutdown);
    runtime.shutdown_timeout(Duration::from_secs(2));
    Ok(())
}

thread_local! {
    static EVENT_QUEUE: RefCell<Vec<AppEvent>> = const { RefCell::new(Vec::new()) };
}
