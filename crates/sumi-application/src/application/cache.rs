//! Managed song/lyric cache operations. Measurements never delete files.
use super::{
    jobs::{Cancellation, Ticket},
    AppError, AppServices,
};
use crate::TrackId;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(crate) const LYRIC_DIRECTORY: &str = "online-lyrics";

pub(crate) fn song_directory(root: &Path, provider: &str) -> PathBuf {
    root.join(format!("{provider}-audio"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearCache {
    Songs,
    Lyrics,
    All,
}

#[derive(Debug)]
pub struct CacheUsage {
    pub song_directories: [PathBuf; TrackId::PROVIDERS.len()],
    pub lyric_directory: PathBuf,
    pub cache_directory: PathBuf,
    pub song_bytes: u64,
    pub lyric_bytes: u64,
}

impl CacheUsage {
    pub fn total_bytes(&self) -> u64 {
        self.song_bytes.saturating_add(self.lyric_bytes)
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
            let _pause = state.online.ncm_audio_cache.pause_downloads()?;
            let player = &state.player_shared;
            let _cache_write = player.cache_writes.write();
            clear_managed_cache(&state.runtime_paths.cache_dir, category, &cancel, |path| {
                player
                    .with_unused_source(path, || remove_file(path))
                    .unwrap_or(Ok(()))
            })?;
            measure_usage(state.runtime_paths.cache_dir.clone(), &cancel)
        })
    }
}

/// Used only before the runtime starts, when no playback or cache writer exists.
pub fn clear_offline(root: &Path) -> Result<(), AppError> {
    clear_managed_cache(root, ClearCache::All, &Cancellation::default(), remove_file)?;
    for (directory, _) in managed_directories(root) {
        if let Err(error) = fs::remove_dir(&directory) {
            if !matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
            ) {
                return Err(failed(&directory, error));
            }
        }
    }
    Ok(())
}

fn managed_directories(root: &Path) -> impl Iterator<Item = (PathBuf, ClearCache)> + '_ {
    TrackId::PROVIDERS
        .into_iter()
        .map(|provider| (song_directory(root, provider), ClearCache::Songs))
        .chain([(root.join(LYRIC_DIRECTORY), ClearCache::Lyrics)])
}

fn measure_usage(root: PathBuf, cancel: &Cancellation) -> Result<CacheUsage, AppError> {
    let mut usage = CacheUsage {
        song_directories: TrackId::PROVIDERS.map(|provider| song_directory(&root, provider)),
        lyric_directory: root.join(LYRIC_DIRECTORY),
        cache_directory: root.clone(),
        song_bytes: 0,
        lyric_bytes: 0,
    };
    for directory in &usage.song_directories {
        usage.song_bytes = usage
            .song_bytes
            .saturating_add(directory_bytes(directory, cancel)?);
    }
    usage.lyric_bytes = directory_bytes(&usage.lyric_directory, cancel)?;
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
    for (directory, kind) in managed_directories(root) {
        if category == ClearCache::All || category == kind {
            visit_files(&directory, cancel, |path, _| remove(path))?;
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

fn is_link(metadata: &fs::Metadata) -> bool {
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
            )))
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
                return Err(failed(&entry.path(), error))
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
        for (slot, name) in [
            (&shared.file_path, fixtures[0]),
            (&shared.preload.pending_file_path, fixtures[1]),
        ] {
            *slot.write() = Some(
                root.join(name)
                    .canonicalize()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            );
        }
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
}
