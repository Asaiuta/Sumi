use super::{
    files, source,
    transfer::{self, Meter, Resume},
    DownloadJob, Status, MAX_FILE_BYTES,
};
use crate::application::{
    changes::Domain, jobs::Cancellation, state::AppState, AppError, AppServices,
};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

#[derive(Default)]
pub(crate) struct DownloadState {
    pub wake: tokio::sync::Notify,
    pub active: Mutex<Option<Active>>,
    quota: Mutex<HashMap<PathBuf, DirectoryUsage>>,
}

#[derive(Default)]
struct DirectoryUsage {
    bytes: u64,
    files: HashMap<PathBuf, u64>,
}

impl DirectoryUsage {
    fn bytes_excluding(&self, path: &Path) -> u64 {
        self.bytes
            .saturating_sub(self.files.get(path).copied().unwrap_or(0))
    }

    fn update_file(&mut self, path: PathBuf, size: Option<u64>) {
        let previous = self.files.remove(&path).unwrap_or(0);
        self.bytes = self.bytes.saturating_sub(previous);
        if let Some(size) = size {
            self.bytes = self.bytes.saturating_add(size);
            self.files.insert(path, size);
        }
    }
}
pub(crate) struct Active {
    pub id: i64,
    pub cancel: Cancellation,
    pub meter: Arc<Meter>,
    pub stop: Status,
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
        s.app_db.recover_downloads().map_err(AppError::Failed)?;
        s.changes.publish(&[Domain::Downloads]);
        Ok(())
    })
    .await?;
    recover_publications(state).await?;
    let mut next_scan = tokio::time::Instant::now();
    loop {
        if state.closing.is_cancelled() {
            break;
        }
        let claimed = control(state, |s| {
            if !s.download_settings.get().enabled {
                return Ok(None);
            }
            let account = s.app_db.active_ncm_account().map_err(AppError::Failed)?;
            let job = s
                .app_db
                .claim_download(account.as_ref().map(|a| a.user_id))
                .map_err(AppError::Failed)?;
            let Some(job) = job else { return Ok(None) };
            let cancel = Cancellation::default();
            let meter = Arc::new(Meter::default());
            *s.downloads.active.lock() = Some(Active {
                id: job.id,
                cancel: cancel.clone(),
                meter: meter.clone(),
                stop: Status::Queued,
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
            let root = control(state, move |s| {
                let active = s.downloads.active.lock().take();
                // Keep the last pre-publication checkpoint if finalization failed.
                job.publication = s
                    .app_db
                    .download_job(job.id)
                    .map_err(AppError::Failed)?
                    .and_then(|saved| saved.publication);
                job.received = received;
                job.total = (total > 0).then_some(total);
                match result {
                    Ok(()) => {
                        job.status = Status::Done;
                        job.error = None;
                    }
                    Err(AppError::Cancelled) => {
                        job.status = active.map_or(Status::Queued, |a| a.stop);
                    }
                    Err(error) => {
                        job.status = Status::Failed;
                        job.error = Some(error.to_string());
                    }
                }
                if job.status == Status::Done {
                    job.publication = None;
                }
                s.app_db.store_download(&job).map_err(AppError::Failed)?;
                s.changes.publish(&[Domain::Downloads]);
                Ok((job.id, job.status, job.root_id))
            })
            .await?;
            if matches!(root.1, Status::Done | Status::Cancelled) {
                let _ = tokio::fs::remove_file(part(state, root.0)).await;
            }
            reconcile_quota(state.clone(), part(state, root.0)).await;
            continue;
        }
        let roots = control(state, |s| {
            s.app_db.download_scan_roots().map_err(AppError::Failed)
        })
        .await?;
        if !roots.is_empty() && tokio::time::Instant::now() >= next_scan {
            let app = AppServices::from_state(state);
            for root in roots {
                match app.analysis().rescan_library(
                    root,
                    crate::application::analysis::library::LibraryScanMode::Incremental,
                ) {
                    Ok(ticket) => match ticket.result().await {
                        Ok(started) => {
                            use crate::application::analysis::tasks::{TaskKind, TaskStatus};
                            loop {
                                if state.closing.is_cancelled() {
                                    return Ok(());
                                }
                                let status = match app
                                    .analysis()
                                    .task(started.task_id, TaskKind::LibraryScan)
                                {
                                    Ok(ticket) => ticket.result().await.map(|task| task.status),
                                    Err(error) => Err(error),
                                };
                                match status {
                                    Ok(TaskStatus::Success) => {
                                        control(state, move |s| {
                                            s.app_db
                                                .finish_download_scan(root)
                                                .map_err(AppError::Failed)
                                        })
                                        .await?;
                                        break;
                                    }
                                    Ok(status) if !status.is_terminal() => {}
                                    _ => break,
                                }
                                tokio::select! {
                                    _ = state.closing.cancelled() => return Ok(()),
                                    _ = tokio::time::sleep(Duration::from_millis(250)) => {},
                                }
                            }
                        }
                        Err(AppError::NotFound(_)) => {
                            control(state, move |s| {
                                s.app_db
                                    .finish_download_scan(root)
                                    .map_err(AppError::Failed)
                            })
                            .await?;
                        }
                        Err(_) => {}
                    },
                    Err(AppError::Closing) => break,
                    Err(_) => {}
                }
            }
            // Retain failed intents without repeatedly scanning an unavailable
            // root every two seconds. Queue admission remains responsive.
            next_scan = tokio::time::Instant::now() + Duration::from_secs(60);
        }
        tokio::select! { _ = state.closing.cancelled() => break, _ = state.downloads.wake.notified() => {}, _ = tokio::time::sleep(Duration::from_secs(2)) => {} }
    }
    Ok(())
}

async fn run(
    state: &Arc<AppState>,
    job: &mut DownloadJob,
    cookie: Option<&str>,
    cancel: &Cancellation,
    meter: &Arc<Meter>,
) -> Result<(), AppError> {
    if let Some(publication) = job.publication.take() {
        if let Some(published) = tokio::task::spawn_blocking(move || publication.recover())
            .await
            .map_err(|e| AppError::Failed(e.to_string()))??
        {
            job.file_path = Some(published.path.clone());
            job.owned_files = published.owned;
            job.warning = published.warning;
            let track = job.track.track_id;
            let _ = control(state, move |s| {
                s.app_db
                    .record_online_track_source(&published.path.to_string_lossy(), track, None)
                    .map_err(AppError::Failed)?;
                s.changes.publish(&[Domain::Catalog]);
                Ok(())
            })
            .await;
            return Ok(());
        }
    }
    let path = part(state, job.id);
    tokio::fs::create_dir_all(
        path.parent()
            .ok_or_else(|| AppError::Failed("下载临时目录无效".into()))?,
    )
    .await
    .map_err(|e| AppError::Failed(e.to_string()))?;
    let root_path = job
        .settings
        .dir
        .clone()
        .ok_or_else(|| AppError::InvalidInput("请选择下载目录".into()))?;
    let root_id = control(state, move |s| {
        let path = root_path.to_string_lossy();
        if let Some(root) = s
            .app_db
            .library_root_by_identity("local", None, &path)
            .map_err(AppError::Failed)?
        {
            return Ok(root.root_id);
        }
        let id = s
            .app_db
            .upsert_library_root(None, &path, "local", "下载", "idle")
            .map_err(AppError::Failed)?;
        s.changes.publish(&[Domain::Catalog]);
        Ok(id)
    })
    .await?;
    job.root_id = Some(root_id);
    let maximum = quota(state.clone(), path.clone()).await?;
    let cache = state.online.ncm_audio_cache.clone();
    let cache_path = path.clone();
    let cache_cancel = cancel.clone();
    let track = job.track.track_id;
    let quality = job.quality.clone();
    let cached = tokio::task::spawn_blocking(move || {
        copy_cache(&cache, track, &quality, &cache_path, &cache_cancel, maximum)
    })
    .await;
    reconcile_quota(state.clone(), path.clone()).await;
    let cached = cached.map_err(|e| AppError::Failed(e.to_string()))??;
    let extension;
    if let Some((level, ext, bytes)) = cached {
        job.actual_quality = Some(level);
        meter.received.store(bytes, Ordering::Relaxed);
        meter.total.store(bytes, Ordering::Relaxed);
        extension = ext;
    } else {
        let client = super::network::client().map_err(AppError::Failed)?;
        let mut resume = Resume {
            validator: job.validator.clone(),
        };
        let mut received = None;
        for attempt in 0..2 {
            let source =
                source::resolve(state.online.ncm_client.clone(), job, cookie, cancel).await?;
            if job
                .actual_quality
                .as_ref()
                .is_some_and(|q| q != &source.quality)
            {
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
                            s.app_db.store_download(&job).map_err(AppError::Failed)?;
                            Ok(())
                        })
                        .await
                    })
                },
            )
            .await;
            reconcile_quota(state.clone(), path.clone()).await;
            job.validator = resume.validator.clone();
            match result {
                Ok(value) => {
                    received = Some(value);
                    break;
                }
                Err(AppError::Upstream(error))
                    if error.starts_with("download_url_expired:") && attempt == 0 => {}
                Err(error) => return Err(error),
            }
        }
        let received = received.ok_or_else(|| AppError::Upstream("下载链接已失效".into()))?;
        job.received = received.bytes;
        extension = received.extension;
    }
    job.extension = Some(extension.clone());
    let (patch, sidecars, warning) = super::metadata::prepare(state, job, cookie, cancel).await?;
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
                    if !s
                        .app_db
                        .store_download(&checkpoint)
                        .map_err(AppError::Failed)?
                    {
                        return Err(AppError::Conflict("下载任务已发生变化".into()));
                    }
                    active.committing = true;
                    Ok(())
                }))
            },
        )
    })
    .await
    .map_err(|e| AppError::Failed(e.to_string()))??;
    reconcile_quota(state.clone(), published.path.clone()).await;
    job.file_path = Some(published.path.clone());
    job.owned_files = published.owned;
    job.warning = match (warning, published.warning) {
        (Some(a), Some(b)) => Some(format!("{a}；{b}")),
        (a, b) => a.or(b),
    };
    let track = job.track.track_id;
    // A skipped existing file does not acquire an online identity from this job.
    if !job.owned_files.is_empty() {
        let recorded = control(state, move |s| {
            s.app_db
                .record_online_track_source(&published.path.to_string_lossy(), track, None)
                .map_err(AppError::Failed)?;
            s.changes.publish(&[Domain::Catalog]);
            Ok(())
        })
        .await;
        if let Err(error) = recorded {
            let message = format!("音频已保存，来源登记失败：{error}");
            job.warning = Some(
                job.warning
                    .take()
                    .map_or(message.clone(), |previous| format!("{previous}；{message}")),
            );
        }
    }
    Ok(())
}

