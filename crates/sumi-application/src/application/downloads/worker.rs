use super::{
    DownloadJob, MAX_FILE_BYTES, StopIntent,
    completion::complete_publication,
    files, network, source,
    transfer::{self, Meter, Resume},
};
use crate::{
    app_database::{LibraryRootScanStatus, LibraryRootSourceKind},
    application::{AppError, changes::Domain, jobs::Cancellation, state::AppState},
};
use parking_lot::Mutex;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

#[derive(Default)]
pub(crate) struct DownloadState {
    pub wake: tokio::sync::Notify,
    pub active: Mutex<Option<Active>>,
    pub(super) files: super::snapshot::FileSnapshot,
}

pub(crate) struct Active {
    pub id: i64,
    pub cancel: Cancellation,
    pub meter: Arc<Meter>,
    pub stop: StopIntent,
    pub committing: bool,
}
pub(super) fn part(state: &AppState, id: i64) -> PathBuf {
    state
        .runtime_paths
        .app_data_dir
        .join("downloads")
        .join(format!("{id}.part"))
}

pub(super) async fn control<T: Send + 'static>(
    state: &Arc<AppState>,
    operation: impl FnOnce(&Arc<AppState>) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    let owned = state.clone();
    state
        .control
        .submit_wait(move || operation(&owned))
        .await?
        .result()
        .await
}

pub(crate) fn spawn_supervisor(state: &Arc<AppState>) -> tokio::task::JoinHandle<()> {
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            match supervise(&state).await {
                Ok(()) => break,
                Err(error) => log::error!("Download supervisor: {error}"),
            }
            // A transient database/control failure must not permanently strand
            // the queue. Recovery reconciles any saved publication first.
            state.downloads.active.lock().take();
            tokio::select! {
                _ = state.closing.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_secs(2)) => {},
            }
        }
    })
}
async fn supervise(state: &Arc<AppState>) -> Result<(), AppError> {
    control(state, |s| {
        s.app_db.recover_downloads().map_err(AppError::from)?;
        s.changes.publish(&[Domain::Downloads]);
        Ok(())
    })
    .await?;
    recover_publications(state).await?;
    let mut scans = super::scans::ScanDrain::default();
    loop {
        if state.closing.is_cancelled() {
            break;
        }
        let claimed = control(state, |s| {
            if !s.download_settings.get().enabled {
                return Ok(None);
            }
            let account = s.app_db.active_ncm_account().map_err(AppError::from)?;
            let job = s
                .app_db
                .claim_download(account.as_ref().map(|a| a.user_id))
                .map_err(AppError::from)?;
            let Some(job) = job else { return Ok(None) };
            let cancel = Cancellation::default();
            let meter = Arc::new(Meter::new(job.id));
            *s.downloads.active.lock() = Some(Active {
                id: job.id,
                cancel: cancel.clone(),
                meter: meter.clone(),
                stop: StopIntent::Shutdown,
                committing: false,
            });
            s.changes.publish(&[Domain::Downloads]);
            Ok(Some((job, account.map(|a| a.cookie), cancel, meter)))
        })
        .await?;
        if let Some((mut job, cookie, cancel, meter)) = claimed {
            let result = {
                let operation = run(state, &mut job, cookie.as_deref(), &cancel, &meter);
                tokio::pin!(operation);
                tokio::select! {
                    result = &mut operation => result,
                    _ = state.closing.cancelled() => { cancel.cancel(); operation.await },
                }
            };
            let received = meter.received.load(Ordering::Relaxed);
            let total = meter.total.load(Ordering::Relaxed);
            let (job_id, retain_partial) = control(state, move |s| {
                let active = s.downloads.active.lock().take();
                // Keep the last pre-publication checkpoint if finalization failed.
                job.publication = s
                    .app_db
                    .download_job(job.id)
                    .map_err(AppError::from)?
                    .and_then(|saved| saved.publication);
                job.received = received;
                job.total = (total > 0).then_some(total);
                match result {
                    Ok(published) => {
                        complete_publication(&s.app_db, &s.downloads.files, &mut job, published)?;
                        s.changes.publish(&[Domain::Downloads, Domain::Catalog]);
                        return Ok((job.id, job.retains_partial_file()));
                    }
                    Err(AppError::Cancelled) => {
                        job.stopped(active.map_or(StopIntent::Shutdown, |a| a.stop));
                    }
                    Err(error) => {
                        job.fail(error.to_string());
                    }
                }
                s.app_db.store_download(&job).map_err(AppError::from)?;
                s.changes.publish(&[Domain::Downloads]);
                Ok((job.id, job.retains_partial_file()))
            })
            .await?;
            let partial = part(state, job_id);
            if !retain_partial {
                let _ = tokio::fs::remove_file(&partial).await;
            }
            continue;
        }
        scans.admit(state).await?;
        tokio::select! {
            _ = state.closing.cancelled() => break,
            _ = state.downloads.wake.notified() => {},
            result = scans.completed() => {
                if let Err(error) = result {
                    log::warn!("Download root scan: {error}");
                }
                scans.release();
            },
            _ = tokio::time::sleep(Duration::from_secs(2)) => {},
        }
    }
    Ok(())
}

