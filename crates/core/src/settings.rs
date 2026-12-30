use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::media::Container;
use crate::quality::{default_downloads_dir, QualityPreset};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub download_dir: PathBuf,
    pub max_concurrent_downloads: u32,
    pub default_preset: QualityPreset,
    pub default_container: Container,
    pub default_embed_thumbnail: bool,
    pub default_embed_chapters: bool,
    pub default_embed_subtitles: bool,
    pub ytdlp_path: Option<PathBuf>,
    pub ffmpeg_path: Option<PathBuf>,
    pub theme_mode: ThemeMode,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            download_dir: default_downloads_dir(),
            max_concurrent_downloads: 3,
            default_preset: QualityPreset::Fhd1080,
            default_container: Container::Auto,
            default_embed_thumbnail: true,
            default_embed_chapters: true,
            default_embed_subtitles: false,
            ytdlp_path: None,
            ffmpeg_path: None,
            theme_mode: ThemeMode::Dark,
        }
    }
}
