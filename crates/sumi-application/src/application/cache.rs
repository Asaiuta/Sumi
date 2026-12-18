//! Managed song/lyric cache operations. Measurements never delete files.
use super::{
    AppError, AppServices,
    jobs::{Cancellation, Ticket},
};
use crate::TrackId;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

pub(crate) const LYRIC_DIRECTORY: &str = "online-lyrics";
pub const MOTION_COVER_LIMITS_MIB: [u16; 4] = [100, 300, 500, 1024];
pub const DEFAULT_MOTION_COVER_LIMIT_MIB: u16 = 300;
pub(super) const MOTION_COVER_DIRECTORY: &str = "motion-cover";
pub(super) const REMOTE_COVER_DIRECTORY: &str = "remote-covers";
pub(super) const REMOTE_COVER_LIMIT_BYTES: u64 = 256 * 1024 * 1024;
pub(super) const REMOTE_COVER_MAX_ENTRIES: usize = 4096;

pub(crate) fn song_directory(root: &Path, provider: &str) -> PathBuf {
    root.join(format!("{provider}-audio"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearCache {
    Songs,
    Lyrics,
    Ttml,
    Matches,
    RemoteCovers,
    MotionCovers,
    All,
}

#[derive(Debug)]
pub struct CacheUsage {
    pub song_directories: [PathBuf; TrackId::PROVIDERS.len()],
    pub lyric_directory: PathBuf,
    pub remote_cover_directory: PathBuf,
    pub motion_cover_directory: PathBuf,
    pub cache_directory: PathBuf,
    pub song_bytes: u64,
    pub lyric_bytes: u64,
    pub ttml_bytes: u64,
    pub matched_lyric_bytes: u64,
    pub remote_cover_bytes: u64,
    pub motion_cover_bytes: u64,
}

impl CacheUsage {
    pub fn total_bytes(&self) -> u64 {
        self.song_bytes
            .saturating_add(self.lyric_bytes)
            .saturating_add(self.remote_cover_bytes)
            .saturating_add(self.motion_cover_bytes)
    }
}

#[derive(Clone)]
pub struct CacheService(AppServices);

impl CacheService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn usage(&self) -> Result<Ticket<CacheUsage>, AppError> {
        let state = self.0.state()?;
        let root = state.runtime_paths.cache_dir.clone();
        state
            .db_jobs
            .spawn_blocking(move |cancel| measure_usage(root, &cancel))
    }

    pub fn clear(&self, category: ClearCache) -> Result<Ticket<CacheUsage>, AppError> {
        let state = self.0.state()?;
        let jobs = state.db_jobs.clone();
        jobs.spawn_blocking(move |cancel| {
            cancel.check()?;
            let _pause = if matches!(category, ClearCache::Songs | ClearCache::All) {
                Some(state.online.ncm_audio_cache.pause_downloads()?)
            } else {
                None
            };
            let player = &state.player_shared;
            let root = &state.runtime_paths.cache_dir;
            let _cache_epoch_guard = cache_clear_write_guard(&player.cache_writes, category);
            if matches!(category, ClearCache::MotionCovers | ClearCache::All) {
                state
                    .online
                    .motion_cache_epoch
                    .fetch_add(1, Ordering::Release);
            }
            if matches!(category, ClearCache::RemoteCovers | ClearCache::All) {
                state
                    .online
                    .cover_cache_epoch
                    .fetch_add(1, Ordering::Release);
            }
            if category == ClearCache::Matches {
                clear_match_entries(&root.join(LYRIC_DIRECTORY), &cancel)?;
            } else {
                clear_managed_cache(root, category, &cancel, |path| {
                    player
                        .with_unused_source(path, || remove_file(path))
                        .unwrap_or(Ok(()))
                })?;
            }
            measure_usage(state.runtime_paths.cache_dir.clone(), &cancel)
        })
    }

    pub fn set_motion_cover_limit(&self, mib: u16) -> Result<Ticket<CacheUsage>, AppError> {
        if !MOTION_COVER_LIMITS_MIB.contains(&mib) {
            return Err(AppError::InvalidInput(
                "Invalid motion cover cache limit".into(),
            ));
        }
        let state = self.0.state()?;
        let jobs = state.db_jobs.clone();
        jobs.spawn_blocking(move |cancel| {
            let root = &state.runtime_paths.cache_dir;
            cancel.check()?;
            let _cache_write_guard = state.player_shared.cache_writes.write();
            state
                .online
                .online_settings
                .change(
                    |settings| {
                        settings.motion_cover_cache_mib = mib;
                        Ok(())
                    },
                    |_| {},
                )
                .map_err(AppError::Failed)?;
            state.changes.publish(&[super::changes::Domain::Providers]);
            trim_motion_covers(
                &root.join(MOTION_COVER_DIRECTORY),
                mib,
                &Cancellation::default(),
            )?;
            measure_usage(root.clone(), &cancel)
        })
    }
}

/// Used only before the runtime starts, when no playback or cache writer exists.
pub fn clear_offline(root: &Path) -> Result<(), AppError> {
    clear_managed_cache(root, ClearCache::All, &Cancellation::default(), remove_file)?;
    let mut directories = managed_directories(root).collect::<Vec<_>>();
    directories.reverse();
    for (directory, _) in directories {
        if let Err(error) = fs::remove_dir(&directory)
            && !matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
            )
        {
            return Err(failed(&directory, error));
        }
    }
    Ok(())
}

fn managed_directories(root: &Path) -> impl Iterator<Item = (PathBuf, ClearCache)> + '_ {
    TrackId::PROVIDERS
        .into_iter()
        .map(|provider| (song_directory(root, provider), ClearCache::Songs))
        .chain([
            (root.join(LYRIC_DIRECTORY), ClearCache::Lyrics),
            (
                root.join(LYRIC_DIRECTORY).join("amll-ttml"),
                ClearCache::Ttml,
            ),
            (root.join(REMOTE_COVER_DIRECTORY), ClearCache::RemoteCovers),
            (root.join(MOTION_COVER_DIRECTORY), ClearCache::MotionCovers),
        ])
}

