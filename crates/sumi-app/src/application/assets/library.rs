//! One bounded repository index per application. Only blocking jobs call `read`.
use super::{local::decode_lyric_bytes, CurrentLyrics};
use crate::application::{jobs::Cancellation, lyrics, AppError};
use parking_lot::Mutex;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, SystemTime},
};

const MAX_ROOTS: usize = super::MAX_LOCAL_LYRIC_DIRECTORIES;
const MAX_DIRS: usize = 1024;
const MAX_ENTRIES: usize = 65_536;
const MAX_INDEX_BYTES: usize = 8 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SCAN_BYTES: usize = 128 * 1024 * 1024;
const DIRECTORY_RECHECK_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(crate) struct LocalLyricLibrary {
    epoch: AtomicU64,
    validating: AtomicBool,
    index: Mutex<Option<Index>>,
}

struct ValidationGuard<'a>(&'a AtomicBool);

impl Drop for ValidationGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Default)]
struct Index {
    roots: Vec<PathBuf>,
    epoch: u64,
    directories: Vec<(PathBuf, Option<SystemTime>)>,
    validated_at: Option<std::time::Instant>,
    entries: Vec<Entry>,
    ids: HashMap<u64, Vec<usize>>,
    titles: HashMap<String, Vec<usize>>,
    retained_bytes: usize,
    exceeded: bool,
}

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    root: usize,
    ttml: bool,
    id: Option<u64>,
    title: String,
    artists: String,
}

pub(super) struct Identity<'a> {
    pub id: Option<u64>,
    pub title: Option<&'a str>,
    pub artist: Option<&'a str>,
}

impl LocalLyricLibrary {
    /// Constant-time invalidation, safe on the UI thread; scanning stays on a job.
    pub(crate) fn invalidate(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn read(
        &self,
        directories: &[String],
        identity: Identity<'_>,
        cancel: &Cancellation,
        closing: &Cancellation,
    ) -> Result<Option<CurrentLyrics>, AppError> {
        let check = || {
            cancel.check()?;
            closing.check()
        };
        check()?;
        let roots = roots(directories)?;
        // Directory metadata checks are throttled and run without holding the index lock.
        let groups = loop {
            let epoch = self.epoch.load(Ordering::Acquire);
            let mut cached = loop {
                if let Some(guard) = self.index.try_lock_for(Duration::from_millis(20)) {
                    break guard;
                }
                check()?;
            };
            let needs_scan = cached
                .as_ref()
                .is_none_or(|index| index.epoch != epoch || index.roots != roots);
            if needs_scan {
                *cached = None;
                let mut index = Index::scan(roots.clone(), epoch, &check)?;
                index.validated_at = Some(std::time::Instant::now());
                *cached = Some(index);
            }
            let index = cached.as_mut().expect("index initialized");
            if index.exceeded {
                return Err(limit());
            }
            let now = std::time::Instant::now();
            let needs_validation = index
                .validated_at
                .is_none_or(|checked| now.duration_since(checked) >= DIRECTORY_RECHECK_INTERVAL);
            if needs_validation
                && self
                    .validating
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                let _validation = ValidationGuard(&self.validating);
                let directories = index.directories.clone();
                drop(cached);
                let changed = directories
                    .iter()
                    .try_fold(false, |changed, (dir, stamp)| {
                        check()?;
                        Ok::<_, AppError>(changed || directory_stamp(dir) != *stamp)
                    })?;
                check()?;
                let refreshed = if changed {
                    let mut index = Index::scan(roots.clone(), epoch, &check)?;
                    index.validated_at = Some(std::time::Instant::now());
                    Some(index)
                } else {
                    None
                };
                let mut cached = loop {
                    if let Some(guard) = self.index.try_lock_for(Duration::from_millis(20)) {
                        break guard;
                    }
                    check()?;
                };
                if self.epoch.load(Ordering::Acquire) != epoch
                    || cached.as_ref().is_none_or(|index| {
                        index.epoch != epoch
                            || index.roots != roots
                            || index.directories != directories
                    })
                {
                    continue;
                }
                if let Some(index) = refreshed {
                    *cached = Some(index);
                } else if let Some(index) = cached.as_mut() {
                    index.validated_at = Some(std::time::Instant::now());
                }
                continue;
            }
            let groups = matching_groups(index, &identity);
            drop(cached);
            break groups;
        };
        for (entry, ambiguous) in groups {
            if ambiguous {
                return Ok(None);
            }
            let Some(entry) = entry else { continue };
            check()?;
            let Some(content) = read_file(&entry.path) else {
                continue;
            };
            // File content can change without a directory timestamp change. Never use
            // stale metadata to select a now unrelated file; Refresh discovers new keys.
            let Some(current) = Entry::parse(entry.path.clone(), entry.root, entry.ttml, &content)
            else {
                continue;
            };
            if current.id != entry.id
                || current.title != entry.title
                || current.artists != entry.artists
            {
                continue;
            }
            let extension = if entry.ttml { "ttml" } else { "lrc" };
            let lines = match lyrics::read_lyric_lines_from_source(&content, extension) {
                Ok(lines) => lines,
                Err(error) => {
                    log::warn!(
                        "Could not parse local lyric file '{}': {error}",
                        entry.path.display()
                    );
                    continue;
                }
            };
            check()?;
            if !lines.is_empty() {
                return Ok(Some(CurrentLyrics {
                    lyrics: lines,
                    source: Some(format!("local-override:{extension}")),
                }));
            }
        }
        Ok(None)
    }
}

