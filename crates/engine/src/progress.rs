use hyper_core::{DownloadProgress, PostProcessStage};

const SEP: &str = "<|H|>";
const DL_PREFIX: &str = "__HYPER_DL__";
const PP_PREFIX: &str = "__HYPER_PP__";
const FILE_PREFIX: &str = "__HYPER_FILE__";

/// Machine-readable `yt-dlp --progress-template` for download phase.
/// Uses a printable delimiter because `yt-dlp` replaces ASCII control chars (like `\x1f`) with spaces.
pub const PROGRESS_TEMPLATE_DOWNLOAD: &str = "download:__HYPER_DL__<|H|>%(progress.status)s<|H|>%(progress.downloaded_bytes)s<|H|>%(progress.total_bytes)s<|H|>%(progress.total_bytes_estimate)s<|H|>%(progress.speed)s<|H|>%(progress.eta)s<|H|>%(progress.fragment_index)s<|H|>%(progress.fragment_count)s<|H|>%(progress._percent_str)s";

/// Machine-readable `yt-dlp --progress-template` for post-processing phase.
pub const PROGRESS_TEMPLATE_POSTPROCESS: &str =
    "postprocess:__HYPER_PP__<|H|>%(progress.status)s<|H|>%(progress.postprocessor)s";

/// Machine-readable `--print after_move:...` template to capture final output file path cleanly.
pub const PROGRESS_TEMPLATE_AFTER_MOVE: &str = "__HYPER_FILE__<|H|>%(filepath)s";

#[derive(Debug, Clone)]
pub enum ProgressEvent {
    Downloading(DownloadProgress),
    StreamFinished,
    PostProcessing(PostProcessStage),
    OutputFile(String),
}

fn parse_opt_u64(raw: &str) -> Option<u64> {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("NA") || t.eq_ignore_ascii_case("None") {
        return None;
    }
    t.parse::<u64>()
        .ok()
        .or_else(|| t.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0).map(|v| v.round() as u64))
}

fn parse_opt_u32(raw: &str) -> Option<u32> {
    parse_opt_u64(raw).and_then(|v| u32::try_from(v).ok())
}

