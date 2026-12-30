use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use hyper_core::{
    AppEvent, AppSettings, DecodedThumbnail, DownloadId, DownloadItemSnapshot, DownloadJob,
    DownloadProgress, DownloadStatus, EngineStatus, HistoryEntry, HistoryStatus,
    PlaylistGroupMeta, UiCommand, UiSnapshot,
};
use hyper_storage::Repository;
use tokio::sync::{mpsc, Mutex, Semaphore};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use crate::error::EngineError;
use crate::locator::{discover_engine_status, resolve_binary, BinaryKind};
use crate::probe::probe_url;
use crate::progress::ProgressEvent;
use crate::runner::run_download_process;

const COMMAND_CHANNEL_CAPACITY: usize = 128;
const EVENT_CHANNEL_CAPACITY: usize = 256;
const MAX_THUMBNAIL_CACHE_ENTRIES: usize = 64;

/// Cheap clonable handle handed to the UI layer to push commands over a bounded channel.
#[derive(Clone)]
pub struct EngineHandle {
    cmd_tx: mpsc::Sender<UiCommand>,
}

impl EngineHandle {
    pub fn send(&self, cmd: UiCommand) {
        if let Err(err) = self.cmd_tx.try_send(cmd) {
            warn!("UI command channel full or closed: {err}");
        }
    }
}

struct ManagerState {
    jobs: Vec<DownloadJob>,
    history: Vec<HistoryEntry>,
    settings: AppSettings,
    engine: EngineStatus,
    tokens: HashMap<DownloadId, CancellationToken>,
    dirty: bool,
    thumbs_in_flight: HashSet<String>,
    thumbs_done: HashSet<String>,
}

/// Core async coordinator decoupled completely from the UI event loop.
pub struct EngineManager {
    repo: Repository,
    state: Arc<Mutex<ManagerState>>,
    semaphore: Arc<Mutex<Arc<Semaphore>>>,
    http: reqwest::Client,
    event_tx: mpsc::Sender<AppEvent>,
}

impl EngineManager {
    /// Starts the background Tokio engine and returns the command handle + throttled event receiver.
    pub fn spawn(
        repo: Repository,
        runtime: &tokio::runtime::Handle,
    ) -> (EngineHandle, mpsc::Receiver<AppEvent>) {
        let (cmd_tx, cmd_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
        let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);

        let settings = repo.load_settings().unwrap_or_default();
        let jobs = repo.load_queue().unwrap_or_default();
        let history = repo.load_history(200).unwrap_or_default();
        let max_conc = settings.max_concurrent_downloads.clamp(1, 8) as usize;

        let state = Arc::new(Mutex::new(ManagerState {
            jobs,
            history,
            settings,
            engine: EngineStatus::default(),
            tokens: HashMap::new(),
            dirty: true,
            thumbs_in_flight: HashSet::new(),
            thumbs_done: HashSet::new(),
        }));

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent("Hyper/0.1")
            .build()
            .unwrap_or_default();

        let manager = Arc::new(Self {
            repo,
            state,
            semaphore: Arc::new(Mutex::new(Arc::new(Semaphore::new(max_conc)))),
            http,
            event_tx,
        });

        let mgr_loop = manager.clone();
        runtime.spawn(async move {
            mgr_loop.run(cmd_rx).await;
        });

        (EngineHandle { cmd_tx }, event_rx)
    }

