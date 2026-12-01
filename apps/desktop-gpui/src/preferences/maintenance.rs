use super::backup::Backup;
use crate::json_store;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use sumi_application::{
    application::cache::clear_offline,
    runtime::{FILE_ONLINE_SETTINGS, RuntimePaths},
};

const PENDING: &str = "pending-maintenance.json";
const LOCATION: &str = "cache-location.json";
const OWNER: &str = ".sumi-cache-owner.json";
const LIMIT: u64 = 513 * 1024;

#[derive(Serialize, Deserialize)]
pub enum Action {
    Restore(Box<Backup>),
    ResetSettings,
    ClearData,
    ChangeCache(Option<PathBuf>),
}

fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result.with_context(|| crate::tm!("preferences.delete", a0 = path.display())),
    }
}

fn directory(path: &Path) -> Result<PathBuf> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            metadata.file_attributes() & 0x400 == 0,
            crate::tr!("preferences.the_folder_cannot_be_a_reparse_point")
        );
    }
    ensure!(
        metadata.is_dir(),
        crate::tr!("preferences.choose_a_regular_folder")
    );
    Ok(path.canonicalize()?)
}

fn target(profile: &Path, selected: Option<&Path>) -> Result<Option<PathBuf>> {
    let data = directory(profile)?;
    let default = data.join("cache");
    let path = directory(selected.unwrap_or(&default))?;
    ensure!(
        path.parent().is_some()
            && !data.starts_with(&path)
            && (path == default || !path.starts_with(&data)),
        crate::tr!("preferences.choose_a_separate_empty_folder")
    );
    if let Some(current) = json_store::read_optional::<PathBuf>(&data.join(LOCATION), 16384)? {
        ensure!(
            !path.starts_with(&current) && !current.starts_with(&path),
            crate::tr!("preferences.the_old_and_new_cache_folders_cannot_be_nested")
        );
    }
    for item in fs::read_dir(&path)? {
        let item = item?;
        if path == default && item.file_name() == "local-cover-art" {
            directory(&item.path())?;
            continue;
        }
        if path != default && item.file_name() == OWNER && owns(&path, &data)? {
            continue;
        }
        anyhow::bail!(crate::tm!(
            "preferences.the_selected_folder_isn_t_empty_please_pick_an_empty_folder"
        ));
    }
    let probe = path.join(format!(".sumi-write-{}", rand::random::<u64>()));
    drop(fs::File::create_new(&probe).context(crate::tm!(
        "preferences.the_selected_folder_is_not_writable"
    ))?);
    fs::remove_file(probe)?;
    Ok((path != default).then_some(path))
}

fn owns(path: &Path, data: &Path) -> Result<bool> {
    Ok(json_store::read_optional::<PathBuf>(&path.join(OWNER), 16384)?.as_deref() == Some(data))
}

