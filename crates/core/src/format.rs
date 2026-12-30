/// Formats a byte count using binary-free SI-style desktop units (KB, MB, GB).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        if b >= 100.0 * MB {
            format!("{:.0} MB", b / MB)
        } else {
            format!("{:.1} MB", b / MB)
        }
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Formats a download speed in bytes/second.
pub fn format_speed(bytes_per_sec: f64) -> String {
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return "—".to_owned();
    }
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    if bytes_per_sec >= GB {
        format!("{:.1} GB/s", bytes_per_sec / GB)
    } else if bytes_per_sec >= MB {
        format!("{:.1} MB/s", bytes_per_sec / MB)
    } else if bytes_per_sec >= KB {
        format!("{:.0} KB/s", bytes_per_sec / KB)
    } else {
        format!("{:.0} B/s", bytes_per_sec)
    }
}

/// Formats a media duration in seconds as `MM:SS` or `H:MM:SS`.
pub fn format_duration(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "—".to_owned();
    }
    let total = seconds.round() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}

/// Formats an estimated time remaining in seconds.
pub fn format_eta(seconds: u64) -> String {
    if seconds >= 3600 {
        let h = seconds / 3600;
        let m = (seconds % 3600) / 60;
        format!("{h}h {m}m")
    } else if seconds >= 60 {
        let m = seconds / 60;
        let s = seconds % 60;
        format!("{m}m {s:02}s")
    } else {
        format!("{seconds}s")
    }
}

/// Formats a video height into a crisp resolution label.
pub fn format_resolution(height: u32, fps: Option<f32>) -> String {
    let base = match height {
        4320.. => "8K".to_owned(),
        2160..=4319 => "4K".to_owned(),
        1440..=2159 => "1440p".to_owned(),
        1080..=1439 => "1080p".to_owned(),
        720..=1079 => "720p".to_owned(),
        480..=719 => "480p".to_owned(),
        360..=479 => "360p".to_owned(),
        0 => "Audio".to_owned(),
        other => format!("{other}p"),
    };
    match fps {
        Some(f) if f >= 50.0 && height > 0 => format!("{base}{:.0}", f.round()),
        _ => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_units_cleanly() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(12_400), "12 KB");
        assert_eq!(format_bytes(42_500_000), "42.5 MB");
        assert_eq!(format_bytes(185_000_000), "185 MB");
        assert_eq!(format_bytes(2_340_000_000), "2.34 GB");
        assert_eq!(format_speed(15_200_000.0), "15.2 MB/s");
        assert_eq!(format_duration(75.0), "1:15");
        assert_eq!(format_duration(3723.0), "1:02:03");
        assert_eq!(format_eta(42), "42s");
        assert_eq!(format_eta(125), "2m 05s");
        assert_eq!(format_resolution(2160, Some(60.0)), "4K60");
        assert_eq!(format_resolution(1080, Some(30.0)), "1080p");
    }
}