fn measure_usage(root: PathBuf, cancel: &Cancellation) -> Result<CacheUsage, AppError> {
    let mut usage = CacheUsage {
        song_directories: TrackId::PROVIDERS.map(|provider| song_directory(&root, provider)),
        lyric_directory: root.join(LYRIC_DIRECTORY),
        remote_cover_directory: root.join(REMOTE_COVER_DIRECTORY),
        motion_cover_directory: root.join(MOTION_COVER_DIRECTORY),
        cache_directory: root.clone(),
        song_bytes: 0,
        lyric_bytes: 0,
        ttml_bytes: 0,
        matched_lyric_bytes: 0,
        remote_cover_bytes: 0,
        motion_cover_bytes: 0,
    };
    for directory in &usage.song_directories {
        usage.song_bytes = usage
            .song_bytes
            .saturating_add(directory_bytes(directory, cancel)?);
    }
    let mut direct_lyric_bytes = 0u64;
    let mut selected_ttml_bytes = 0u64;
    visit_files(&usage.lyric_directory, cancel, |path, size| {
        direct_lyric_bytes = direct_lyric_bytes.saturating_add(size);
        let (matched, ttml) = crate::application::assets::cached_lyric_flags(path)?;
        if matched {
            usage.matched_lyric_bytes = usage.matched_lyric_bytes.saturating_add(size);
        }
        if ttml {
            selected_ttml_bytes = selected_ttml_bytes.saturating_add(size);
        }
        Ok(())
    })?;
    reject_linked_directory(&usage.lyric_directory)?;
    let ttml_directory = usage.lyric_directory.join("amll-ttml");
    let mut raw_ttml_bytes = 0u64;
    visit_files(&ttml_directory, cancel, |path, size| {
        raw_ttml_bytes = raw_ttml_bytes.saturating_add(size);
        if is_amll_search_cache(path) {
            usage.matched_lyric_bytes = usage.matched_lyric_bytes.saturating_add(size);
        }
        Ok(())
    })?;
    usage.ttml_bytes = raw_ttml_bytes.saturating_add(selected_ttml_bytes);
    usage.lyric_bytes = direct_lyric_bytes.saturating_add(raw_ttml_bytes);
    visit_remote_covers(&usage.remote_cover_directory, cancel, |_, size| {
        usage.remote_cover_bytes = usage.remote_cover_bytes.saturating_add(size);
        Ok(())
    })?;
    visit_motion_covers(&usage.motion_cover_directory, cancel, |_, size| {
        usage.motion_cover_bytes = usage.motion_cover_bytes.saturating_add(size);
        Ok(())
    })?;
    Ok(usage)
}

