use std::path::{Path, PathBuf};

use hyper_core::{EngineStatus, ToolInfo};
use tokio::process::Command;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryKind {
    YtDlp,
    Ffmpeg,
}

impl BinaryKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Ffmpeg => "ffmpeg",
        }
    }

    #[cfg(target_os = "windows")]
    pub fn exe_name(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp.exe",
            Self::Ffmpeg => "ffmpeg.exe",
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub fn exe_name(self) -> &'static str {
        self.name()
    }
}

/// Resolves `yt-dlp` or `ffmpeg` checking user override, `PATH`, and common OS install locations.
pub fn resolve_binary(kind: BinaryKind, override_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(custom) = override_path {
        if custom.is_file() {
            return Some(custom.to_path_buf());
        }
    }

    if let Ok(found) = which::which(kind.name()) {
        return Some(found);
    }

    for candidate in platform_candidates(kind) {
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    None
}

fn platform_candidates(kind: BinaryKind) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let exe = kind.exe_name();

    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let local_path = PathBuf::from(&local);
            candidates.push(local_path.join(exe));
            candidates.push(local_path.join("Microsoft").join("WinGet").join("Links").join(exe));
            candidates.push(local_path.join("Programs").join("yt-dlp").join(exe));
            candidates.push(local_path.join("Programs").join("ffmpeg").join("bin").join(exe));
        }
        if let Ok(home) = std::env::var("USERPROFILE") {
            let home_path = PathBuf::from(&home);
            candidates.push(home_path.join("scoop").join("shims").join(exe));
            candidates.push(home_path.join(".local").join("bin").join(exe));
        }
        if let Ok(prog) = std::env::var("ProgramData") {
            candidates.push(PathBuf::from(prog).join("chocolatey").join("bin").join(exe));
        }
        candidates.push(PathBuf::from(r"C:\ffmpeg\bin").join(exe));
    }

    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from("/opt/homebrew/bin").join(exe));
        candidates.push(PathBuf::from("/usr/local/bin").join(exe));
        if let Ok(home) = std::env::var("HOME") {
            candidates.push(PathBuf::from(home).join(".local").join("bin").join(exe));
        }
    }

    #[cfg(target_os = "linux")]
    {
        candidates.push(PathBuf::from("/usr/bin").join(exe));
        candidates.push(PathBuf::from("/usr/local/bin").join(exe));
        if let Ok(home) = std::env::var("HOME") {
            candidates.push(PathBuf::from(home).join(".local").join("bin").join(exe));
        }
    }

    candidates
}

async fn probe_version(kind: BinaryKind, path: &Path) -> Option<String> {
    let mut cmd = Command::new(path);
    match kind {
        BinaryKind::YtDlp => {
            cmd.arg("--version");
        }
        BinaryKind::Ffmpeg => {
            cmd.arg("-version");
        }
    }
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = tokio::time::timeout(std::time::Duration::from_secs(5), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let first_line = text.lines().next()?.trim();
    match kind {
        BinaryKind::YtDlp => Some(first_line.to_owned()),
        BinaryKind::Ffmpeg => {
            // e.g. "ffmpeg version 9.0.2-full_build..." -> "9.0.2"
            first_line
                .split_whitespace()
                .nth(2)
                .map(|v| v.split('-').next().unwrap_or(v).to_owned())
        }
    }
}

pub async fn discover_engine_status(
    ytdlp_override: Option<&Path>,
    ffmpeg_override: Option<&Path>,
) -> EngineStatus {
    let ytdlp_path = resolve_binary(BinaryKind::YtDlp, ytdlp_override);
    let ffmpeg_path = resolve_binary(BinaryKind::Ffmpeg, ffmpeg_override);

    let ytdlp = match ytdlp_path {
        Some(path) => {
            let version = probe_version(BinaryKind::YtDlp, &path).await;
            ToolInfo {
                name: "yt-dlp".to_owned(),
                path: Some(path),
                version,
                available: true,
            }
        }
        None => ToolInfo {
            name: "yt-dlp".to_owned(),
            path: None,
            version: None,
            available: false,
        },
    };

    let ffmpeg = match ffmpeg_path {
        Some(path) => {
            let version = probe_version(BinaryKind::Ffmpeg, &path).await;
            ToolInfo {
                name: "ffmpeg".to_owned(),
                path: Some(path),
                version,
                available: true,
            }
        }
        None => ToolInfo {
            name: "ffmpeg".to_owned(),
            path: None,
            version: None,
            available: false,
        },
    };

    EngineStatus {
        ytdlp: Some(ytdlp),
        ffmpeg: Some(ffmpeg),
    }
}
