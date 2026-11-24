use super::{jobs::Cancellation, AppError};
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
    Resamples,
    All,
}

#[derive(Debug)]
pub struct CacheUsage {
    pub song_directories: [PathBuf; TrackId::PROVIDERS.len()],
    pub lyric_directory: PathBuf,
    pub resample_directory: PathBuf,
    pub song_bytes: u64,
    pub lyric_bytes: u64,
    pub resample_bytes: u64,
}

impl CacheUsage {
    pub fn clear_offline(root: &Path) -> Result<(), AppError> {
        let usage = Self::scan(
            root.to_owned(),
            &Cancellation::default(),
            Some(ClearCache::All),
            None,
        )?;
        for directory in usage
            .song_directories
            .iter()
            .chain([&usage.lyric_directory])
        {
            if let Err(error) = fs::remove_dir(directory) {
                if !matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                ) {
                    return Err(AppError::Failed(error.to_string()));
                }
            }
        }
        Ok(())
    }

    pub fn total_bytes(&self) -> u64 {
        self.song_bytes
            .saturating_add(self.lyric_bytes)
            .saturating_add(self.resample_bytes)
    }

    pub(crate) fn read(root: PathBuf, cancel: &Cancellation) -> Result<Self, AppError> {
        Self::scan(root, cancel, None, None)
    }

    pub(crate) fn scan(
        root: PathBuf,
        cancel: &Cancellation,
        clear: Option<ClearCache>,
        player: Option<&crate::player::SharedState>,
    ) -> Result<Self, AppError> {
        let song_directories = TrackId::PROVIDERS.map(|provider| song_directory(&root, provider));
        let lyric_directory = root.join(LYRIC_DIRECTORY);
        let scan = |dir: &Path, category| {
            file_bytes(
                dir,
                category,
                clear == Some(category) || clear == Some(ClearCache::All),
                player,
                cancel,
            )
        };
        let resample_bytes = scan(&root, ClearCache::Resamples)?;
        let mut song_bytes = 0u64;
        for directory in &song_directories {
            song_bytes = song_bytes.saturating_add(scan(directory, ClearCache::Songs)?);
        }
        let lyric_bytes = scan(&lyric_directory, ClearCache::Lyrics)?;
        Ok(Self {
            song_directories,
            lyric_directory,
            resample_directory: root,
            song_bytes,
            lyric_bytes,
            resample_bytes,
        })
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

fn file_bytes(
    directory: &Path,
    category: ClearCache,
    clear: bool,
    player: Option<&crate::player::SharedState>,
    cancel: &Cancellation,
) -> Result<u64, AppError> {
    cancel.check()?;
    let failed = |error: io::Error| AppError::Failed(format!("{}: {error}", directory.display()));
    match fs::symlink_metadata(directory) {
        Ok(metadata) if is_link(&metadata) => {
            return Err(AppError::Failed(format!(
                "Cache directory is a link: {}",
                directory.display()
            )))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(failed(error)),
        Ok(_) => (),
    }
    let mut bytes = 0u64;
    let directory = if clear {
        directory.canonicalize().map_err(failed)?
    } else {
        directory.to_owned()
    };
    for entry in fs::read_dir(&directory).map_err(failed)? {
        cancel.check()?;
        let entry = entry.map_err(failed)?;
        if category == ClearCache::Resamples
            && !crate::player::is_resample_cache_file(&entry.path())
        {
            continue;
        }
        match entry.metadata() {
            Ok(metadata) if metadata.is_file() && !is_link(&metadata) => {
                if !clear || !remove_unused(&entry.path(), player).map_err(failed)? {
                    bytes = bytes.saturating_add(metadata.len());
                }
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(failed(error)),
            _ => (),
        }
    }
    Ok(bytes)
}

fn remove_unused(path: &Path, player: Option<&crate::player::SharedState>) -> io::Result<bool> {
    let _load = player.map(|state| state.load_publication.lock());
    let _preload = player.map(|state| state.preload_publication.lock());
    if let Some(state) = player {
        if [&state.file_path, &state.pending_file_path]
            .into_iter()
            .any(|slot| {
                slot.read()
                    .as_deref()
                    .is_some_and(|source| Path::new(source) == path)
            })
        {
            return Ok(false);
        }
    }
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        result => result.map(|()| true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_owned_files_across_providers_and_refreshes_from_disk() {
        let root = std::env::temp_dir().join(format!("sumi-cache-usage-{}", rand::random::<u64>()));
        let read = || CacheUsage::read(root.clone(), &Cancellation::default());
        assert_eq!(read().unwrap().total_bytes(), 0);
        assert!(!root.exists());
        for (name, bytes) in [
            ("ncm-audio/1.flac", 3),
            ("qq-audio/song.part", 5),
            ("kugou-audio/song.mp3", 7),
            ("online-lyrics/1.json", 11),
            ("frame.bin", 13),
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
            (
                usage.song_bytes,
                usage.lyric_bytes,
                usage.resample_bytes,
                usage.total_bytes()
            ),
            (15, 11, 13, 39)
        );
        fs::remove_file(root.join("qq-audio/song.part")).unwrap();
        assert_eq!(read().unwrap().total_bytes(), 34);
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
            CacheUsage::read(PathBuf::new(), &cancel),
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
            "pcm.bin",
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
            (&shared.pending_file_path, fixtures[1]),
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
            (ClearCache::Lyrics, 4),
            (ClearCache::Songs, 3),
            (ClearCache::All, 2),
            (ClearCache::All, 2),
        ] {
            let usage = CacheUsage::scan(
                root.clone(),
                &Cancellation::default(),
                Some(category),
                Some(&shared),
            )
            .unwrap();
            assert_eq!(usage.total_bytes(), remaining);
            assert_eq!(
                CacheUsage::read(root.clone(), &Cancellation::default())
                    .unwrap()
                    .total_bytes(),
                remaining
            );
        }
        for index in [0, 1, 5, 6] {
            assert!(root.join(fixtures[index]).is_file());
        }
        fs::remove_dir_all(root).unwrap();
    }
}
