use super::{DownloadJob, FileName, FolderScheme, Overwrite};
use crate::application::{AppError, jobs::Cancellation};
use crate::download::{OwnedFile, Publication, Published};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

/// Fingerprint prevents an old history row from deleting a subsequently replaced file.
impl OwnedFile {
    fn capture(path: PathBuf) -> Result<Self, AppError> {
        let meta = fs::symlink_metadata(&path).map_err(io)?;
        Ok(Self {
            path,
            size: meta.len(),
            modified: meta.modified().map_err(io)?,
        })
    }
    pub(super) fn remove(&self) -> Result<(), AppError> {
        if !self.removable()? {
            return Ok(());
        }
        fs::remove_file(&self.path).map_err(io)
    }
    fn removable(&self) -> Result<bool, AppError> {
        match fs::symlink_metadata(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(io(e)),
            Ok(_) => {}
        }
        if !self.matches().map_err(io)? {
            return Err(AppError::Conflict(
                "The downloaded file has changed and was kept. Manage it in File Explorer".into(),
            ));
        }
        Ok(true)
    }
}

pub(super) fn remove_owned(files: &[OwnedFile]) -> Result<(), AppError> {
    // Detect a changed lyric/cover before deleting the audio. Recheck each file
    // during deletion as well; a filesystem failure may still be partial.
    for file in files {
        file.removable()?;
    }
    for file in files {
        file.remove()?;
    }
    Ok(())
}

