use std::path::{Path, PathBuf};
use std::process::Stdio;

use hyper_core::{build_yt_dlp_download_args, DownloadOptions};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::error::EngineError;
use crate::progress::{
    parse_progress_line, ProgressEvent, PROGRESS_TEMPLATE_AFTER_MOVE, PROGRESS_TEMPLATE_DOWNLOAD,
    PROGRESS_TEMPLATE_POSTPROCESS,
};

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Terminates the spawned process and any child `ffmpeg` subprocesses cleanly.
async fn kill_process_tree(pid: Option<u32>) {
    let Some(pid) = pid else { return };
    #[cfg(target_os = "windows")]
    {
        let mut kill_cmd = Command::new("taskkill");
        kill_cmd.args(["/T", "/F", "/PID", &pid.to_string()]);
        kill_cmd.creation_flags(CREATE_NO_WINDOW);
        kill_cmd.stdout(Stdio::null()).stderr(Stdio::null());
        let _ = kill_cmd.status().await;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut kill_cmd = Command::new("kill");
        kill_cmd.args(["-TERM", &pid.to_string()]);
        kill_cmd.stdout(Stdio::null()).stderr(Stdio::null());
        let _ = kill_cmd.status().await;
    }
}

/// Runs a `yt-dlp` download subprocess with deterministic progress parsing and cancellation support.
pub async fn run_download_process<F>(
    ytdlp_path: &Path,
    ffmpeg_path: Option<&Path>,
    url: &str,
    options: &DownloadOptions,
    cancel: CancellationToken,
    mut on_event: F,
) -> Result<Option<PathBuf>, EngineError>
where
    F: FnMut(ProgressEvent) + Send,
{
    if let Err(e) = tokio::fs::create_dir_all(&options.output_dir).await {
        return Err(EngineError::Io(e));
    }

    let mut cmd = Command::new(ytdlp_path);
    cmd.arg("--newline")
        .arg("--progress")
        .arg("--no-warnings")
        .arg("--no-color")
        .arg("--continue")
        .arg("--encoding")
        .arg("utf-8")
        .arg("--progress-template")
        .arg(PROGRESS_TEMPLATE_DOWNLOAD)
        .arg("--progress-template")
        .arg(PROGRESS_TEMPLATE_POSTPROCESS)
        .arg("--print")
        .arg(format!("after_move:{PROGRESS_TEMPLATE_AFTER_MOVE}"));

    if let Some(ff) = ffmpeg_path {
        if let Some(parent) = ff.parent() {
            cmd.arg("--ffmpeg-location").arg(parent);
        }
    }

    for arg in build_yt_dlp_download_args(options) {
        cmd.arg(arg);
    }

    cmd.arg("--").arg(url);

    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null());

    let mut child = cmd.spawn()?;
    let pid = child.id();

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| EngineError::ProcessFailed {
            code: None,
            detail: "failed to capture subprocess stdout".to_owned(),
        })?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| EngineError::ProcessFailed {
            code: None,
            detail: "failed to capture subprocess stderr".to_owned(),
        })?;

    let mut stdout_reader = BufReader::new(stdout).lines();
    let mut stderr_reader = BufReader::new(stderr).lines();
    let mut stderr_buf = String::new();
    let mut final_output: Option<PathBuf> = None;
    let mut stdout_done = false;
    let mut stderr_done = false;

    let cancelled = loop {
        if stdout_done && stderr_done {
            break false;
        }
        tokio::select! {
            _ = cancel.cancelled() => {
                kill_process_tree(pid).await;
                let _ = child.kill().await;
                break true;
            }
            next = stdout_reader.next_line(), if !stdout_done => {
                match next {
                    Ok(Some(line)) => {
                        if let Some(ev) = parse_progress_line(&line) {
                            if let ProgressEvent::OutputFile(ref path) = ev {
                                final_output = Some(PathBuf::from(path));
                            }
                            on_event(ev);
                        }
                    }
                    Ok(None) | Err(_) => stdout_done = true,
                }
            }
            next = stderr_reader.next_line(), if !stderr_done => {
                match next {
                    Ok(Some(line)) => {
                        // yt-dlp emits postprocess progress templates to stderr.
                        if let Some(ev) = parse_progress_line(&line) {
                            if let ProgressEvent::OutputFile(ref path) = ev {
                                final_output = Some(PathBuf::from(path));
                            }
                            on_event(ev);
                        } else if stderr_buf.len() < 16_384 {
                            stderr_buf.push_str(&line);
                            stderr_buf.push('\n');
                        }
                    }
                    Ok(None) | Err(_) => stderr_done = true,
                }
            }
        }
    };

    let status = child.wait().await?;

    if cancelled {
        return Err(EngineError::Cancelled);
    }

    if !status.success() {
        return Err(EngineError::from_stderr(status.code(), &stderr_buf));
    }

    Ok(final_output)
}