fn matching_groups(index: &Index, identity: &Identity<'_>) -> Vec<(Option<Entry>, bool)> {
    let title = identity.title.map(normalize).unwrap_or_default();
    let artists = artists(identity.artist.into_iter());
    let candidates = match identity.id {
        Some(id) => index.ids.get(&id),
        None if !title.is_empty() && !artists.is_empty() => index.titles.get(&title),
        None => None,
    };
    let Some(candidates) = candidates else {
        return Vec::new();
    };

    let mut groups = Vec::with_capacity(index.roots.len() * 2);
    // TTML wins across all roots; roots are explicitly ordered by the user.
    for ttml in [true, false] {
        for root in 0..index.roots.len() {
            let mut first = None;
            let mut ambiguous = false;
            for candidate in candidates {
                let entry = &index.entries[*candidate];
                if entry.ttml != ttml
                    || entry.root != root
                    || (identity.id.is_none() && entry.artists != artists)
                {
                    continue;
                }
                if first.is_some() {
                    ambiguous = true;
                    break;
                }
                first = Some(entry.clone());
            }
            groups.push((first, ambiguous));
        }
    }
    groups
}

impl Index {
    // Remember a rejected configuration until Refresh/config change, avoiding
    // repeated expensive scans on the native worker's transient-error retry.
    fn reject(self) -> Self {
        Self {
            roots: self.roots,
            epoch: self.epoch,
            exceeded: true,
            ..Self::default()
        }
    }

    fn scan(
        roots: Vec<PathBuf>,
        epoch: u64,
        check: &impl Fn() -> Result<(), AppError>,
    ) -> Result<Self, AppError> {
        let mut index = Self {
            roots,
            epoch,
            validated_at: Some(std::time::Instant::now()),
            ..Self::default()
        };
        let mut visited = HashSet::new();
        let mut seen_entries = 0;
        let mut scanned_bytes = 0;
        for root in 0..index.roots.len() {
            let mut pending = vec![index.roots[root].clone()];
            let mut pending_bytes = index.roots[root].as_os_str().len() * 4 + 128;
            while let Some(dir) = pending.pop() {
                check()?;
                let dir_bytes = dir.as_os_str().len() * 4 + 128;
                pending_bytes -= dir_bytes;
                if !visited.insert(dir.clone()) {
                    continue;
                }
                index.retained_bytes += dir_bytes;
                if visited.len() > MAX_DIRS || index.retained_bytes > MAX_INDEX_BYTES {
                    return Ok(index.reject());
                }
                index.directories.push((dir.clone(), directory_stamp(&dir)));
                let Ok(entries) = fs::read_dir(&dir) else {
                    continue;
                };
                for entry in entries {
                    check()?;
                    seen_entries += 1;
                    if seen_entries > MAX_ENTRIES {
                        return Ok(index.reject());
                    }
                    let Ok(entry) = entry else {
                        continue;
                    };
                    let Ok(kind) = entry.file_type() else {
                        continue;
                    };
                    if kind.is_symlink() {
                        continue;
                    }
                    let path = entry.path();
                    if kind.is_dir() {
                        if pending.len() + visited.len() >= MAX_DIRS {
                            return Ok(index.reject());
                        }
                        pending_bytes += path.as_os_str().len() * 4 + 128;
                        if index.retained_bytes + pending_bytes > MAX_INDEX_BYTES {
                            return Ok(index.reject());
                        }
                        pending.push(path);
                        continue;
                    }
                    if !kind.is_file() {
                        continue;
                    }
                    let extension = path
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default();
                    let ttml = extension.eq_ignore_ascii_case("ttml");
                    if !ttml && !extension.eq_ignore_ascii_case("lrc") {
                        continue;
                    }
                    let Some(content) = read_file(&path) else {
                        continue;
                    };
                    scanned_bytes += content.len();
                    if scanned_bytes > MAX_SCAN_BYTES {
                        return Ok(index.reject());
                    }
                    let Some(entry) = Entry::parse(path, root, ttml, &content) else {
                        continue;
                    };
                    // Include duplicate hash keys, vectors and conservative allocation overhead.
                    index.retained_bytes += entry.path.as_os_str().len() * 4
                        + entry.title.len() * 2
                        + entry.artists.len()
                        + 256;
                    if index.retained_bytes > MAX_INDEX_BYTES {
                        return Ok(index.reject());
                    }
                    let position = index.entries.len();
                    if let Some(id) = entry.id {
                        index.ids.entry(id).or_default().push(position);
                    }
                    if !entry.title.is_empty() && !entry.artists.is_empty() {
                        index
                            .titles
                            .entry(entry.title.clone())
                            .or_default()
                            .push(position);
                    }
                    index.entries.push(entry);
                }
            }
        }
        Ok(index)
    }
}

