# Hyper

A cross-platform desktop video and audio downloader built in **Rust** with **Slint**, **Tokio**, **SQLite (`rusqlite` bundled)**, `yt-dlp`, and `ffmpeg`.

> **Compliance Scope:** Hyper supports only publicly accessible, non-DRM media streams. DRM-protected or restricted URLs are detected cleanly and declined with a clear message—no circumvention is performed.

## Architecture

```text
crates/
├── core/        # hyper-core: domain models, deterministic state machine, stream selector, typed errors (thiserror)
├── storage/     # hyper-storage: bundled SQLite repository (WAL mode, versioned migrations, queue recovery, history, settings)
├── engine/      # hyper-engine: yt-dlp/ffmpeg locator, JSON probe parser, progress template parser, CancellationToken runner, 30 Hz snapshot manager
└── app/         # hyper-app: Slint 1.19 UI (Dark/Light themes, cubic-bezier transitions), view-model bridge, app bootstrap
```

### Concurrency & UI Decoupling
- All subprocesses, network thumbnail fetches, and SQLite operations run off the UI thread on a multi-threaded **Tokio** runtime.
- **UI → Core:** Bounded `tokio::sync::mpsc` command channel (`UiCommand`).
- **Core → UI:** Throttled immutable state snapshots (`UiSnapshot`) emitted at most ~30 times/sec when dirty, drained safely onto the Slint event loop.
- **Process Lifecycle:** `CancellationToken` terminates the entire spawned process tree cleanly on Pause/Cancel (`taskkill /T /F /PID` on Windows, `kill -TERM` on Unix). Interrupted active jobs are deterministically recovered to `Paused` on restart.

### Machine-Readable Progress Parsing
Uses `yt-dlp --newline --progress --progress-template` with a printable delimiter (`<|H|>`) across both `stdout` (download progress) and `stderr` (post-processing stages), plus `--print after_move:...` to capture the exact final output file path reliably without regex scraping.

## Prerequisites
- Rust toolchain (built & tested with Rust 1.100, `stable-x86_64-pc-windows-gnu` on Windows)
- `yt-dlp` and `ffmpeg` (auto-detected from `PATH` and common OS install locations, or configurable manually in **Settings**)

## Build & Run

```powershell
# Run all unit tests
cargo test --workspace

# Run in development mode
cargo run --bin hyper

# Build optimized release binary
cargo build --release --bin hyper
```

The release binary is emitted to `target/release/hyper` (`hyper.exe` on Windows).
