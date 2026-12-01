use crate::stream_quality::QualityPreference;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub(super) fn default_directory() -> Result<PathBuf, super::AppError> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            System::Com::CoTaskMemFree,
            UI::Shell::{FOLDERID_Music, SHGetKnownFolderPath},
        };
        let mut pointer = std::ptr::null_mut();
        // SAFETY: the OS allocates a null-terminated path; free it with its allocator.
        let result =
            unsafe { SHGetKnownFolderPath(&FOLDERID_Music, 0, std::ptr::null_mut(), &mut pointer) };
        if result < 0 || pointer.is_null() {
            return Err(super::AppError::Failed(
                "无法获取音乐目录，请手动选择下载目录".into(),
            ));
        }
        // SAFETY: a successful call returned the documented NUL-terminated
        // allocation; it remains live until CoTaskMemFree below.
        let path = unsafe {
            let mut len = 0;
            while *pointer.add(len) != 0 {
                len += 1;
            }
            use std::os::windows::ffi::OsStringExt;
            let path = PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(
                pointer, len,
            )));
            CoTaskMemFree(pointer.cast());
            path
        };
        Ok(path.join("Sumi"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join("Music").join("Sumi"))
            .ok_or_else(|| super::AppError::Failed("请选择下载目录".into()))
    }
}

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
        if let Some(path) = &self.dir {
            if !path.is_absolute()
                || path.to_string_lossy().contains('\0')
                || path.as_os_str().len() > 4096
            {
                return Err("Download directory must be a bounded absolute path".into());
            }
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
    pub(super) fn apply(self, settings: &mut DownloadSettings) {
        match self {
            Self::Enabled(v) => settings.enabled = v,
            Self::Directory(v) => settings.dir = v,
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

#[cfg(test)]
mod tests {
    use super::{DownloadSettings, SettingsChange};
    use crate::application::{settings_file::SettingsFile, AppServices};
    use crate::stream_quality::QualityPreference;

    #[tokio::test]
    async fn service_field_changes_persist_and_invalid_edits_keep_revision_and_disk() {
        let dir =
            std::env::temp_dir().join(format!("sumi-download-settings-{}", rand::random::<u64>()));
        let state = crate::application::test_support::test_app_state_for_analysis(&dir, 30, 1);
        state
            .download_settings
            .change(
                |s| {
                    s.dir = Some(dir.join("music"));
                    Ok(())
                },
                |_| {},
            )
            .unwrap();
        let app = AppServices::from_state(&state);
        let first = app
            .downloads()
            .change_settings(SettingsChange::WriteLrc(true))
            .unwrap();
        let second = app
            .downloads()
            .change_settings(SettingsChange::Quality(QualityPreference::Hires))
            .unwrap();
        first.result().await.unwrap();
        second.result().await.unwrap();
        let saved = app.downloads().settings().unwrap().result().await.unwrap();
        assert!(saved.write_lrc);
        assert_eq!(saved.quality, QualityPreference::Hires);
        assert!(!saved.enabled);
        let file = dir.join(audio_runtime_paths::FILE_DOWNLOAD_SETTINGS);
        let mut persisted = saved.clone();
        persisted.resolved_dir = None;
        assert_eq!(
            SettingsFile::<DownloadSettings>::load(file.clone()).get(),
            persisted
        );
        let revision = state.changes.snapshot();
        let bytes = std::fs::read(&file).unwrap();
        assert!(serde_json::from_value::<SettingsChange>(
            serde_json::json!({"quality": "unknown"})
        )
        .is_err());
        assert!(serde_json::from_value::<DownloadSettings>(
            serde_json::json!({"quality": "unknown"})
        )
        .is_err());
        assert!(app
            .downloads()
            .change_settings(SettingsChange::Directory(Some("relative".into())))
            .unwrap()
            .result()
            .await
            .is_err());
        assert_eq!(
            app.downloads().settings().unwrap().result().await.unwrap(),
            saved
        );
        assert_eq!(state.changes.snapshot(), revision);
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        drop(app);
        drop(state);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