fn directory_bytes(directory: &Path, cancel: &Cancellation) -> Result<u64, AppError> {
    let mut bytes = 0u64;
    visit_files(directory, cancel, |_, size| {
        bytes = bytes.saturating_add(size);
        Ok(())
    })?;
    Ok(bytes)
}

fn clear_managed_cache(
    root: &Path,
    category: ClearCache,
    cancel: &Cancellation,
    remove: impl Fn(&Path) -> io::Result<()>,
) -> Result<(), AppError> {
    if category == ClearCache::Ttml {
        reject_linked_directory(&root.join(LYRIC_DIRECTORY))?;
    }
    for (directory, kind) in managed_directories(root) {
        let selected = match category {
            ClearCache::All => true,
            ClearCache::Lyrics => matches!(kind, ClearCache::Lyrics | ClearCache::Ttml),
            category => category == kind,
        };
        if selected && kind == ClearCache::MotionCovers {
            visit_motion_covers(&directory, cancel, |path, _| remove(path))?;
        } else if selected && kind == ClearCache::RemoteCovers {
            visit_remote_covers(&directory, cancel, |path, _| remove(path))?;
        } else if selected {
            visit_files(&directory, cancel, |path, _| remove(path))?;
        }
    }
    if category == ClearCache::Ttml {
        clear_ttml_entries(&root.join(LYRIC_DIRECTORY), cancel)?;
    }
    Ok(())
}

fn clear_match_entries(directory: &Path, cancel: &Cancellation) -> Result<(), AppError> {
    visit_files(directory, cancel, |path, _| {
        crate::application::assets::remove_cached_matched_lyrics(path).map(|_| ())
    })?;
    let search_cache = directory.join("amll-ttml");
    visit_files(&search_cache, cancel, |path, _| {
        if is_amll_search_cache(path) {
            remove_file(path)
        } else {
            Ok(())
        }
    })
}

fn cache_clear_write_guard(
    cache_writes: &parking_lot::RwLock<u64>,
    category: ClearCache,
) -> Option<parking_lot::RwLockWriteGuard<'_, u64>> {
    let advances_lyric_epoch = matches!(
        category,
        ClearCache::Lyrics | ClearCache::Ttml | ClearCache::Matches | ClearCache::All
    );
    if !advances_lyric_epoch
        && !matches!(
            category,
            ClearCache::MotionCovers | ClearCache::RemoteCovers
        )
    {
        return None;
    }

    let mut guard = cache_writes.write();
    if advances_lyric_epoch {
        *guard = guard.wrapping_add(1);
    }
    Some(guard)
}

fn is_amll_search_cache(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("search-") && name.ends_with(".json"))
}

fn clear_ttml_entries(directory: &Path, cancel: &Cancellation) -> Result<(), AppError> {
    visit_files(directory, cancel, |path, _| {
        crate::application::assets::remove_cached_ttml_lyrics(path).map(|_| ())
    })
}