fn claim(path: &Path, data: &Path) -> Result<()> {
    let marker = path.join(OWNER);
    match fs::File::create_new(&marker) {
        Ok(file) => {
            let result = serde_json::to_writer(&file, data)
                .map_err(io::Error::from)
                .and_then(|()| file.sync_all());
            drop(file);
            if result.is_err() {
                remove_file(&marker)?;
            }
            result?;
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            ensure!(
                owns(path, data)?,
                crate::tr!("preferences.another_profile_already_uses_this_cache_folder")
            );
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

pub fn stage(data: &Path, mut action: Action) -> Result<()> {
    let pending = data.join(PENDING);
    ensure!(
        !pending.try_exists()?,
        crate::tr!("preferences.an_operation_is_pending_restart_the_application")
    );
    match &mut action {
        Action::Restore(backup) => backup.validate()?,
        Action::ChangeCache(selected) => {
            *selected = target(data, selected.as_deref())?;
        }
        _ => (),
    }
    json_store::write_bounded(&pending, &action, LIMIT)
}

pub fn prepare(paths: &mut RuntimePaths) -> Result<()> {
    let data = directory(&paths.app_data_dir)?;
    let location = data.join(LOCATION);
    let custom: Option<PathBuf> = json_store::read_optional(&location, 16384)?;
    if let Some(path) = &custom {
        let path = directory(path)?;
        ensure!(
            owns(&path, &data)?,
            crate::tr!("preferences.cache_folder_ownership_does_not_match")
        );
        paths.cache_dir = path;
    }
    let pending = data.join(PENDING);
    let Some(action) = json_store::read_optional(&pending, LIMIT)? else {
        return Ok(());
    };
    match action {
        Action::Restore(backup) => {
            backup.validate()?;
            backup.apply(paths)?;
        }
        Action::ChangeCache(selected) => {
            if custom != selected {
                let next = target(&data, selected.as_deref())?;
                if let Some(path) = &next {
                    claim(path, &data)?;
                }
                clear_offline(&paths.cache_dir)?;
                match &next {
                    Some(path) => json_store::write(&location, path)?,
                    None => remove_file(&location)?,
                }
                if custom.is_some() {
                    remove_file(&paths.cache_dir.join(OWNER))?;
                }
                paths.cache_dir = next.unwrap_or_else(|| paths.app_data_dir.join("cache"));
            }
        }
        Action::ResetSettings | Action::ClearData => {
            for path in [
                &paths.settings_path,
                &data.join(FILE_ONLINE_SETTINGS),
                &data.join("preferences.json"),
            ] {
                remove_file(path)?;
            }
            if matches!(action, Action::ClearData) {
                clear_offline(&paths.cache_dir)?;
                for database in [&paths.app_db_path, &paths.loudness_db_path] {
                    for suffix in ["-wal", "-shm", "-journal", ""] {
                        let mut name = database.as_os_str().to_os_string();
                        name.push(suffix);
                        remove_file(Path::new(&name))?;
                    }
                }
                for name in ["search-history.json", "window.json", LOCATION] {
                    remove_file(&data.join(name))?;
                }
                if custom.is_some() {
                    remove_file(&paths.cache_dir.join(OWNER))?;
                }
                paths.cache_dir = paths.app_data_dir.join("cache");
                let covers = &paths.cover_cache_dir;
                if covers.try_exists()? {
                    directory(&paths.cache_dir)?;
                    directory(covers)?;
                    fs::remove_dir_all(covers)?;
                }
            }
        }
    }
    remove_file(&pending)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::Preferences;
    use sumi_application::{application::online::OnlineSettings, config::EngineSettings};

    fn fixture() -> (PathBuf, RuntimePaths) {
        let root = std::env::temp_dir().join(format!("sumi-maintenance-{}", rand::random::<u64>()));
        fs::create_dir(&root).unwrap();
        let paths = RuntimePaths::in_directory(root.join("data"));
        paths.ensure().unwrap();
        (root, paths)
    }

    #[test]
    fn backup_reset_restore_preserves_machine_fields_and_retries_partial_writes() {
        let (root, mut paths) = fixture();
        let data = paths.app_data_dir.clone();
        let preferences = Preferences {
            reduce_motion: true,
            ..Default::default()
        };
        let audio = EngineSettings {
            volume: 0.25,
            device_id: Some(99),
            ..EngineSettings::application_defaults()
        };
        let online = OnlineSettings {
            allow_trial_playback: true,
            ..Default::default()
        };
        let backup = Backup::capture(preferences, audio, online, vec!["测试".into()]).unwrap();
        let export = root.join("export.json");
        backup.save(&export).unwrap();
        let text = fs::read_to_string(&export).unwrap();
        for excluded in [
            "device_id",
            "target_samplerate",
            "exclusive_mode",
            "cookie",
            "password",
            "access_token",
            "source_key",
        ] {
            assert!(!text.contains(excluded));
        }
        stage(&data, Action::ResetSettings).unwrap();
        prepare(&mut paths).unwrap();
        let base = EngineSettings {
            device_id: Some(7),
            ..EngineSettings::application_defaults()
        };
        sumi_application::settings::save(&paths.settings_path, &base).unwrap();
        let original = fs::read(&paths.settings_path).unwrap();
        for (field, invalid) in [
            ("preferences", serde_json::json!({"cover_ratio": 8})),
            ("audio", serde_json::json!({})),
            ("online", serde_json::json!({"default_level": "invalid"})),
            ("search_history", serde_json::json!([" "])),
        ] {
            let mut bad: serde_json::Value = serde_json::from_str(&text).unwrap();
            bad[field] = invalid;
            let bad_file = root.join("bad.json");
            json_store::write(&bad_file, &bad).unwrap();
            assert!(super::super::backup::load(&bad_file).is_err());
            assert!(!data.join(PENDING).exists());
            assert_eq!(fs::read(&paths.settings_path).unwrap(), original);
        }
        stage(
            &data,
            Action::Restore(Box::new(super::super::backup::load(&export).unwrap())),
        )
        .unwrap();
        fs::create_dir(data.join(FILE_ONLINE_SETTINGS)).unwrap();
        assert!(prepare(&mut paths).is_err());
        assert!(data.join(PENDING).is_file());
        fs::remove_dir(data.join(FILE_ONLINE_SETTINGS)).unwrap();
        prepare(&mut paths).unwrap();
        assert!(!data.join(PENDING).exists());
        let saved = sumi_application::settings::load_or_create(&paths.settings_path, base).unwrap();
        assert_eq!((saved.volume, saved.device_id), (0.25, Some(7)));
        assert!(
            json_store::read_optional::<OnlineSettings>(&data.join(FILE_ONLINE_SETTINGS), LIMIT)
                .unwrap()
                .unwrap()
                .allow_trial_playback
        );
        assert!(
            json_store::read_optional::<Preferences>(&data.join("preferences.json"), LIMIT)
                .unwrap()
                .unwrap()
                .reduce_motion
        );
        assert_eq!(
            json_store::read_optional::<Vec<String>>(&data.join("search-history.json"), LIMIT)
                .unwrap()
                .unwrap(),
            ["测试"]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn switches_on_restart_revalidates_target_and_preserves_unowned_files() {
        let (root, mut paths) = fixture();
        let data = paths.app_data_dir.clone();
        let original = paths.cache_dir.clone();
        let external = root.join("custom");
        fs::create_dir(&external).unwrap();
        let owner = data.canonicalize().unwrap();
        claim(&external, &owner).unwrap();
        assert!(claim(&external, &root.canonicalize().unwrap()).is_err());
        assert!(owns(&external, &owner).unwrap());
        fs::create_dir_all(original.join("ncm-audio")).unwrap();
        fs::write(original.join("ncm-audio/song.part"), []).unwrap();
        fs::create_dir_all(&paths.cover_cache_dir).unwrap();
        fs::write(paths.cover_cache_dir.join("cover"), []).unwrap();
        stage(&data, Action::ChangeCache(Some(external.clone()))).unwrap();
        let foreign = external.join("keep.txt");
        fs::write(&foreign, b"keep").unwrap();
        assert!(prepare(&mut paths).is_err());
        assert!(original.join("ncm-audio/song.part").exists());
        fs::remove_file(&foreign).unwrap();
        prepare(&mut paths).unwrap();
        assert_eq!(paths.cache_dir, external.canonicalize().unwrap());
        assert!(!original.join("ncm-audio/song.part").exists());
        fs::create_dir(paths.cache_dir.join("ncm-audio")).unwrap();
        fs::write(paths.cache_dir.join("ncm-audio/song.flac"), []).unwrap();
        fs::write(&foreign, b"keep").unwrap();
        stage(&data, Action::ChangeCache(Some(original.clone()))).unwrap();
        prepare(&mut paths).unwrap();
        assert_eq!(paths.cache_dir, original);
        assert!(!data.join(LOCATION).exists());
        assert!(!original.join(OWNER).exists());
        assert!(!external.join("ncm-audio/song.flac").exists());
        assert!(paths.cover_cache_dir.join("cover").exists());
        for file in [
            &paths.app_db_path,
            &paths.settings_path,
            &data.join("search-history.json"),
        ] {
            fs::write(file, b"fixture").unwrap();
        }
        stage(&data, Action::ClearData).unwrap();
        prepare(&mut paths).unwrap();
        assert!(
            !paths.app_db_path.exists()
                && !paths.settings_path.exists()
                && !paths.cover_cache_dir.exists()
        );
        assert_eq!(fs::read(foreign).unwrap(), b"keep");
        assert!(stage(&data, Action::ChangeCache(Some(external))).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn unwritable_empty_directory_rejected_before_staging() {
        use std::process::Command;

        let (root, paths) = fixture();
        let external = root.join("readonly");
        fs::create_dir(&external).unwrap();
        let acl = |args: &[&str]| {
            assert!(
                Command::new("icacls")
                    .arg(&external)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        };
        acl(&["/deny", "*S-1-1-0:(WD)"]);
        let result = stage(
            &paths.app_data_dir,
            Action::ChangeCache(Some(external.clone())),
        );
        acl(&["/remove:d", "*S-1-1-0"]);
        assert!(result.unwrap_err().to_string().contains("不可写"));
        assert!(!paths.app_data_dir.join(PENDING).exists());
        assert_eq!(fs::read_dir(&external).unwrap().count(), 0);
        fs::remove_dir_all(root).unwrap();
    }
}