async fn run(
    state: &Arc<AppState>,
    job: &mut DownloadJob,
    cookie: Option<&str>,
    cancel: &Cancellation,
    meter: &Arc<Meter>,
) -> Result<crate::download::Published, AppError> {
    if let Some(publication) = job.publication.take()
        && let Some(published) = tokio::task::spawn_blocking(move || publication.recover())
            .await
            .map_err(|e| AppError::Failed(e.to_string()))??
    {
        return Ok(published);
    }
    let path = part(state, job.id);
    tokio::fs::create_dir_all(
        path.parent()
            .ok_or_else(|| AppError::Failed("Invalid temporary download folder".into()))?,
    )
    .await
    .map_err(|e| AppError::Failed(e.to_string()))?;
    let root_path = job
        .settings
        .dir
        .clone()
        .ok_or_else(|| AppError::InvalidInput("Choose a download folder".into()))?;
    let root_id = control(state, move |s| {
        let path = root_path.to_string_lossy();
        if let Some(root) = s
            .app_db
            .library_root_by_identity(LibraryRootSourceKind::Local, None, &path)
            .map_err(AppError::Database)?
        {
            return Ok(root.root_id);
        }
        let id = s
            .app_db
            .upsert_library_root(
                None,
                &path,
                LibraryRootSourceKind::Local,
                "下载",
                LibraryRootScanStatus::Idle,
            )
            .map_err(AppError::Database)?;
        s.changes.publish(&[Domain::Catalog]);
        Ok(id)
    })
    .await?;
    job.root_id = Some(root_id);
    let maximum = quota(&path).await?;
    let cache = state.online.ncm_audio_cache.clone();
    let cache_path = path.clone();
    let cache_cancel = cancel.clone();
    let track = job.track.track_id;
    let quality = job.quality;
    let cached = if track.ncm().is_some() {
        tokio::task::spawn_blocking(move || {
            copy_cache(&cache, track, &quality, &cache_path, &cache_cancel, maximum)
        })
        .await
        .map_err(|e| AppError::Failed(e.to_string()))??
    } else {
        None
    };
    let extension;
    if let Some((level, ext, bytes)) = cached {
        job.actual_quality = Some(level);
        meter.update(bytes, bytes);
        extension = ext;
    } else {
        let client = state.network.clients.load_full().download.clone();
        let provider_client = state.network.clients.load_full().provider.clone();
        let mut resume = Resume {
            validator: job.validator.clone(),
        };
        let mut url_refreshed = false;
        let received = loop {
            let source = if job.track.track_id.ncm().is_none() {
                let resolved = crate::application::provider_accounts::resolve_provider_stream(
                    state,
                    job.track.track_id,
                    Some(job.track.provider_metadata.clone()),
                    Some(job.quality),
                    false,
                    cancel,
                )
                .await?;
                source::Source {
                    url: resolved.url,
                    quality: resolved.quality,
                }
            } else {
                source::resolve(
                    state.online.ncm_client.clone(),
                    &provider_client,
                    job,
                    cookie,
                    cancel,
                )
                .await?
            };
            let source_url = reqwest::Url::parse(&source.url)
                .map_err(|_| AppError::Upstream("Invalid download URL".into()))?;
            network::validate_destination(&source_url)
                .await
                .map_err(AppError::Upstream)?;
            if job.actual_quality.is_some_and(|q| q != source.quality) {
                resume.validator = None;
            }
            job.actual_quality = Some(source.quality);
            let saved = job.clone();
            let checkpoint_state = state.clone();
            let result = transfer::download(
                transfer::Transfer {
                    client: &client,
                    url: &source.url,
                    path: &path,
                    meter,
                    cancel,
                    idle: Duration::from_secs(30),
                    maximum,
                },
                &mut resume,
                move |validator| {
                    let state = checkpoint_state.clone();
                    let mut job = saved.clone();
                    job.validator = validator;
                    Box::pin(async move {
                        control(&state, move |s| {
                            s.app_db.store_download(&job).map_err(AppError::from)?;
                            Ok(())
                        })
                        .await
                    })
                },
            )
            .await;
            job.validator = resume.validator.clone();
            match result {
                Ok(received) => break received,
                Err(transfer::TransferError::ExpiredUrl(_)) if !url_refreshed => {
                    url_refreshed = true;
                }
                Err(error) => return Err(error.into()),
            }
        };
        job.received = received.bytes;
        extension = received.extension;
    }
    let (patch, sidecars, warning) = super::metadata::prepare(state, job, cookie, cancel).await?;
    // Preserve preparation warnings in the publication checkpoint for recovery.
    job.warning = warning;
    let saved = job.clone();
    let owned = state.clone();
    let cancellation = cancel.clone();
    let id = job.id;
    let runtime = tokio::runtime::Handle::current();
    let published = tokio::task::spawn_blocking(move || {
        files::publish(
            &saved,
            &path,
            &extension,
            &patch,
            &sidecars,
            &cancellation,
            |publication| {
                let mut checkpoint = saved.clone();
                checkpoint.publication = publication.cloned();
                runtime.block_on(control(&owned, move |s| {
                    let mut active = s.downloads.active.lock();
                    let active = active
                        .as_mut()
                        .filter(|a| a.id == id)
                        .ok_or(AppError::Cancelled)?;
                    // A later shutdown cannot roll back an already started commit.
                    if !active.committing {
                        active.cancel.check()?;
                    }
                    if s.app_db
                        .store_download(&checkpoint)
                        .map_err(AppError::from)?
                        .is_none()
                    {
                        return Err(AppError::Conflict("The download task has changed".into()));
                    }
                    active.committing = true;
                    Ok(())
                }))
            },
        )
    })
    .await
    .map_err(|e| AppError::Failed(e.to_string()))??;
    Ok(published)
}