fn visit_hashed_files(
    directory: &Path,
    extension: &str,
    cancel: &Cancellation,
    mut visit: impl FnMut(&Path, u64) -> io::Result<()>,
) -> Result<(), AppError> {
    visit_files(directory, cancel, |path, size| {
        if path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| {
                stem.len() == 64 && stem.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            && path.extension().is_some_and(|ext| ext == extension)
        {
            visit(path, size)?;
        }
        Ok(())
    })
}

fn visit_motion_covers(
    directory: &Path,
    cancel: &Cancellation,
    visit: impl FnMut(&Path, u64) -> io::Result<()>,
) -> Result<(), AppError> {
    visit_hashed_files(directory, "mp4", cancel, visit)
}

fn visit_remote_covers(
    directory: &Path,
    cancel: &Cancellation,
    visit: impl FnMut(&Path, u64) -> io::Result<()>,
) -> Result<(), AppError> {
    visit_hashed_files(directory, "bin", cancel, visit)
}

pub(super) fn trim_remote_covers(
    directory: &Path,
    max_bytes: u64,
    max_entries: usize,
    cancel: &Cancellation,
) -> Result<(), AppError> {
    let mut files = Vec::new();
    visit_remote_covers(directory, cancel, |path, size| {
        files.push((path.metadata()?.modified()?, path.to_path_buf(), size));
        Ok(())
    })?;
    files.sort_unstable_by(|left, right| right.cmp(left));
    let mut remaining = max_bytes;
    for (index, (_, path, size)) in files.into_iter().enumerate() {
        cancel.check()?;
        if index < max_entries
            && let Some(bytes) = remaining.checked_sub(size)
        {
            remaining = bytes;
        } else {
            remove_file(&path).map_err(|error| failed(&path, error))?;
        }
    }
    Ok(())
}

pub(super) fn trim_motion_covers(
    directory: &Path,
    mib: u16,
    cancel: &Cancellation,
) -> Result<(), AppError> {
    let budget = u64::from(mib) * 1024 * 1024;
    let mut files = Vec::new();
    visit_motion_covers(directory, cancel, |path, size| {
        files.push((path.metadata()?.modified()?, path.to_path_buf(), size));
        Ok(())
    })?;
    files.sort_unstable_by(|left, right| right.cmp(left));
    let mut remaining = budget;
    for (_, path, size) in files {
        cancel.check()?;
        if let Some(bytes) = remaining.checked_sub(size) {
            remaining = bytes;
        } else {
            remove_file(&path).map_err(|error| failed(&path, error))?;
        }
    }
    Ok(())
}

fn failed(path: &Path, error: io::Error) -> AppError {
    AppError::Failed(format!("{}: {error}", path.display()))
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub(super) fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}

fn reject_linked_directory(directory: &Path) -> Result<(), AppError> {
    match fs::symlink_metadata(directory) {
        Ok(metadata) if is_link(&metadata) => Err(AppError::Failed(format!(
            "Cache directory is a link: {}",
            directory.display()
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(failed(directory, error)),
    }
}

/// Only direct regular files in owned directories; never follow links or recurse.
fn visit_files(
    directory: &Path,
    cancel: &Cancellation,
    mut visit: impl FnMut(&Path, u64) -> io::Result<()>,
) -> Result<(), AppError> {
    cancel.check()?;
    match fs::symlink_metadata(directory) {
        Ok(metadata) if is_link(&metadata) => {
            return Err(AppError::Failed(format!(
                "Cache directory is a link: {}",
                directory.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(failed(directory, error)),
        Ok(_) => (),
    }
    let directory = directory
        .canonicalize()
        .map_err(|error| failed(directory, error))?;
    for entry in fs::read_dir(&directory).map_err(|error| failed(&directory, error))? {
        cancel.check()?;
        let entry = entry.map_err(|error| failed(&directory, error))?;
        match fs::symlink_metadata(entry.path()) {
            Ok(metadata) if metadata.is_file() && !is_link(&metadata) => {
                visit(&entry.path(), metadata.len())
                    .map_err(|error| failed(&entry.path(), error))?;
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(failed(&entry.path(), error));
            }
            _ => (),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_cover_trim_and_clear_preserve_files_outside_the_cache_naming_scheme() {
        let root =
            std::env::temp_dir().join(format!("sumi-motion-cache-{}", rand::random::<u64>()));
        let dir = root.join(MOTION_COVER_DIRECTORY);
        fs::create_dir_all(&dir).unwrap();
        let old = dir.join(format!("{:064x}.mp4", 1));
        let current = dir.join(format!("{:064x}.mp4", 2));
        let unrelated = dir.join("personal.mp4");
        for path in [&old, &current] {
            fs::File::create(path).unwrap().set_len(600 * 1024).unwrap();
        }
        fs::write(&unrelated, b"keep").unwrap();
        let cancel = Cancellation::default();
        assert_eq!(
            measure_usage(root.clone(), &cancel)
                .unwrap()
                .motion_cover_bytes,
            1200 * 1024
        );
        trim_motion_covers(&dir, 1, &cancel).unwrap();
        assert_eq!(
            measure_usage(root.clone(), &cancel)
                .unwrap()
                .motion_cover_bytes,
            600 * 1024
        );
        clear_managed_cache(&root, ClearCache::MotionCovers, &cancel, remove_file).unwrap();
        assert_eq!(
            measure_usage(root.clone(), &cancel)
                .unwrap()
                .motion_cover_bytes,
            0
        );
        assert_eq!(fs::read(&unrelated).unwrap(), b"keep");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn motion_cover_clear_takes_shared_write_guard_without_advancing_lyric_epoch() {
        let cache_writes = parking_lot::RwLock::new(7);

        let motion_guard = cache_clear_write_guard(&cache_writes, ClearCache::MotionCovers)
            .expect("motion cache clear must serialize with cache writers");
        assert_eq!(*motion_guard, 7);
        assert!(cache_writes.try_read().is_none());
        drop(motion_guard);

        let lyric_guard = cache_clear_write_guard(&cache_writes, ClearCache::Lyrics)
            .expect("lyric cache clear must retain its epoch guard");
        assert_eq!(*lyric_guard, 8);
    }

    #[test]
    fn remote_cover_trim_and_clear_preserve_files_outside_the_cache_naming_scheme() {
        let root =
            std::env::temp_dir().join(format!("sumi-remote-cover-cache-{}", rand::random::<u64>()));
        let dir = root.join(REMOTE_COVER_DIRECTORY);
        fs::create_dir_all(&dir).unwrap();
        let oldest = dir.join(format!("{:064x}.bin", 1));
        let middle = dir.join(format!("{:064x}.bin", 2));
        let newest = dir.join(format!("{:064x}.bin", 3));
        let unrelated = dir.join("personal.bin");
        let now = std::time::SystemTime::now();
        for (offset, path) in [(30u64, &oldest), (20, &middle), (10, &newest)] {
            let file = fs::File::create(path).unwrap();
            file.set_len(600 * 1024).unwrap();
            let _ = file.set_modified(now - std::time::Duration::from_secs(offset));
        }
        fs::write(&unrelated, b"keep").unwrap();
        let cancel = Cancellation::default();
        assert_eq!(
            measure_usage(root.clone(), &cancel)
                .unwrap()
                .remote_cover_bytes,
            1800 * 1024
        );
        // Entry limit trims oldest first even when bytes fit.
        trim_remote_covers(&dir, 10 * 1024 * 1024, 2, &cancel).unwrap();
        assert!(!oldest.exists());
        assert!(middle.exists() && newest.exists());
        assert_eq!(
            measure_usage(root.clone(), &cancel)
                .unwrap()
                .remote_cover_bytes,
            1200 * 1024
        );
        // Byte budget trims down to newest entry.
        trim_remote_covers(&dir, 700 * 1024, 10, &cancel).unwrap();
        assert!(!middle.exists());
        assert!(newest.exists());
        clear_managed_cache(&root, ClearCache::RemoteCovers, &cancel, remove_file).unwrap();
        assert_eq!(
            measure_usage(root.clone(), &cancel)
                .unwrap()
                .remote_cover_bytes,
            0
        );
        assert_eq!(fs::read(&unrelated).unwrap(), b"keep");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remote_cover_clear_takes_shared_write_guard_without_advancing_lyric_epoch() {
        let cache_writes = parking_lot::RwLock::new(7);

        let cover_guard = cache_clear_write_guard(&cache_writes, ClearCache::RemoteCovers)
            .expect("remote cover cache clear must serialize with cache writers");
        assert_eq!(*cover_guard, 7);
        assert!(cache_writes.try_read().is_none());
        drop(cover_guard);
    }

    #[test]
    fn counts_owned_files_across_providers_and_refreshes_from_disk() {
        let root = std::env::temp_dir().join(format!("sumi-cache-usage-{}", rand::random::<u64>()));
        let read = || measure_usage(root.clone(), &Cancellation::default());
        assert_eq!(read().unwrap().total_bytes(), 0);
        assert!(!root.exists());
        for (name, bytes) in [
            ("ncm-audio/1.flac", 3),
            ("qq-audio/song.part", 5),
            ("kugou-audio/song.mp3", 7),
            ("online-lyrics/1.json", 11),
            ("local-cover-art/cover.bin", 17),
            ("other.bin/nested.bin", 19),
            ("scratch.tmp", 23),
        ] {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, vec![0; bytes]).unwrap();
        }
        let usage = read().unwrap();
        assert_eq!(
            (usage.song_bytes, usage.lyric_bytes, usage.total_bytes()),
            (15, 11, 26)
        );
        fs::remove_file(root.join("qq-audio/song.part")).unwrap();
        assert_eq!(read().unwrap().total_bytes(), 21);
        fs::rename(root.join("online-lyrics"), root.join("saved")).unwrap();
        fs::write(root.join("online-lyrics"), []).unwrap();
        assert!(matches!(read(), Err(AppError::Failed(_))));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancelled_scan_does_not_report_empty_usage() {
        let cancel = Cancellation::default();
        cancel.cancel();
        assert!(matches!(
            measure_usage(PathBuf::new(), &cancel),
            Err(AppError::Cancelled)
        ));
    }

    #[test]
    fn category_clear_keeps_active_sources_and_never_recurses() {
        let root = std::env::temp_dir().join(format!("sumi-clear-{}", rand::random::<u64>()));
        let fixtures = [
            "ncm-audio/current.wav",
            "qq-audio/next.flac",
            "qq-audio/stale.part",
            "online-lyrics/song.json",
            "local-cover-art/art.bin",
            "unowned.txt",
        ];
        for name in fixtures {
            let file = root.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, [1]).unwrap();
        }
        let shared = crate::player::SharedState::new();
        let source = |name| {
            root.join(name)
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        shared.test_track_identity().file_path = Some(source(fixtures[0]));
        *shared.preload.pending_file_path.write() = Some(source(fixtures[1]));
        for (category, remaining) in [
            (ClearCache::Lyrics, 3),
            (ClearCache::Songs, 2),
            (ClearCache::All, 2),
            (ClearCache::All, 2),
        ] {
            clear_managed_cache(&root, category, &Cancellation::default(), |path| {
                shared
                    .with_unused_source(path, || remove_file(path))
                    .unwrap_or(Ok(()))
            })
            .unwrap();
            let usage = measure_usage(root.clone(), &Cancellation::default()).unwrap();
            assert_eq!(usage.total_bytes(), remaining);
            assert_eq!(
                measure_usage(root.clone(), &Cancellation::default())
                    .unwrap()
                    .total_bytes(),
                remaining
            );
        }
        for index in [0, 1, 4, 5] {
            assert!(root.join(fixtures[index]).is_file());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ttml_clear_is_selective_and_lyric_clear_includes_ttml() {
        let root = std::env::temp_dir().join(format!("sumi-ttml-clear-{}", rand::random::<u64>()));
        let lyrics = root.join(LYRIC_DIRECTORY);
        let ttml = lyrics.join("amll-ttml");
        fs::create_dir_all(&ttml).unwrap();
        let selected_ttml = lyrics.join("ncm-1.json");
        let selected_lrc = lyrics.join("ncm-2.json");
        fs::write(&selected_ttml, br#"{"format":"ttml","lines":[]}"#).unwrap();
        fs::write(&selected_lrc, br#"{"format":"lrc","lines":[]}"#).unwrap();
        fs::write(ttml.join("ncm-1.json"), b"ttml").unwrap();
        fs::write(root.join("unowned.json"), b"keep").unwrap();

        let usage = measure_usage(root.clone(), &Cancellation::default()).unwrap();
        assert!(usage.lyric_bytes > usage.ttml_bytes);
        assert_eq!(
            usage.ttml_bytes,
            4 + fs::metadata(&selected_ttml).unwrap().len()
        );

        clear_managed_cache(
            &root,
            ClearCache::Ttml,
            &Cancellation::default(),
            remove_file,
        )
        .unwrap();
        let usage = measure_usage(root.clone(), &Cancellation::default()).unwrap();
        assert_eq!(usage.ttml_bytes, 0);
        assert!(!selected_ttml.exists());
        assert!(selected_lrc.is_file());
        assert!(root.join("unowned.json").is_file());

        fs::write(ttml.join("search-1.json"), b"again").unwrap();
        clear_managed_cache(
            &root,
            ClearCache::Lyrics,
            &Cancellation::default(),
            remove_file,
        )
        .unwrap();
        let usage = measure_usage(root.clone(), &Cancellation::default()).unwrap();
        assert_eq!((usage.lyric_bytes, usage.ttml_bytes), (0, 0));
        assert!(root.join("unowned.json").is_file());
        clear_offline(&root).unwrap();
        assert!(!lyrics.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn match_clear_removes_stale_matched_results_from_direct_lyric_entries() {
        let root = std::env::temp_dir().join(format!("sumi-match-clear-{}", rand::random::<u64>()));
        let lyrics = root.join(LYRIC_DIRECTORY);
        let ttml = lyrics.join("amll-ttml");
        fs::create_dir_all(&ttml).unwrap();
        let direct = lyrics.join("ncm-1.json");
        let unmatched = lyrics.join("ncm-2.json");
        let nested = ttml.join("ncm-1.json");
        let search = ttml.join("search-abc.json");
        let id_cache = ttml.join("ncm-3-hash.json");
        fs::write(
            &direct,
            br#"{"matched_ncm_id":42,"lines":[{"text":"keep"}]}"#,
        )
        .unwrap();
        fs::write(&unmatched, br#"{"format":"lrc","lines":[{"text":"keep"}]}"#).unwrap();
        fs::write(&nested, br#"{"matched_ncm_id":84,"content":"keep TTML"}"#).unwrap();
        fs::write(&search, br#"{"content":"search result"}"#).unwrap();
        fs::write(&id_cache, br#"{"content":"id result"}"#).unwrap();
        let usage = measure_usage(root.clone(), &Cancellation::default()).unwrap();
        assert_eq!(
            usage.matched_lyric_bytes,
            fs::metadata(&direct).unwrap().len() + fs::metadata(&search).unwrap().len()
        );

        clear_match_entries(&lyrics, &Cancellation::default()).unwrap();

        assert!(!direct.exists());
        assert!(unmatched.is_file());
        assert!(!search.exists());
        assert!(id_cache.is_file());
        let usage = measure_usage(root.clone(), &Cancellation::default()).unwrap();
        assert_eq!(usage.matched_lyric_bytes, 0);
        let nested: serde_json::Value = serde_json::from_slice(&fs::read(nested).unwrap()).unwrap();
        assert_eq!(nested["matched_ncm_id"], 84);
        fs::remove_dir_all(root).unwrap();
    }
}