async fn recover_publications(state: &Arc<AppState>) -> Result<(), AppError> {
    let jobs = control(state, |s| {
        s.app_db.download_publications().map_err(AppError::Failed)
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
                    job.publication = None;
                    job.status = Status::Done;
                    job.error = None;
                    job.file_path = Some(published.path.clone());
                    job.owned_files = published.owned;
                    job.warning = published.warning;
                    if let Err(error) = s.app_db.record_online_track_source(
                        &published.path.to_string_lossy(),
                        job.track.track_id,
                        None,
                    ) {
                        job.warning = Some(format!("音频已保存，来源登记失败：{error}"));
                    }
                }
                Ok(None) => {
                    job.publication = None;
                }
                Err(error) => {
                    job.status = Status::Failed;
                    job.error = Some(error.to_string());
                }
            }
            s.app_db.store_download(&job).map_err(AppError::Failed)?;
            s.changes.publish(&[Domain::Downloads, Domain::Catalog]);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

async fn quota(state: Arc<AppState>, path: PathBuf) -> Result<u64, AppError> {
    let directory = path
        .parent()
        .ok_or_else(|| AppError::Failed("下载临时目录无效".into()))?;
    let indexed = state.downloads.quota.lock().contains_key(directory);
    if !indexed {
        let usage = scan_directory_usage(directory).await?;
        state
            .downloads
            .quota
            .lock()
            .entry(directory.to_owned())
            .or_insert(usage);
    }
    let used = state
        .downloads
        .quota
        .lock()
        .get(directory)
        .map_or(0, |usage| usage.bytes_excluding(&path));
    let available = (4 * MAX_FILE_BYTES / 2)
        .saturating_sub(used)
        .min(MAX_FILE_BYTES);
    if available == 0 {
        Err(AppError::Failed(
            "下载临时空间已达 4 GiB，请取消不再需要的暂停任务".into(),
        ))
    } else {
        Ok(available)
    }
}

async fn scan_directory_usage(directory: &Path) -> Result<DirectoryUsage, AppError> {
    let mut entries = tokio::fs::read_dir(directory)
        .await
        .map_err(|e| AppError::Failed(e.to_string()))?;
    let mut usage = DirectoryUsage::default();
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|e| AppError::Failed(e.to_string()))?
    {
        let metadata = entry
            .metadata()
            .await
            .map_err(|e| AppError::Failed(e.to_string()))?;
        if metadata.is_file() {
            usage.update_file(entry.path(), Some(metadata.len()));
        }
    }
    Ok(usage)
}