async fn recover_publications(state: &Arc<AppState>) -> Result<(), AppError> {
    let jobs = control(state, |s| {
        s.app_db.download_publications().map_err(AppError::from)
    })
    .await?;
    for mut job in jobs {
        let publication = job.publication.clone().expect("queried publication");
        let recovered = tokio::task::spawn_blocking(move || publication.recover())
            .await
            .map_err(|e| AppError::Failed(e.to_string()))?;
        control(state, move |s| {
            match recovered {
                Ok(Some(published)) => {
                    complete_publication(&s.app_db, &s.downloads.files, &mut job, published)?;
                    s.changes.publish(&[Domain::Downloads, Domain::Catalog]);
                    return Ok(());
                }
                Ok(None) => {
                    job.publication = None;
                }
                Err(error) => {
                    job.fail(error.to_string());
                }
            }
            s.app_db.store_download(&job).map_err(AppError::from)?;
            s.changes.publish(&[Domain::Downloads, Domain::Catalog]);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

async fn quota(path: &Path) -> Result<u64, AppError> {
    let directory = path
        .parent()
        .ok_or_else(|| AppError::Failed("Invalid temporary download folder".into()))?;
    // The supervisor runs one transfer at a time. Other jobs can lose their
    // partial files on the control lane, so sample usage at each admission.
    let used = directory_usage_excluding(directory, path.file_name()).await?;
    let available = (2 * MAX_FILE_BYTES)
        .saturating_sub(used)
        .min(MAX_FILE_BYTES);
    if available == 0 {
        Err(AppError::Failed(
            "Temporary downloads reached 4 GiB. Cancel paused tasks you no longer need".into(),
        ))
    } else {
        Ok(available)
    }
}

async fn directory_usage_excluding(
    directory: &Path,
    excluded: Option<&std::ffi::OsStr>,
) -> Result<u64, AppError> {
    let failure = |error| {
        AppError::Failed(format!(
            "Failed to read download usage in {}: {error}",
            directory.display()
        ))
    };
    let mut entries = tokio::fs::read_dir(directory).await.map_err(failure)?;
    let mut bytes = 0u64;
    while let Some(entry) = entries.next_entry().await.map_err(failure)? {
        if excluded.is_some_and(|name| entry.file_name() == name) {
            continue;
        }
        match entry.metadata().await {
            Ok(metadata) if metadata.is_file() => bytes = bytes.saturating_add(metadata.len()),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(failure(error)),
        }
    }
    Ok(bytes)
}

fn copy_cache(
    cache: &crate::application::online::audio_cache::NcmAudioCache,
    track: crate::TrackId,
    quality: &crate::stream_quality::QualityPreference,
    path: &std::path::Path,
    cancel: &Cancellation,
    maximum: u64,
) -> Result<Option<(crate::stream_quality::StreamQuality, String, u64)>, AppError> {
    use std::{
        fs::OpenOptions,
        io::{Read, Write},
    };
    if path.metadata().is_ok_and(|m| m.len() > 0) {
        return Ok(None);
    }
    if track.ncm().is_none() {
        return Ok(None);
    }
    let Some(cached) = cache.lookup(track, quality.ncm().code()) else {
        return Ok(None);
    };
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    // Windows denies deletion/replacement while copied; on Unix the descriptor
    // retains the inode even if cache eviction unlinks its name.
    let Ok(mut input) = options.open(&cached.path) else {
        return Ok(None);
    };
    let size = input
        .metadata()
        .map_err(|e| AppError::Failed(e.to_string()))?
        .len();
    if size == 0 || size > maximum {
        return Ok(None);
    }
    let mut output = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map_err(|e| AppError::Failed(e.to_string()))?;
    let mut buffer = [0u8; 65536];
    let mut copied = 0;
    loop {
        cancel.check()?;
        let count = input
            .read(&mut buffer)
            .map_err(|e| AppError::Failed(e.to_string()))?;
        if count == 0 {
            break;
        }
        copied += count as u64;
        if copied > maximum {
            return Err(AppError::Failed(
                "The cached file exceeds the download space limit".into(),
            ));
        }
        output
            .write_all(&buffer[..count])
            .map_err(|e| AppError::Failed(e.to_string()))?;
    }
    output
        .sync_all()
        .map_err(|e| AppError::Failed(e.to_string()))?;
    if copied != size {
        return Err(AppError::Failed(
            "The cached file changed during copying".into(),
        ));
    }
    Ok(Some((
        crate::stream_quality::StreamQuality::Ncm(
            crate::stream_quality::NcmQuality::parse(&cached.level)
                .ok_or_else(|| AppError::Failed("Unknown cached NetEase quality".into()))?,
        ),
        cached
            .path
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or("mp3")
            .into(),
        copied,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::AppServices;
    use crate::stream_quality::{NcmQuality, StreamQuality};
    #[tokio::test]
    async fn quota_usage_excludes_resumed_file_and_observes_removed_parts() {
        let directory =
            std::env::temp_dir().join(format!("sumi-download-quota-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&directory).unwrap();
        let resumed = directory.join("1.part");
        let cancelled = directory.join("2.part");
        std::fs::write(&resumed, b"resume").unwrap();
        std::fs::write(&cancelled, b"cancel").unwrap();
        std::fs::write(directory.join("complete.flac"), b"complete").unwrap();

        let used = || directory_usage_excluding(&directory, resumed.file_name());
        assert_eq!(used().await.unwrap(), 14);
        std::fs::remove_file(cancelled).unwrap();
        assert_eq!(used().await.unwrap(), 8);

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn cached_download_finishes_without_network_then_supervisor_joins() {
        let dir =
            std::env::temp_dir().join(format!("sumi-download-worker-{}", rand::random::<u64>()));
        let state = crate::application::test_support::test_app_state_for_analysis(&dir, 30, 1);
        let cache = state.runtime_paths.cache_dir.join("ncm-audio");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("42_lossless.mp3"), b"ID3fixture").unwrap();
        state
            .download_settings
            .change(
                |s| {
                    s.enabled = true;
                    s.dir = Some(dir.join("music"));
                    s.embed_cover = false;
                    s.embed_meta = false;
                    s.embed_lyric = false;
                    Ok(())
                },
                |_| {},
            )
            .unwrap();
        let app = AppServices::from_state(&state);
        let initial_files = app
            .downloads()
            .downloaded_snapshot(false, Cancellation::default())
            .unwrap()
            .result()
            .await
            .unwrap();
        assert!(initial_files.ids.is_empty());
        app.downloads()
            .enqueue(
                vec![super::super::DownloadTrack {
                    track_id: crate::TrackId::Ncm(42),
                    title: "Cache fixture".into(),
                    artist: "Artist".into(),
                    album: "Album".into(),
                    cover_url: None,
                    duration_secs: Some(1.),
                    download_max_level: None,
                    provider_metadata: crate::track_metadata::ProviderTrackMetadata::Ncm,
                }],
                None,
            )
            .unwrap()
            .result()
            .await
            .unwrap();
        let task = spawn_supervisor(&state);
        let done = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let page = app
                    .downloads()
                    .page(super::super::Filter::Done, 0, 20)
                    .unwrap()
                    .result()
                    .await
                    .unwrap();
                if let Some(job) = page.jobs.into_iter().next() {
                    break job;
                }
                let errors = app
                    .downloads()
                    .page(super::super::Filter::Errors, 0, 20)
                    .unwrap()
                    .result()
                    .await
                    .unwrap();
                assert!(errors.jobs.is_empty(), "{:?}", errors.jobs);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(done.file_path.as_ref().unwrap()).unwrap(),
            b"ID3fixture"
        );
        assert_eq!(
            done.actual_quality,
            Some(StreamQuality::Ncm(NcmQuality::Lossless))
        );
        assert_eq!(done.received, 10);
        let completed_files = app
            .downloads()
            .downloaded_snapshot(false, Cancellation::default())
            .unwrap()
            .result()
            .await
            .unwrap();
        assert!(completed_files.ids.contains(&crate::TrackId::Ncm(42)));
        assert!(completed_files.revision > initial_files.revision);
        let output = done.file_path.unwrap();
        assert!(
            state
                .app_db
                .online_track_source_for_path(&output.to_string_lossy())
                .unwrap()
                .is_some()
        );
        app.downloads()
            .action(done.id, super::super::Action::Remove)
            .unwrap()
            .result()
            .await
            .unwrap();
        assert!(!output.exists());
        let removed_files = app
            .downloads()
            .downloaded_snapshot(false, Cancellation::default())
            .unwrap()
            .result()
            .await
            .unwrap();
        assert!(removed_files.ids.is_empty());
        assert!(removed_files.revision > completed_files.revision);
        // Reusing the old path must not restore an identity after removal.
        std::fs::write(&output, b"a replacement file").unwrap();
        assert!(
            crate::application::downloaded_files::available_files(&state.app_db)
                .unwrap()
                .is_empty()
        );
        state.closing.cancel();
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        assert!(state.downloads.active.lock().is_none());
        drop(app);
        drop(state);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn pending_scan_allows_new_download_claim_and_close_retains_intent() {
        let dir =
            std::env::temp_dir().join(format!("sumi-download-scan-wake-{}", rand::random::<u64>()));
        let state = crate::application::test_support::test_app_state_for_analysis(&dir, 30, 1);
        let cache = state.runtime_paths.cache_dir.join("ncm-audio");
        std::fs::create_dir_all(&cache).unwrap();
        for id in [42, 43] {
            std::fs::write(cache.join(format!("{id}_lossless.mp3")), b"ID3fixture").unwrap();
        }
        state
            .download_settings
            .change(
                |settings| {
                    settings.enabled = true;
                    settings.dir = Some(dir.join("music"));
                    settings.embed_meta = false;
                    settings.embed_cover = false;
                    settings.embed_lyric = false;
                    Ok(())
                },
                |_| {},
            )
            .unwrap();
        let (entered, waiting) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        state.library_scans.hold_next_for_test(move || {
            let _ = entered.send(());
            let _ = held.recv_timeout(Duration::from_secs(10));
        });
        let app = AppServices::from_state(&state);
        let track = |id| super::super::DownloadTrack {
            track_id: crate::TrackId::Ncm(id),
            title: format!("Song {id}"),
            artist: "Artist".into(),
            album: "Album".into(),
            cover_url: None,
            duration_secs: None,
            download_max_level: None,
            provider_metadata: crate::track_metadata::ProviderTrackMetadata::Ncm,
        };
        app.downloads()
            .enqueue(vec![track(42)], None)
            .unwrap()
            .result()
            .await
            .unwrap();
        let supervisor = spawn_supervisor(&state);
        tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .unwrap()
            .unwrap();
        // Notify while the existing scan is still held in the real scan worker.
        app.downloads()
            .enqueue(vec![track(43)], None)
            .unwrap()
            .result()
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let page = app
                    .downloads()
                    .page(super::super::Filter::Done, 0, 20)
                    .unwrap()
                    .result()
                    .await
                    .unwrap();
                if page.jobs.len() == 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("a held scan must not strand a newly admitted download");
        assert_eq!(state.app_db.download_scan_roots().unwrap().len(), 1);
        state.closing.cancel();
        tokio::time::timeout(Duration::from_secs(1), supervisor)
            .await
            .unwrap()
            .unwrap();
        assert!(!state.app_db.download_scan_roots().unwrap().is_empty());
        // The existing scan owner, rather than an extra download task, joins it.
        state.library_scans.close();
        let _ = release.send(());
        state.library_scans.drain().await.unwrap();
        drop(app);
        drop(state);
        let _ = std::fs::remove_dir_all(dir);
    }
}