impl Entry {
    fn parse(path: PathBuf, root: usize, ttml: bool, content: &str) -> Option<Self> {
        let stem = path.file_stem()?.to_str()?;
        let filename_id = stem
            .rsplit('.')
            .next()?
            .parse::<u64>()
            .ok()
            .filter(|id| *id != 0);
        let (title, artists, id) = if ttml {
            let metadata = match lyrics::ttml::metadata(content) {
                Ok(metadata) => metadata,
                Err(error) => {
                    log::warn!(
                        "Could not read TTML metadata from '{}': {error}",
                        path.display()
                    );
                    return None;
                }
            };
            let mut ids = metadata.ncm_ids;
            if let Some(id) = filename_id {
                ids.push(id);
            }
            ids.sort_unstable();
            ids.dedup();
            if ids.len() > 1 {
                return None;
            }
            (
                normalize(if metadata.title.is_empty() {
                    stem
                } else {
                    &metadata.title
                }),
                artists(metadata.artists.iter().map(String::as_str)),
                ids.first().copied(),
            )
        } else {
            let tag = |prefix: &str| {
                content
                    .lines()
                    .find_map(|line| line.trim().strip_prefix(prefix)?.strip_suffix(']'))
            };
            let title = tag("[ti:").unwrap_or(stem);
            let artist = tag("[ar:").unwrap_or_default();
            if title.len() > 1024 || artist.len() > 1024 {
                return None;
            }
            (
                normalize(title),
                artists(std::iter::once(artist)),
                filename_id,
            )
        };
        Some(Self {
            path,
            root,
            ttml,
            id,
            title,
            artists,
        })
    }
}

fn roots(directories: &[String]) -> Result<Vec<PathBuf>, AppError> {
    if directories.len() > MAX_ROOTS {
        return Err(limit());
    }
    let mut roots = Vec::new();
    for dir in directories {
        let dir = dir.trim();
        if dir.is_empty() || crate::application::analysis::library_root::is_http_url(dir) {
            continue;
        }
        if dir.len() > 4096 {
            return Err(limit());
        }
        let Ok(path) = crate::source_policy::validate_path(dir) else {
            continue;
        };
        let path = PathBuf::from(path);
        if !path.is_dir() {
            continue;
        }
        if !roots.contains(&path) {
            roots.push(path);
        }
    }
    Ok(roots)
}

fn directory_stamp(path: &Path) -> Option<SystemTime> {
    fs::metadata(path)
        .ok()
        .filter(|m| m.is_dir())?
        .modified()
        .ok()
}

fn read_file(path: &Path) -> Option<String> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_FILE_BYTES).then(|| decode_lyric_bytes(&bytes))
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn artists<'a>(values: impl Iterator<Item = &'a str>) -> String {
    let mut parts: Vec<_> = values
        .flat_map(|s| s.split(['/', ';', ',', '、', '&']))
        .map(normalize)
        .filter(|s| !s.is_empty())
        .collect();
    parts.sort_unstable();
    parts.dedup();
    parts.join("\0")
}

fn limit() -> AppError {
    AppError::InvalidInput("Local lyric library exceeds its directory, file or memory limit".into())
}

#[cfg(test)]
mod tests;
