use crate::stream_quality::QualityPreference;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileName {
    Title,
    #[default]
    ArtistTitle,
    TitleArtist,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderScheme {
    #[default]
    Flat,
    Artist,
    ArtistAlbum,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Overwrite {
    #[default]
    Rename,
    Replace,
    Skip,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LyricFormat {
    Line,
    #[default]
    Word,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadSettings {
    pub enabled: bool,
    /// None selects the platform's default music directory at download admission.
    pub dir: Option<PathBuf>,
    /// Presentation-only resolved default; never persisted as an explicit choice.
    #[serde(skip)]
    pub resolved_dir: Option<PathBuf>,
    pub quality: QualityPreference,
    pub use_playback_url: bool,
    pub file_name: FileName,
    pub folder_scheme: FolderScheme,
    pub overwrite: Overwrite,
    pub lyric_format: LyricFormat,
    pub embed_cover: bool,
    pub embed_meta: bool,
    pub embed_lyric: bool,
    pub write_lrc: bool,
    pub save_ttml: bool,
}

impl Default for DownloadSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            dir: None,
            resolved_dir: None,
            quality: QualityPreference::Lossless,
            use_playback_url: false,
            file_name: FileName::default(),
            folder_scheme: FolderScheme::default(),
            overwrite: Overwrite::default(),
            lyric_format: LyricFormat::default(),
            embed_cover: true,
            embed_meta: true,
            embed_lyric: true,
            write_lrc: false,
            save_ttml: false,
        }
    }
}

impl DownloadSettings {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if let Some(path) = &self.dir
            && (!path.is_absolute()
                || path.to_string_lossy().contains('\0')
                || path.as_os_str().len() > 4096)
        {
            return Err("Download directory must be a bounded absolute path".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsChange {
    Enabled(bool),
    Directory(Option<PathBuf>),
    Quality(QualityPreference),
    UsePlaybackUrl(bool),
    FileName(FileName),
    FolderScheme(FolderScheme),
    Overwrite(Overwrite),
    LyricFormat(LyricFormat),
    EmbedCover(bool),
    EmbedMeta(bool),
    EmbedLyric(bool),
    WriteLrc(bool),
    SaveTtml(bool),
}

impl SettingsChange {
    /// Assign one field; validation and persistence belong to the settings service.
    pub fn apply(self, settings: &mut DownloadSettings) {
        match self {
            Self::Enabled(v) => settings.enabled = v,
            Self::Directory(v) => {
                settings.dir = v;
                settings.resolved_dir = None;
            }
            Self::Quality(v) => settings.quality = v,
            Self::UsePlaybackUrl(v) => settings.use_playback_url = v,
            Self::FileName(v) => settings.file_name = v,
            Self::FolderScheme(v) => settings.folder_scheme = v,
            Self::Overwrite(v) => settings.overwrite = v,
            Self::LyricFormat(v) => settings.lyric_format = v,
            Self::EmbedCover(v) => settings.embed_cover = v,
            Self::EmbedMeta(v) => settings.embed_meta = v,
            Self::EmbedLyric(v) => settings.embed_lyric = v,
            Self::WriteLrc(v) => settings.write_lrc = v,
            Self::SaveTtml(v) => settings.save_ttml = v,
        }
    }
}