    async fn run(self: Arc<Self>, mut cmd_rx: mpsc::Receiver<UiCommand>) {
        // Discover binaries right away on startup.
        self.refresh_tools().await;
        self.emit_snapshot_if_dirty(true).await;

        // Throttled snapshot pump capped at ~30 Hz (33ms) so rapid yt-dlp lines never saturate the UI.
        let mut tick = tokio::time::interval(Duration::from_millis(33));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                _ = tick.tick() => {
                    self.emit_snapshot_if_dirty(false).await;
                }
                maybe_cmd = cmd_rx.recv() => {
                    let Some(cmd) = maybe_cmd else { break };
                    if matches!(cmd, UiCommand::Shutdown) {
                        self.cancel_all_active_for_shutdown().await;
                        break;
                    }
                    self.handle_command(cmd).await;
                }
            }
        }
        info!("Hyper engine loop stopped cleanly");
    }

    async fn refresh_tools(&self) {
        let (ytdlp_override, ffmpeg_override) = {
            let st = self.state.lock().await;
            (st.settings.ytdlp_path.clone(), st.settings.ffmpeg_path.clone())
        };
        let status = discover_engine_status(
            ytdlp_override.as_deref(),
            ffmpeg_override.as_deref(),
        )
        .await;
        let mut st = self.state.lock().await;
        st.engine = status;
        st.dirty = true;
    }

    async fn handle_command(self: &Arc<Self>, cmd: UiCommand) {
        match cmd {
            UiCommand::ProbeUrl { url } => {
                let this = self.clone();
                tokio::spawn(async move {
                    this.exec_probe(url).await;
                });
            }
            UiCommand::EnqueueDownload {
                url,
                title,
                uploader,
                thumbnail_url,
                duration_secs,
                options,
                format_label,
                estimated_bytes,
            } => {
                let now = Utc::now();
                let job = DownloadJob {
                    id: DownloadId::new(),
                    url,
                    title,
                    uploader,
                    thumbnail_url,
                    duration_secs,
                    options,
                    status: DownloadStatus::Queued,
                    progress: DownloadProgress::default(),
                    output_path: None,
                    selected_format_label: format_label,
                    estimated_bytes,
                    group: None,
                    created_at: now,
                    updated_at: now,
                };
                if let Err(e) = self.repo.upsert_job(&job) {
                    error!("failed to persist job: {e}");
                }
                let id = job.id.clone();
                {
                    let mut st = self.state.lock().await;
                    st.jobs.insert(0, job);
                    st.dirty = true;
                }
                self.send_event(AppEvent::Toast {
                    message: "Added to download queue".to_owned(),
                    is_error: false,
                })
                .await;
                self.spawn_worker(id).await;
            }
            UiCommand::EnqueuePlaylist {
                group_title,
                uploader,
                thumbnail_url,
                entries,
                options,
                format_label,
            } => {
                if entries.is_empty() {
                    return;
                }
                let group_id = format!("pl-{}", DownloadId::new().as_str());
                let total = entries.len();
                let base_time = Utc::now();
                let mut ids = Vec::with_capacity(total);
                let mut new_jobs = Vec::with_capacity(total);

                for (pos, entry) in entries.into_iter().enumerate() {
                    let mut item_opts = options.clone();
                    // Each entry is queued individually so progress, pause, resume, and retry are per-video.
                    item_opts.playlist_range = None;
                    let id = DownloadId::new();
                    let ts = base_time - chrono::Duration::milliseconds((pos as i64) * 10);
                    let job = DownloadJob {
                        id: id.clone(),
                        url: entry.url,
                        title: entry.title,
                        uploader: entry.uploader.unwrap_or_else(|| uploader.clone()),
                        thumbnail_url: thumbnail_url.clone(),
                        duration_secs: entry.duration_secs,
                        options: item_opts,
                        status: DownloadStatus::Queued,
                        progress: DownloadProgress::default(),
                        output_path: None,
                        selected_format_label: format_label.clone(),
                        estimated_bytes: None,
                        group: Some(PlaylistGroupMeta {
                            id: group_id.clone(),
                            title: group_title.clone(),
                            item_index: entry.index,
                            item_count: total,
                        }),
                        created_at: ts,
                        updated_at: base_time,
                    };
                    if let Err(e) = self.repo.upsert_job(&job) {
                        error!("failed to persist playlist item job: {e}");
                    }
                    ids.push(id);
                    new_jobs.push(job);
                }

                {
                    let mut st = self.state.lock().await;
                    // Insert at top preserving entry order (index 1..N).
                    for job in new_jobs.into_iter().rev() {
                        st.jobs.insert(0, job);
                    }
                    st.dirty = true;
                }

                self.send_event(AppEvent::Toast {
                    message: format!("Queued playlist ({total} items)"),
                    is_error: false,
                })
                .await;

                for id in ids {
                    self.spawn_worker(id).await;
                }
            }
            UiCommand::PauseDownload { id } => {
                self.pause_job(&id).await;
            }
            UiCommand::ResumeDownload { id } => {
                self.resume_job(&id).await;
            }
            UiCommand::CancelDownload { id } => {
                self.cancel_job(&id).await;
            }
            UiCommand::RetryDownload { id } => {
                self.resume_job(&id).await;
            }
            UiCommand::RemoveDownload { id } => {
                self.cancel_token_if_present(&id).await;
                let _ = self.repo.delete_job(&id);
                let mut st = self.state.lock().await;
                st.jobs.retain(|j| j.id != id);
                st.dirty = true;
            }
            UiCommand::PauseGroup { group_id } => {
                let ids: Vec<DownloadId> = {
                    let st = self.state.lock().await;
                    st.jobs
                        .iter()
                        .filter(|j| {
                            j.group.as_ref().is_some_and(|g| g.id == group_id)
                                && (j.status.is_active() || j.status == DownloadStatus::Queued)
                        })
                        .map(|j| j.id.clone())
                        .collect()
                };
                for id in ids {
                    self.pause_job(&id).await;
                }
            }
            UiCommand::ResumeGroup { group_id } => {
                let ids: Vec<DownloadId> = {
                    let st = self.state.lock().await;
                    st.jobs
                        .iter()
                        .filter(|j| {
                            j.group.as_ref().is_some_and(|g| g.id == group_id)
                                && j.status.is_resumable()
                        })
                        .map(|j| j.id.clone())
                        .collect()
                };
                for id in ids {
                    self.resume_job(&id).await;
                }
            }
            UiCommand::CancelGroup { group_id } => {
                let ids: Vec<DownloadId> = {
                    let st = self.state.lock().await;
                    st.jobs
                        .iter()
                        .filter(|j| {
                            j.group.as_ref().is_some_and(|g| g.id == group_id)
                                && (j.status.is_active()
                                    || j.status == DownloadStatus::Queued
                                    || j.status == DownloadStatus::Paused)
                        })
                        .map(|j| j.id.clone())
                        .collect()
                };
                for id in ids {
                    self.cancel_job(&id).await;
                }
            }
            UiCommand::RemoveGroup { group_id } => {
                let ids: Vec<DownloadId> = {
                    let st = self.state.lock().await;
                    st.jobs
                        .iter()
                        .filter(|j| j.group.as_ref().is_some_and(|g| g.id == group_id))
                        .map(|j| j.id.clone())
                        .collect()
                };
                for id in &ids {
                    self.cancel_token_if_present(id).await;
                    let _ = self.repo.delete_job(id);
                }
                let mut st = self.state.lock().await;
                st.jobs
                    .retain(|j| !j.group.as_ref().is_some_and(|g| g.id == group_id));
                st.dirty = true;
            }
            UiCommand::PauseAll => {
                let ids: Vec<DownloadId> = {
                    let st = self.state.lock().await;
                    st.jobs
                        .iter()
                        .filter(|j| j.status.is_active() || j.status == DownloadStatus::Queued)
                        .map(|j| j.id.clone())
                        .collect()
                };
                for id in ids {
                    self.pause_job(&id).await;
                }
            }
            UiCommand::ResumeAll => {
                let ids: Vec<DownloadId> = {
                    let st = self.state.lock().await;
                    st.jobs
                        .iter()
                        .filter(|j| j.status == DownloadStatus::Paused)
                        .map(|j| j.id.clone())
                        .collect()
                };
                for id in ids {
                    self.resume_job(&id).await;
                }
            }
            UiCommand::ClearFinished => {
                let finished: Vec<DownloadId> = {
                    let st = self.state.lock().await;
                    st.jobs
                        .iter()
                        .filter(|j| j.status.is_terminal())
                        .map(|j| j.id.clone())
                        .collect()
                };
                for id in &finished {
                    let _ = self.repo.delete_job(id);
                }
                let mut st = self.state.lock().await;
                st.jobs.retain(|j| !j.status.is_terminal());
                st.dirty = true;
            }
            UiCommand::DeleteHistoryEntry { id } => {
                let _ = self.repo.delete_history_entry(&id);
                let mut st = self.state.lock().await;
                st.history.retain(|h| h.id != id);
                st.dirty = true;
            }
            UiCommand::ClearHistory => {
                let _ = self.repo.clear_history();
                let mut st = self.state.lock().await;
                st.history.clear();
                st.dirty = true;
            }
            UiCommand::UpdateSettings { settings } => {
                let new_conc = settings.max_concurrent_downloads.clamp(1, 8) as usize;
                let _ = self.repo.save_settings(&settings);
                {
                    let mut sem = self.semaphore.lock().await;
                    *sem = Arc::new(Semaphore::new(new_conc));
                }
                {
                    let mut st = self.state.lock().await;
                    st.settings = settings;
                    st.dirty = true;
                }
                self.refresh_tools().await;
                self.send_event(AppEvent::Toast {
                    message: "Settings saved".to_owned(),
                    is_error: false,
                })
                .await;
            }
            UiCommand::RecheckTools => {
                self.refresh_tools().await;
            }
            UiCommand::FetchThumbnail { key, url } => {
                let this = self.clone();
                tokio::spawn(async move {
                    this.fetch_thumbnail(key, url).await;
                });
            }
            UiCommand::Shutdown => {}
        }
    }

    async fn exec_probe(&self, url: String) {
        self.send_event(AppEvent::ProbeStarted { url: url.clone() })
            .await;

        let (ytdlp_override, ffmpeg_override) = {
            let st = self.state.lock().await;
            (st.settings.ytdlp_path.clone(), st.settings.ffmpeg_path.clone())
        };

        let Some(ytdlp) = resolve_binary(BinaryKind::YtDlp, ytdlp_override.as_deref()) else {
            let err = EngineError::BinaryMissing {
                name: "yt-dlp".to_owned(),
            };
            self.send_event(AppEvent::ProbeFailed {
                url,
                kind: err.kind(),
                message: err.user_message(),
            })
            .await;
            return;
        };
        let ffmpeg = resolve_binary(BinaryKind::Ffmpeg, ffmpeg_override.as_deref());

        match probe_url(&ytdlp, ffmpeg.as_deref(), &url).await {
            Ok(probe) => {
                self.send_event(AppEvent::ProbeSucceeded { probe }).await;
            }
            Err(err) => {
                self.send_event(AppEvent::ProbeFailed {
                    url,
                    kind: err.kind(),
                    message: err.user_message(),
                })
                .await;
            }
        }
    }

    async fn cancel_token_if_present(&self, id: &DownloadId) {
        let token = {
            let mut st = self.state.lock().await;
            st.tokens.remove(id)
        };
        if let Some(t) = token {
            t.cancel();
        }
    }

    async fn cancel_all_active_for_shutdown(&self) {
        let tokens: Vec<CancellationToken> = {
            let mut st = self.state.lock().await;
            for job in &mut st.jobs {
                if job.status.is_active() || job.status == DownloadStatus::Queued {
                    let _ = job.set_status(DownloadStatus::Paused);
                    let _ = self.repo.upsert_job(job);
                }
            }
            st.tokens.drain().map(|(_, t)| t).collect()
        };
        for t in tokens {
            t.cancel();
        }
    }

    async fn pause_job(&self, id: &DownloadId) {
        self.cancel_token_if_present(id).await;
        let mut st = self.state.lock().await;
        if let Some(job) = st.jobs.iter_mut().find(|j| &j.id == id) {
            if job.status.can_transition_to(&DownloadStatus::Paused) {
                let _ = job.set_status(DownloadStatus::Paused);
                job.progress.speed_bytes_per_sec = None;
                job.progress.eta_secs = None;
                let _ = self.repo.upsert_job(job);
                st.dirty = true;
            }
        }
    }

    async fn cancel_job(&self, id: &DownloadId) {
        self.cancel_token_if_present(id).await;
        let mut st = self.state.lock().await;
        if let Some(job) = st.jobs.iter_mut().find(|j| &j.id == id) {
            if job.status.can_transition_to(&DownloadStatus::Cancelled) {
                let _ = job.set_status(DownloadStatus::Cancelled);
                job.progress.speed_bytes_per_sec = None;
                job.progress.eta_secs = None;
                let _ = self.repo.upsert_job(job);
                st.dirty = true;
            }
        }
    }

    async fn resume_job(self: &Arc<Self>, id: &DownloadId) {
        let should_spawn = {
            let mut st = self.state.lock().await;
            if let Some(job) = st.jobs.iter_mut().find(|j| &j.id == id) {
                if job.reset_for_retry().is_ok() {
                    let _ = self.repo.upsert_job(job);
                    st.dirty = true;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if should_spawn {
            self.spawn_worker(id.clone()).await;
        }
    }

    async fn spawn_worker(self: &Arc<Self>, id: DownloadId) {
        let token = CancellationToken::new();
        {
            let mut st = self.state.lock().await;
            if let Some(prev) = st.tokens.insert(id.clone(), token.clone()) {
                prev.cancel();
            }
        }

        let this = self.clone();
        tokio::spawn(async move {
            let sem = this.semaphore.lock().await.clone();
            let permit = tokio::select! {
                _ = token.cancelled() => return,
                res = sem.acquire_owned() => match res {
                    Ok(p) => p,
                    Err(_) => return,
                }
            };
            let _permit = permit;

            // Grab job snapshot and binary paths.
            let (url, options, ytdlp_override, ffmpeg_override) = {
                let mut st = this.state.lock().await;
                let ytdlp_override = st.settings.ytdlp_path.clone();
                let ffmpeg_override = st.settings.ffmpeg_path.clone();
                let Some(job) = st.jobs.iter_mut().find(|j| j.id == id) else {
                    return;
                };
                if job.status != DownloadStatus::Queued {
                    return;
                }
                let _ = job.set_status(DownloadStatus::Downloading);
                let job_url = job.url.clone();
                let job_options = job.options.clone();
                st.dirty = true;
                (job_url, job_options, ytdlp_override, ffmpeg_override)
            };

            let Some(ytdlp) = resolve_binary(BinaryKind::YtDlp, ytdlp_override.as_deref()) else {
                this.finish_failed(
                    &id,
                    EngineError::BinaryMissing {
                        name: "yt-dlp".to_owned(),
                    },
                )
                .await;
                return;
            };
            let ffmpeg = resolve_binary(BinaryKind::Ffmpeg, ffmpeg_override.as_deref());

            let state_ref = this.state.clone();
            let job_id_cb = id.clone();
            let result = run_download_process(
                &ytdlp,
                ffmpeg.as_deref(),
                &url,
                &options,
                token.clone(),
                move |ev| {
                    if let Ok(mut st) = state_ref.try_lock() {
                        if let Some(job) = st.jobs.iter_mut().find(|j| j.id == job_id_cb) {
                            match ev {
                                ProgressEvent::Downloading(prog) => {
                                    if job.status != DownloadStatus::Downloading {
                                        let _ = job.set_status(DownloadStatus::Downloading);
                                    }
                                    job.progress = prog;
                                }
                                ProgressEvent::StreamFinished => {
                                    job.progress.speed_bytes_per_sec = None;
                                    job.progress.eta_secs = None;
                                    job.progress.percent = job.progress.percent.max(99.0);
                                }
                                ProgressEvent::PostProcessing(stage) => {
                                    job.progress.percent = 100.0;
                                    job.progress.speed_bytes_per_sec = None;
                                    job.progress.eta_secs = None;
                                    let _ = job.set_status(DownloadStatus::PostProcessing { stage });
                                }
                                ProgressEvent::OutputFile(path) => {
                                    job.output_path = Some(std::path::PathBuf::from(path));
                                }
                            }
                            st.dirty = true;
                        }
                    }
                },
            )
            .await;

            // Remove token if it is still ours.
            {
                let mut st = this.state.lock().await;
                st.tokens.remove(&id);
            }

            match result {
                Ok(final_path) => {
                    this.finish_completed(&id, final_path).await;
                }
                Err(EngineError::Cancelled) => {
                    // Status already set by pause_job/cancel_job.
                }
                Err(err) => {
                    this.finish_failed(&id, err).await;
                }
            }
        });
    }

    async fn finish_completed(&self, id: &DownloadId, final_path: Option<std::path::PathBuf>) {
        let mut history_entry = None;
        let mut title = String::new();
        {
            let mut st = self.state.lock().await;
            if let Some(job) = st.jobs.iter_mut().find(|j| &j.id == id) {
                if let Some(p) = final_path {
                    job.output_path = Some(p);
                }
                let file_size = job
                    .output_path
                    .as_ref()
                    .and_then(|p| std::fs::metadata(p).ok())
                    .map(|m| m.len())
                    .or(job.progress.total_bytes)
                    .or(job.estimated_bytes);
                job.progress.percent = 100.0;
                job.progress.speed_bytes_per_sec = None;
                job.progress.eta_secs = None;
                let _ = job.set_status(DownloadStatus::Completed);
                let _ = self.repo.upsert_job(job);
                title = job.title.clone();

                let entry = HistoryEntry {
                    id: job.id.as_str().to_owned(),
                    url: job.url.clone(),
                    title: job.title.clone(),
                    uploader: job.uploader.clone(),
                    thumbnail_url: job.thumbnail_url.clone(),
                    duration_secs: job.duration_secs,
                    output_path: job.output_path.clone(),
                    file_size_bytes: file_size,
                    format_label: job.selected_format_label.clone(),
                    completed_at: Utc::now(),
                    status: HistoryStatus::Completed,
                    error_message: None,
                };
                history_entry = Some(entry);
                st.dirty = true;
            }
        }
        if let Some(entry) = history_entry {
            let _ = self.repo.insert_history(&entry);
            let mut st = self.state.lock().await;
            st.history.retain(|h| h.id != entry.id);
            st.history.insert(0, entry);
            st.dirty = true;
            drop(st);
            self.send_event(AppEvent::Toast {
                message: format!("Saved \"{}\"", truncate_chars(&title, 44)),
                is_error: false,
            })
            .await;
        }
    }

    async fn finish_failed(&self, id: &DownloadId, err: EngineError) {
        let user_msg = err.user_message();
        let kind = err.kind();
        let mut history_entry = None;
        {
            let mut st = self.state.lock().await;
            if let Some(job) = st.jobs.iter_mut().find(|j| &j.id == id) {
                let _ = job.set_status(DownloadStatus::Failed {
                    reason: user_msg.clone(),
                    kind,
                });
                job.progress.speed_bytes_per_sec = None;
                job.progress.eta_secs = None;
                let _ = self.repo.upsert_job(job);

                let entry = HistoryEntry {
                    id: job.id.as_str().to_owned(),
                    url: job.url.clone(),
                    title: job.title.clone(),
                    uploader: job.uploader.clone(),
                    thumbnail_url: job.thumbnail_url.clone(),
                    duration_secs: job.duration_secs,
                    output_path: None,
                    file_size_bytes: None,
                    format_label: job.selected_format_label.clone(),
                    completed_at: Utc::now(),
                    status: HistoryStatus::Failed,
                    error_message: Some(user_msg.clone()),
                };
                history_entry = Some(entry);
                st.dirty = true;
            }
        }
        if let Some(entry) = history_entry {
            let _ = self.repo.insert_history(&entry);
            let mut st = self.state.lock().await;
            st.history.retain(|h| h.id != entry.id);
            st.history.insert(0, entry);
            st.dirty = true;
        }
        self.send_event(AppEvent::Toast {
            message: user_msg,
            is_error: true,
        })
        .await;
    }

    async fn fetch_thumbnail(&self, key: String, url: String) {
        {
            let mut st = self.state.lock().await;
            if st.thumbs_done.contains(&key) || st.thumbs_in_flight.contains(&key) {
                return;
            }
            if st.thumbs_done.len() > MAX_THUMBNAIL_CACHE_ENTRIES {
                st.thumbs_done.clear();
            }
            st.thumbs_in_flight.insert(key.clone());
        }

        let resp = match self.http.get(&url).send().await {
            Ok(r) if r.status().is_success() => r,
            _ => {
                let mut st = self.state.lock().await;
                st.thumbs_in_flight.remove(&key);
                return;
            }
        };
        let Ok(bytes) = resp.bytes().await else {
            let mut st = self.state.lock().await;
            st.thumbs_in_flight.remove(&key);
            return;
        };

        let decoded = tokio::task::spawn_blocking(move || -> Option<(u32, u32, Vec<u8>)> {
            let img = image::load_from_memory(&bytes).ok()?;
            // Resize down cleanly to keep UI texture memory small and crisp at HiDPI.
            let resized = img.thumbnail(640, 360).to_rgba8();
            Some((resized.width(), resized.height(), resized.into_raw()))
        })
        .await
        .ok()
        .flatten();

        {
            let mut st = self.state.lock().await;
            st.thumbs_in_flight.remove(&key);
            if decoded.is_some() {
                st.thumbs_done.insert(key.clone());
            }
        }

        if let Some((width, height, rgba)) = decoded {
            self.send_event(AppEvent::ThumbnailReady(DecodedThumbnail {
                key,
                width,
                height,
                rgba,
            }))
            .await;
        }
    }

    async fn emit_snapshot_if_dirty(&self, force: bool) {
        let snapshot = {
            let mut st = self.state.lock().await;
            if !force && !st.dirty {
                return;
            }
            st.dirty = false;

            let mut active_count = 0usize;
            let mut aggregate_speed_bps = 0.0f64;

            let queue: Vec<DownloadItemSnapshot> = st
                .jobs
                .iter()
                .map(|j| {
                    if j.status.is_active() {
                        active_count += 1;
                    }
                    if let Some(spd) = j.progress.speed_bytes_per_sec {
                        aggregate_speed_bps += spd;
                    }
                    let (error_message, failure_kind) = match &j.status {
                        DownloadStatus::Failed { reason, kind } => {
                            (Some(reason.clone()), Some(*kind))
                        }
                        _ => (None, None),
                    };
                    DownloadItemSnapshot {
                        id: j.id.clone(),
                        url: j.url.clone(),
                        title: j.title.clone(),
                        uploader: j.uploader.clone(),
                        thumbnail_url: j.thumbnail_url.clone(),
                        duration_secs: j.duration_secs,
                        status: j.status.clone(),
                        progress: j.progress.clone(),
                        output_path: j.output_path.clone(),
                        format_label: j.selected_format_label.clone(),
                        estimated_bytes: j.estimated_bytes,
                        group: j.group.clone(),
                        error_message,
                        failure_kind,
                    }
                })
                .collect();

            UiSnapshot {
                queue,
                history: st.history.clone(),
                settings: st.settings.clone(),
                engine: st.engine.clone(),
                active_count,
                aggregate_speed_bps,
            }
        };

        self.send_event(AppEvent::Snapshot(snapshot)).await;
    }

    async fn send_event(&self, event: AppEvent) {
        let _ = self.event_tx.try_send(event);
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
