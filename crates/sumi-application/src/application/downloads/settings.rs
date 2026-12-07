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
                "Could not find the Music folder. Choose a download folder".into(),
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
            .ok_or_else(|| super::AppError::Failed("Choose a download folder".into()))
    }
}

#[cfg(test)]
mod tests {
    use crate::application::{AppServices, settings_file::SettingsFile};
    use crate::download::{DownloadSettings, SettingsChange};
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
        assert!(
            serde_json::from_value::<SettingsChange>(serde_json::json!({"quality": "unknown"}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<DownloadSettings>(serde_json::json!({"quality": "unknown"}))
                .is_err()
        );
        assert!(
            app.downloads()
                .change_settings(SettingsChange::Directory(Some("relative".into())))
                .unwrap()
                .result()
                .await
                .is_err()
        );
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