fn parse_opt_f64(raw: &str) -> Option<f64> {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("NA") || t.eq_ignore_ascii_case("None") {
        return None;
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
}

fn parse_percent(raw: &str, downloaded: Option<u64>, total: Option<u64>) -> f32 {
    let cleaned = raw.trim().trim_end_matches('%').trim();
    if let Ok(p) = cleaned.parse::<f32>() {
        if p.is_finite() {
            return p.clamp(0.0, 100.0);
        }
    }
    if let (Some(dl), Some(tot)) = (downloaded, total) {
        if tot > 0 {
            return ((dl as f64 / tot as f64) * 100.0).clamp(0.0, 100.0) as f32;
        }
    }
    0.0
}

fn map_postprocessor_stage(name: &str) -> PostProcessStage {
    let lower = name.to_ascii_lowercase();
    if lower.contains("merger") || lower.contains("merge") {
        PostProcessStage::Merging
    } else if lower.contains("extractaudio") {
        PostProcessStage::ExtractingAudio
    } else if lower.contains("embedthumbnail") {
        PostProcessStage::EmbeddingThumbnail
    } else if lower.contains("metadata") {
        PostProcessStage::EmbeddingMetadata
    } else if lower.contains("embedsubtitle") || lower.contains("subtitle") {
        PostProcessStage::EmbeddingSubtitles
    } else if lower.contains("videoconvertor") || lower.contains("remux") {
        PostProcessStage::Converting
    } else if lower.contains("movefiles") {
        PostProcessStage::Other("Finalizing file".to_owned())
    } else {
        PostProcessStage::Other("Finishing file".to_owned())
    }
}

/// Deterministically parses one stdout line emitted by our `yt-dlp` progress/print templates.
pub fn parse_progress_line(line: &str) -> Option<ProgressEvent> {
    let trimmed = line.trim_end_matches(['\r', '\n']);

    if let Some(rest) = trimmed.strip_prefix(DL_PREFIX) {
        let fields: Vec<&str> = rest.strip_prefix(SEP)?.split(SEP).collect();
        if fields.len() < 9 {
            return None;
        }
        let status = fields[0].trim();
        if status.eq_ignore_ascii_case("finished") {
            return Some(ProgressEvent::StreamFinished);
        }
        let downloaded = parse_opt_u64(fields[1]);
        let total = parse_opt_u64(fields[2]).or_else(|| parse_opt_u64(fields[3]));
        let speed = parse_opt_f64(fields[4]);
        let eta = parse_opt_u64(fields[5]);
        let fragment_index = parse_opt_u32(fields[6]);
        let fragment_count = parse_opt_u32(fields[7]);
        let mut percent = parse_percent(fields[8], downloaded, total);
        // For HLS/DASH multi-fragment streams, yt-dlp's total_bytes_estimate shifts per fragment.
        // Use fragment completion ratio when available for a smooth, trustworthy progress bar.
        if let (Some(idx), Some(count)) = (fragment_index, fragment_count) {
            if count > 1 {
                let frac = (idx.min(count) as f32 / count as f32) * 100.0;
                percent = frac.clamp(0.0, 100.0);
            }
        }

        return Some(ProgressEvent::Downloading(DownloadProgress {
            percent,
            downloaded_bytes: downloaded,
            total_bytes: total,
            speed_bytes_per_sec: speed,
            eta_secs: eta,
            fragment_index,
            fragment_count,
        }));
    }

    if let Some(rest) = trimmed.strip_prefix(PP_PREFIX) {
        let fields: Vec<&str> = rest.strip_prefix(SEP)?.split(SEP).collect();
        if fields.len() < 2 {
            return None;
        }
        let stage = map_postprocessor_stage(fields[1].trim());
        return Some(ProgressEvent::PostProcessing(stage));
    }

    if let Some(rest) = trimmed.strip_prefix(FILE_PREFIX) {
        let path = rest.strip_prefix(SEP)?.trim();
        if !path.is_empty() {
            return Some(ProgressEvent::OutputFile(path.to_owned()));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_downloading_progress_line() {
        let line = "__HYPER_DL__<|H|>downloading<|H|>10485760<|H|>41943040<|H|>NA<|H|>5242880.5<|H|>6<|H|>NA<|H|>NA<|H|> 25.0%";
        match parse_progress_line(line) {
            Some(ProgressEvent::Downloading(p)) => {
                assert!((p.percent - 25.0).abs() < 0.01);
                assert_eq!(p.downloaded_bytes, Some(10_485_760));
                assert_eq!(p.total_bytes, Some(41_943_040));
                assert_eq!(p.eta_secs, Some(6));
                assert!((p.speed_bytes_per_sec.unwrap() - 5_242_880.5).abs() < 0.1);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn parses_estimate_when_total_is_na() {
        let line = "__HYPER_DL__<|H|>downloading<|H|>500<|H|>NA<|H|>1000<|H|>100<|H|>5<|H|>2<|H|>4<|H|>NA";
        match parse_progress_line(line) {
            Some(ProgressEvent::Downloading(p)) => {
                assert_eq!(p.total_bytes, Some(1000));
                assert!((p.percent - 50.0).abs() < 0.01);
                assert_eq!(p.fragment_index, Some(2));
                assert_eq!(p.fragment_count, Some(4));
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn parses_postprocess_and_output_file() {
        let pp = "__HYPER_PP__<|H|>started<|H|>EmbedThumbnail";
        match parse_progress_line(pp) {
            Some(ProgressEvent::PostProcessing(PostProcessStage::EmbeddingThumbnail)) => {}
            other => panic!("unexpected pp event: {other:?}"),
        }

        let file = "__HYPER_FILE__<|H|>C:\\Downloads\\video.mkv";
        match parse_progress_line(file) {
            Some(ProgressEvent::OutputFile(p)) => assert_eq!(p, "C:\\Downloads\\video.mkv"),
            other => panic!("unexpected file event: {other:?}"),
        }

        let move_pp = "__HYPER_PP__<|H|>finished<|H|>MoveFiles";
        match parse_progress_line(move_pp) {
            Some(ProgressEvent::PostProcessing(PostProcessStage::Other(label))) => {
                assert_eq!(label, "Finalizing file");
            }
            other => panic!("unexpected move pp event: {other:?}"),
        }
    }

    #[test]
    fn smooths_hls_fragment_progress() {
        let line = "__HYPER_DL__<|H|>downloading<|H|>139120<|H|>NA<|H|>317532.0<|H|>73065.9<|H|>NA<|H|>2<|H|>3<|H|> 43.8%";
        match parse_progress_line(line) {
            Some(ProgressEvent::Downloading(p)) => {
                assert!((p.percent - 66.66).abs() < 0.1);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn ignores_unrelated_lines() {
        assert!(parse_progress_line("[youtube] Extracting URL...").is_none());
    }
}