async fn reconcile_quota(state: Arc<AppState>, path: PathBuf) {
    let Some(directory) = path.parent().map(Path::to_path_buf) else {
        return;
    };
    if !state.downloads.quota.lock().contains_key(&directory) {
        return;
    }
    let size = match tokio::fs::metadata(&path).await {
        Ok(metadata) if metadata.is_file() => Some(metadata.len()),
        Ok(_) => None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            log::warn!(
                "Could not reconcile download quota for {}: {error}",
                path.display()
            );
            state.downloads.quota.lock().remove(&directory);
            return;
        }
    };
    if let Some(usage) = state.downloads.quota.lock().get_mut(&directory) {
        usage.update_file(path.to_owned(), size);
    }
}

fn copy_cache(
    cache: &crate::application::online::audio_cache::NcmAudioCache,
    track: crate::TrackId,
    quality: &str,
    path: &std::path::Path,
    cancel: &Cancellation,
    maximum: u64,
) -> Result<Option<(String, String, u64)>, AppError> {
    use std::{
        fs::OpenOptions,
        io::{Read, Write},
    };
    if path.metadata().is_ok_and(|m| m.len() > 0) {
        return Ok(None);
    }
    let Some(cached) = cache.lookup(track, quality) else {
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
            return Err(AppError::Failed("缓存文件超过下载空间上限".into()));
        }
        output
            .write_all(&buffer[..count])
            .map_err(|e| AppError::Failed(e.to_string()))?;
    }
    output
        .sync_all()
        .map_err(|e| AppError::Failed(e.to_string()))?;
    if copied != size {
        return Err(AppError::Failed("缓存文件在复制期间发生变化".into()));
    }
    Ok(Some((
        cached.level,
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
    #[test]
    fn quota_usage_tracks_partial_resume_and_removal_without_rescanning() {
        let first = PathBuf::from("downloads/1.part");
        let second = PathBuf::from("downloads/2.part");
        let mut usage = DirectoryUsage::default();
        usage.update_file(first.clone(), Some(100));
        usage.update_file(second.clone(), Some(200));
        assert_eq!(usage.bytes_excluding(&first), 200);

        usage.update_file(first.clone(), Some(150));
        assert_eq!(usage.bytes, 350);
        usage.update_file(second, None);
        assert_eq!(usage.bytes, 150);
        usage.update_file(first, None);
        assert_eq!(usage.bytes, 0);
    }

    #[tokio::test]
    async fn quota_rebuilds_partial_and_completed_file_usage_after_restart() {
        let root =
            std::env::temp_dir().join(format!("lyne-download-quota-{}", rand::random::<u64>()));
        let directory = root.join("downloads");
        std::fs::create_dir_all(&directory).unwrap();
        let completed = directory.join("completed.flac");
        let partial = directory.join("paused.part");
        std::fs::write(&completed, b"complete").unwrap();
        std::fs::write(&partial, b"partial").unwrap();

        let mut usage = scan_directory_usage(&directory).await.unwrap();
        assert_eq!(usage.bytes, 15);
        usage.update_file(partial.clone(), Some(12));
        std::fs::write(&partial, b"partial-data").unwrap();
        drop(usage);

        let mut restarted = scan_directory_usage(&directory).await.unwrap();
        assert_eq!(restarted.bytes, 20);
        assert_eq!(restarted.bytes_excluding(&partial), 8);
        std::fs::remove_file(&partial).unwrap();
        restarted.update_file(partial, None);
        assert_eq!(restarted.bytes, 8);

        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn cached_download_finishes_without_network_then_supervisor_joins() {
        let dir =
            std::env::temp_dir().join(format!("lyne-download-worker-{}", rand::random::<u64>()));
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
        assert_eq!(done.actual_quality.as_deref(), Some("lossless"));
        assert_eq!(done.received, 10);
        let output = done.file_path.unwrap();
        assert!(state
            .app_db
            .online_track_source_for_path(&output.to_string_lossy())
            .unwrap()
            .is_some());
        app.downloads()
            .action(done.id, super::super::Action::Remove)
            .unwrap()
            .result()
            .await
            .unwrap();
        assert!(!output.exists());
        // Reusing the old path must not restore an identity after removal.
        std::fs::write(&output, b"a replacement file").unwrap();
        assert!(state.app_db.downloaded_files().unwrap().is_empty());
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
}