pub(super) fn component(raw: &str) -> String {
    let mut name: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(80)
        .collect();
    name = name.trim().trim_end_matches(['.', ' ']).to_owned();
    if name.is_empty() {
        name = "未命名".into();
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|s| {
                matches!(
                    s,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
    {
        name.insert(0, '_');
    }
    name
}

pub(super) fn directory(job: &DownloadJob) -> Result<PathBuf, AppError> {
    let root = job
        .settings
        .dir
        .as_ref()
        .ok_or_else(|| AppError::InvalidInput("Choose a download folder".into()))?;
    let mut dir = root.clone();
    if matches!(
        job.settings.folder_scheme,
        FolderScheme::Artist | FolderScheme::ArtistAlbum
    ) {
        dir.push(component(&job.track.artist));
    }
    if job.settings.folder_scheme == FolderScheme::ArtistAlbum {
        dir.push(component(&job.track.album));
    }
    Ok(dir)
}
fn stem(job: &DownloadJob) -> String {
    component(&match job.settings.file_name {
        FileName::Title => job.track.title.clone(),
        FileName::ArtistTitle => format!("{} - {}", job.track.artist, job.track.title),
        FileName::TitleArtist => format!("{} - {}", job.track.title, job.track.artist),
    })
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Written to the queue before the atomic audio publication. Recovery can tell
/// a committed file from the old target without resolving or downloading again.
impl Publication {
    pub(super) fn recover(&self) -> Result<Option<Published>, AppError> {
        if self.expected.matches().map_err(io)? {
            let mut result = Published {
                path: self.expected.path.clone(),
                owned: vec![self.expected.clone()],
                warning: self.warning.clone(),
            };
            write_sidecars(&mut result, &self.sidecars);
            self.temporary.remove()?;
            return Ok(Some(result));
        }
        if !self.expected.path.try_exists().map_err(io)?
            || self
                .previous
                .as_ref()
                .is_some_and(|old| old.matches().unwrap_or(false))
        {
            self.temporary.remove()?;
            return Ok(None);
        }
        Err(AppError::Conflict(
            "The destination changed during publication. Check the file before deleting this task"
                .into(),
        ))
    }
}

/// All blocking work belongs to the serial supervisor and is joined on shutdown.
/// Publication starts only after the last pause/cancel check has been serialized.
pub(super) fn publish(
    job: &DownloadJob,
    part: &Path,
    extension: &str,
    patch: &crate::metadata::editor::Patch,
    sidecars: &[(String, String)],
    cancel: &Cancellation,
    mut begin_commit: impl FnMut(Option<&Publication>) -> Result<(), AppError>,
) -> Result<Published, AppError> {
    let dir = directory(job)?;
    fs::create_dir_all(&dir).map_err(io)?;
    let stem = stem(job);
    let destination = dir.join(format!("{stem}.{extension}"));
    if destination.as_os_str().len() > 240 {
        return Err(AppError::InvalidInput(
            "The download path is too long. Choose a shorter folder path".into(),
        ));
    }
    if job.settings.overwrite == Overwrite::Skip && destination.exists() {
        cancel.check()?;
        begin_commit(None)?;
        return Ok(Published {
            path: destination,
            owned: vec![],
            warning: Some(
                "A file with this name already exists and was skipped; this task cannot delete it"
                    .into(),
            ),
        });
    }
    let temporary = Temporary(dir.join(format!(
        ".sumi-download-{}-{:016x}.{extension}",
        job.id,
        rand::random::<u64>()
    )));
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary.0)
        .map_err(io)?;
    let mut input = fs::File::open(part).map_err(io)?;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        cancel.check()?;
        let count = input.read(&mut buffer).map_err(io)?;
        if count == 0 {
            break;
        }
        out.write_all(&buffer[..count]).map_err(io)?;
    }
    out.flush().and_then(|_| out.sync_all()).map_err(io)?;
    drop(out);
    let mut warnings = Vec::new();
    if !patch.is_empty() {
        let tagged = crate::metadata::editor::read(String::new(), temporary.0.clone())
            .and_then(|snapshot| {
                crate::metadata::editor::prepare(snapshot, patch, || {
                    cancel.check().map_err(|e| e.to_string())
                })
            })
            .and_then(|prepared| prepared.replace());
        if let Err(error) = tagged {
            cancel.check()?;
            warnings.push(format!("Some tags could not be written: {error}"));
        }
    }
    cancel.check()?;
    let checkpoint =
        |path: &Path,
         begin_commit: &mut dyn FnMut(Option<&Publication>) -> Result<(), AppError>| {
            let temporary = OwnedFile::capture(temporary.0.clone())?;
            let mut expected = temporary.clone();
            expected.path = path.to_owned();
            let previous = match fs::symlink_metadata(path) {
                Ok(_) => Some(OwnedFile::capture(path.to_owned())?),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(io(e)),
            };
            begin_commit(Some(&Publication {
                expected,
                previous,
                temporary,
                sidecars: sidecars.to_vec(),
                warning: (!warnings.is_empty()).then(|| warnings.join("；")),
            }))
        };
    let destination = match job.settings.overwrite {
        Overwrite::Replace => {
            if fs::symlink_metadata(&destination)
                .is_ok_and(|meta| !meta.is_file() || meta.file_type().is_symlink())
            {
                return Err(AppError::Conflict(
                    "The destination is not a regular file".into(),
                ));
            }
            checkpoint(&destination, &mut begin_commit)?;
            crate::atomic_file::replace(&temporary.0, &destination).map_err(io)?;
            destination
        }
        Overwrite::Rename | Overwrite::Skip => {
            let mut published = None;
            for number in 0..10000 {
                let path = if number == 0 {
                    destination.clone()
                } else {
                    dir.join(format!("{stem} ({number}).{extension}"))
                };
                checkpoint(&path, &mut begin_commit)?;
                // Windows rename is no-clobber and also supports exFAT volumes.
                match publish_new(&temporary.0, &path) {
                    Ok(()) => {
                        published = Some(path);
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        if job.settings.overwrite == Overwrite::Skip {
                            return Ok(Published {
                                path,
                                owned: vec![],
                                warning: Some(
                                    "A file with this name already exists and was skipped".into(),
                                ),
                            });
                        }
                    }
                    Err(e) => return Err(io(e)),
                }
            }
            published.ok_or_else(|| AppError::Conflict("Too many files share this name".into()))?
        }
    };
    let mut result = Published {
        owned: vec![OwnedFile::capture(destination.clone())?],
        path: destination,
        warning: (!warnings.is_empty()).then(|| warnings.join("；")),
    };
    write_sidecars(&mut result, sidecars);
    Ok(result)
}

fn publish_new(temporary: &Path, destination: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
        let from: Vec<_> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<_> = destination
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        // Omitting MOVEFILE_REPLACE_EXISTING preserves a concurrently created file.
        // SAFETY: both pointers reference live, NUL-terminated UTF-16 buffers;
        // MoveFileExW does not retain them after this synchronous call.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
    #[cfg(not(windows))]
    {
        fs::hard_link(temporary, destination)
    }
}

fn write_sidecars(result: &mut Published, sidecars: &[(String, String)]) {
    let mut warnings = result.warning.take().into_iter().collect::<Vec<_>>();
    for (extension, text) in sidecars {
        let path = result.path.with_extension(extension);
        // Sidecars never overwrite an unrelated existing lyric file.
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(error) = file
                    .write_all(text.as_bytes())
                    .and_then(|_| file.sync_all())
                {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    warnings.push(format!("Could not write the lyrics file: {error}"));
                } else {
                    match OwnedFile::capture(path) {
                        Ok(owned) => result.owned.push(owned),
                        Err(error) => warnings.push(error.to_string()),
                    }
                }
            }
            Err(error) => warnings.push(format!("Lyrics file was not written: {error}")),
        }
    }
    result.warning = if warnings.is_empty() {
        None
    } else {
        Some(warnings.join("；"))
    };
}
fn io(error: std::io::Error) -> AppError {
    AppError::Failed(format!("Download file operation failed: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream_quality::{NcmQuality, QqQuality, QualityPreference, StreamQuality};
    #[test]
    fn windows_names_are_single_safe_components() {
        for (input, expected) in [
            ("CON.txt", "_CON.txt"),
            ("..", "未命名"),
            ("a/b:c?", "a_b_c_"),
            (" LPT1. ", "_LPT1"),
            ("COM¹", "_COM¹"),
            ("正常曲名", "正常曲名"),
        ] {
            assert_eq!(component(input), expected);
        }
        assert_eq!(component(&"歌".repeat(200)).chars().count(), 80);
    }

    fn fixture() -> (PathBuf, DownloadJob) {
        let dir =
            std::env::temp_dir().join(format!("sumi-download-files-{}", rand::random::<u64>()));
        fs::create_dir_all(&dir).unwrap();
        let db = crate::app_database::AppDatabase::in_memory().unwrap();
        let settings = super::super::DownloadSettings {
            dir: Some(dir.clone()),
            file_name: FileName::Title,
            ..Default::default()
        };
        crate::application::downloads::enqueue_downloads(
            &db,
            vec![super::super::DownloadTrack {
                track_id: crate::TrackId::Ncm(42),
                title: "Song".into(),
                artist: "Artist".into(),
                album: "Album".into(),
                cover_url: None,
                duration_secs: None,
                download_max_level: None,
                provider_metadata: crate::track_metadata::ProviderTrackMetadata::Ncm,
            }],
            settings,
            None,
        )
        .unwrap();
        let job = db.claim_download(None).unwrap().unwrap();
        (dir, job)
    }

    #[test]
    fn publication_receipt_recovers_after_database_reopen_without_duplicate_audio() {
        let (dir, mut job) = fixture();
        let path = dir.join("jobs.sqlite3");
        let db = crate::app_database::AppDatabase::open(&path).unwrap();
        crate::application::downloads::enqueue_downloads(
            &db,
            vec![job.track.clone()],
            job.settings.clone(),
            None,
        )
        .unwrap();
        job = db.claim_download(None).unwrap().unwrap();
        job.root_id = Some(17);
        job.actual_quality = Some(StreamQuality::Ncm(NcmQuality::Lossless));
        let part = dir.join("audio.part");
        fs::write(&part, b"ID3receipt").unwrap();
        let published = publish(
            &job,
            &part,
            "mp3",
            &Default::default(),
            &[("lrc".into(), "text".into())],
            &Cancellation::default(),
            |receipt| {
                let mut saved = job.clone();
                saved.publication = receipt.cloned();
                assert!(db.store_download(&saved).unwrap().is_some());
                Ok(())
            },
        )
        .unwrap();
        // Simulate process exit after audio publication and before queue completion.
        fs::remove_file(published.path.with_extension("lrc")).unwrap();
        drop(db);
        let db = crate::app_database::AppDatabase::open(&path).unwrap();
        db.recover_downloads().unwrap();
        let mut recovered = db.download_publications().unwrap().remove(0);
        let saved = recovered
            .publication
            .take()
            .unwrap()
            .recover()
            .unwrap()
            .unwrap();
        assert_eq!(fs::read(&saved.path).unwrap(), b"ID3receipt");
        assert_eq!(
            fs::read_to_string(saved.path.with_extension("lrc")).unwrap(),
            "text"
        );
        assert!(!dir.join("Song (1).mp3").exists());
        let saved_path = saved.path.clone();
        super::super::completion::complete_publication(
            &db,
            &super::super::snapshot::FileSnapshot::default(),
            &mut recovered,
            saved,
        )
        .unwrap();
        assert_eq!(
            db.online_track_source_for_path(&saved_path.to_string_lossy())
                .unwrap()
                .unwrap()
                .track_id,
            job.track.track_id
        );
        db.clear_completed_downloads().unwrap();
        assert_eq!(
            crate::application::downloaded_files::find_file(
                &db,
                job.track.track_id,
                QualityPreference::Lossless
            )
            .unwrap()
            .unwrap()
            .path,
            saved_path
        );
        assert_eq!(db.download_scan_roots().unwrap(), vec![17]);
        assert_eq!(
            crate::application::downloads::enqueue_downloads(
                &db,
                vec![job.track.clone()],
                job.settings.clone(),
                None
            )
            .unwrap()
            .existing,
            1
        );
        fs::write(&saved_path, b"a different file replaced the download").unwrap();
        assert!(
            crate::application::downloaded_files::find_file(
                &db,
                job.track.track_id,
                QualityPreference::Lossless
            )
            .unwrap()
            .is_none()
        );
        assert!(
            crate::application::downloaded_files::available_files(&db)
                .unwrap()
                .is_empty()
        );
        drop(db);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reuse_checks_quality_and_fingerprint_even_when_completed_history_remains() {
        use super::super::{downloaded_files, enqueue_downloads};
        let (directory, fixture_job) = fixture();
        let database = crate::app_database::AppDatabase::in_memory().unwrap();
        let mut saved_paths = Vec::new();
        for quality in [NcmQuality::Exhigh, NcmQuality::Lossless, NcmQuality::Hires] {
            // Keep admission separate from actual output quality (servers may fall back).
            let settings = super::super::DownloadSettings {
                quality: QualityPreference::NcmMaster,
                ..fixture_job.settings.clone()
            };
            enqueue_downloads(&database, vec![fixture_job.track.clone()], settings, None).unwrap();
            let mut job = database.claim_download(None).unwrap().unwrap();
            let path = directory.join(format!("{}.flac", quality.code()));
            fs::write(&path, quality.code().as_bytes()).unwrap();
            job.complete();
            job.actual_quality = Some(StreamQuality::Ncm(quality));
            job.file_path = Some(path.clone());
            job.owned_files = vec![OwnedFile::capture(path.clone()).unwrap()];
            database.store_download(&job).unwrap();
            saved_paths.push(path);
        }
        let id = fixture_job.track.track_id;
        let find = |quality| downloaded_files::find_file(&database, id, quality).unwrap();
        assert_eq!(
            find(QualityPreference::Lossless).unwrap().quality,
            StreamQuality::Ncm(NcmQuality::Hires)
        );
        assert_eq!(
            downloaded_files::find_available_file(&database, id)
                .unwrap()
                .unwrap()
                .quality,
            StreamQuality::Ncm(NcmQuality::Hires)
        );
        fs::write(&saved_paths[2], b"replaced by an unrelated file").unwrap();
        assert_eq!(
            find(QualityPreference::Lossless).unwrap().quality,
            StreamQuality::Ncm(NcmQuality::Lossless)
        );
        assert_eq!(
            downloaded_files::find_available_file(&database, id)
                .unwrap()
                .unwrap()
                .quality,
            StreamQuality::Ncm(NcmQuality::Lossless)
        );
        fs::remove_file(&saved_paths[1]).unwrap();
        assert!(find(QualityPreference::Lossless).is_none());
        assert_eq!(
            downloaded_files::available_files(&database).unwrap().len(),
            1
        );
        let result = enqueue_downloads(
            &database,
            vec![fixture_job.track],
            super::super::DownloadSettings {
                quality: QualityPreference::NcmMaster,
                ..fixture_job.settings
            },
            None,
        )
        .unwrap();
        // A completed path exists but failed its fingerprint/quality. History
        // cannot bypass validation and suppress the required new download.
        assert_eq!((result.added, result.existing), (1, 0));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn qq_download_quality_survives_reopen_and_drives_reuse_without_aliases() {
        use super::super::{downloaded_files, enqueue_downloads};
        let (directory, fixture_job) = fixture();
        let path = directory.join("qq-jobs.sqlite3");
        let database = crate::app_database::AppDatabase::open(&path).unwrap();
        let mut track = fixture_job.track;
        track.track_id = crate::TrackId::from_parts("qq", "001qvvgF38HVc4").unwrap();
        track.provider_metadata = crate::track_metadata::ProviderTrackMetadata::Qq {
            numeric_song_id: Some("42".into()),
            media_mid: Some("media-42".into()),
        };
        for (requested, actual, filename) in [
            (QualityPreference::Exhigh, QqQuality::Mp3_320, "qq-hq.mp3"),
            (QualityPreference::Hires, QqQuality::HiRes, "qq-hires.flac"),
        ] {
            let settings = super::super::DownloadSettings {
                quality: requested,
                ..fixture_job.settings.clone()
            };
            enqueue_downloads(&database, vec![track.clone()], settings, Some(10)).unwrap();
            let mut job = database.claim_download(Some(10)).unwrap().unwrap();
            let audio = directory.join(filename);
            fs::write(&audio, filename.as_bytes()).unwrap();
            job.actual_quality = Some(StreamQuality::Qq(actual));
            super::super::completion::complete_publication(
                &database,
                &super::super::snapshot::FileSnapshot::default(),
                &mut job,
                Published {
                    path: audio.clone(),
                    owned: vec![OwnedFile::capture(audio).unwrap()],
                    warning: None,
                },
            )
            .unwrap();
        }
        drop(database);

        let database = crate::app_database::AppDatabase::open(&path).unwrap();
        let hires =
            downloaded_files::find_file(&database, track.track_id, QualityPreference::Hires)
                .unwrap()
                .unwrap();
        assert_eq!(hires.quality, StreamQuality::Qq(QqQuality::HiRes));
        fs::remove_file(hires.path).unwrap();
        assert!(
            downloaded_files::find_file(&database, track.track_id, QualityPreference::Hires)
                .unwrap()
                .is_none()
        );
        let hq = downloaded_files::find_file(&database, track.track_id, QualityPreference::Exhigh)
            .unwrap()
            .unwrap();
        assert_eq!(hq.quality, StreamQuality::Qq(QqQuality::Mp3_320));
        assert!(
            downloaded_files::find_file(&database, track.track_id, QualityPreference::NcmMaster)
                .unwrap()
                .is_none()
        );
        let reused = enqueue_downloads(
            &database,
            vec![track],
            super::super::DownloadSettings {
                quality: QualityPreference::Exhigh,
                ..fixture_job.settings
            },
            Some(11),
        )
        .unwrap();
        assert_eq!((reused.added, reused.existing), (0, 1));
        drop(database);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn publication_collision_skip_cancel_and_stale_delete_are_safe() {
        let (dir, mut job) = fixture();
        let part = dir.join("download.part");
        fs::write(&part, b"ID3audio").unwrap();
        let target = dir.join("Song.mp3");
        fs::write(&target, b"original").unwrap();
        let cancel = Cancellation::default();
        let renamed = publish(
            &job,
            &part,
            "mp3",
            &Default::default(),
            &[("lrc".into(), "[00:01]text".into())],
            &cancel,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(renamed.path, dir.join("Song (1).mp3"));
        assert_eq!(renamed.owned.len(), 2);
        assert_eq!(fs::read(&target).unwrap(), b"original");
        fs::write(renamed.path.with_extension("lrc"), b"edited by user").unwrap();
        assert!(remove_owned(&renamed.owned).is_err());
        assert!(renamed.path.exists());
        job.settings.overwrite = Overwrite::Skip;
        let skipped = publish(
            &job,
            &part,
            "mp3",
            &Default::default(),
            &[],
            &cancel,
            |_| Ok(()),
        )
        .unwrap();
        assert!(skipped.owned.is_empty());
        job.settings.overwrite = Overwrite::Replace;
        assert!(
            publish(
                &job,
                &part,
                "mp3",
                &Default::default(),
                &[],
                &cancel,
                |_| Err(AppError::Cancelled)
            )
            .is_err()
        );
        assert_eq!(fs::read(&target).unwrap(), b"original");
        let replaced = publish(
            &job,
            &part,
            "mp3",
            &Default::default(),
            &[],
            &cancel,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"ID3audio");
        fs::write(&target, b"different file now").unwrap();
        assert!(replaced.owned[0].remove().is_err());
        fs::remove_file(renamed.path.with_extension("lrc")).unwrap();
        remove_owned(&renamed.owned).unwrap();
        assert!(!dir.join("Song (1).lrc").exists());
        assert!(fs::read_dir(&dir).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".sumi")
        }));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "requires generated SUMI_DOWNLOAD_FORMATS fixtures; PCM comparison follows"]
    fn downloaded_containers_roundtrip_tags_cover_and_lyrics() {
        let fixtures =
            PathBuf::from(std::env::var_os("SUMI_DOWNLOAD_FORMATS").expect("format fixtures"));
        for extension in ["mp3", "flac", "m4a"] {
            let (scratch, mut job) = fixture();
            job.settings.dir = Some(fixtures.join(format!("downloaded-{extension}")));
            let mut image_bytes = std::io::Cursor::new(vec![]);
            image::DynamicImage::new_rgb8(2, 2)
                .write_to(&mut image_bytes, image::ImageFormat::Png)
                .unwrap();
            let mut patch = crate::metadata::editor::Patch {
                cover: crate::metadata::editor::CoverChange::Replace(
                    image_bytes.into_inner().into(),
                ),
                ..Default::default()
            };
            for (index, value) in [
                (0, "下载标题"),
                (1, "歌手"),
                (2, "专辑"),
                (8, "[00:01.000]歌词"),
            ] {
                patch.fields[index] = Some(value.into());
            }
            let result = publish(
                &job,
                &fixtures.join(format!("original.{extension}")),
                extension,
                &patch,
                &[
                    ("lrc".into(), "[00:01.000]歌词".into()),
                    ("ttml".into(), "<tt/>".into()),
                ],
                &Cancellation::default(),
                |_| Ok(()),
            )
            .unwrap();
            assert!(
                result.warning.is_none(),
                "{extension}: {:?}",
                result.warning
            );
            let tags =
                crate::metadata::editor::read("fixture".into(), result.path.clone()).unwrap();
            assert_eq!(tags.fields.title, "下载标题", "{extension}");
            assert_eq!(tags.fields.artist, "歌手", "{extension}");
            assert_eq!(tags.fields.album, "专辑", "{extension}");
            assert_eq!(tags.fields.lyrics, "[00:01.000]歌词", "{extension}");
            assert!(tags.cover.is_some(), "{extension}");
            assert_eq!(result.owned.len(), 3);
            fs::remove_dir_all(scratch).unwrap();
        }
    }

    #[test]
    fn finalization_writes_tags_cover_lyrics_and_preserves_audio_payload() {
        let (dir, job) = fixture();
        let part = dir.join("download.part");
        let data = vec![0x24; 960];
        let mut wave = vec![];
        wave.extend_from_slice(b"RIFF");
        wave.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        wave.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        wave.extend_from_slice(&48000u32.to_le_bytes());
        wave.extend_from_slice(&96000u32.to_le_bytes());
        wave.extend_from_slice(b"\x02\0\x10\0data");
        wave.extend_from_slice(&(data.len() as u32).to_le_bytes());
        wave.extend_from_slice(&data);
        fs::write(&part, wave).unwrap();
        let mut image_bytes = std::io::Cursor::new(vec![]);
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut image_bytes, image::ImageFormat::Png)
            .unwrap();
        let mut patch = crate::metadata::editor::Patch::default();
        patch.fields[0] = Some("标题".into());
        patch.fields[1] = Some("歌手".into());
        patch.fields[2] = Some("专辑".into());
        patch.fields[8] = Some("[00:01.000]歌词".into());
        patch.cover =
            crate::metadata::editor::CoverChange::Replace(image_bytes.into_inner().into());
        let result = publish(
            &job,
            &part,
            "wav",
            &patch,
            &[
                ("lrc".into(), "[00:01.000]歌词".into()),
                ("ttml".into(), "<tt/>".into()),
            ],
            &Cancellation::default(),
            |_| Ok(()),
        )
        .unwrap();
        assert!(result.warning.is_none(), "{:?}", result.warning);
        let tags = crate::metadata::editor::read("test".into(), result.path.clone()).unwrap();
        assert_eq!(tags.fields.title, "标题");
        assert_eq!(tags.fields.artist, "歌手");
        assert_eq!(tags.fields.album, "专辑");
        assert_eq!(tags.fields.lyrics, "[00:01.000]歌词");
        assert!(tags.cover.is_some());
        let written = fs::read(&result.path).unwrap();
        assert!(written.windows(data.len()).any(|w| w == data));
        assert_eq!(result.owned.len(), 3);
        assert_eq!(
            fs::read_to_string(result.path.with_extension("lrc")).unwrap(),
            "[00:01.000]歌词"
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
