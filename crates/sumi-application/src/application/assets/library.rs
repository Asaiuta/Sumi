//! The library owns committed snapshots and one coalescing runtime-owned refresh.
use super::CurrentLyrics;
use crate::application::{
    AppError,
    jobs::{Cancellation, Jobs},
    lyrics,
};
use parking_lot::Mutex;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

const MAX_ROOTS: usize = super::MAX_LOCAL_LYRIC_DIRECTORIES;
const MAX_DIRS: usize = 1024;
const MAX_ENTRIES: usize = 65_536;
const MAX_INDEX_BYTES: usize = 8 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = lyrics::MAX_LYRIC_INPUT_BYTES as u64;
const MAX_SCAN_BYTES: usize = 128 * 1024 * 1024;
const DIRECTORY_RECHECK_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Default)]
pub(crate) struct LocalLyricLibrary {
    owner: Arc<Mutex<Owner>>,
}

struct Owner {
    epoch: u64,
    desired: Vec<String>,
    committed: Option<Arc<Index>>,
    running: Option<Cancellation>,
    checked_at: Option<std::time::Instant>,
    completion: tokio::sync::watch::Sender<u64>,
}

impl Default for Owner {
    fn default() -> Self {
        Self {
            epoch: 0,
            desired: Vec::new(),
            committed: None,
            running: None,
            checked_at: None,
            completion: tokio::sync::watch::channel(0).0,
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Snapshot {
    epoch: u64,
    index: Option<Arc<Index>>,
    refresh: Option<tokio::sync::watch::Receiver<u64>>,
}

impl Snapshot {
    pub(super) fn refreshing(&self) -> bool {
        self.refresh.is_some()
    }

    pub(super) fn is_cold(&self) -> bool {
        self.index.is_none() && self.refreshing()
    }
}

#[derive(Default)]
struct Index {
    roots: Vec<PathBuf>,
    epoch: u64,
    directories: Vec<(PathBuf, Option<SystemTime>)>,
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
    /// Invalidates the desired version without walking the filesystem.
    pub(crate) fn invalidate(&self) {
        let mut owner = self.owner.lock();
        owner.epoch = owner.epoch.wrapping_add(1);
        owner.checked_at = None;
        owner
            .completion
            .send_modify(|revision| *revision = revision.wrapping_add(1));
        if let Some(cancel) = &owner.running {
            cancel.cancel();
        }
    }

    /// Start validation on the blocking lane. On the first lookup for an
    /// epoch the caller can use track-local lyrics while the index is built.
    pub(super) fn snapshot(
        &self,
        directories: &[String],
        jobs: &Jobs,
        cancel: &Cancellation,
        closing: &Cancellation,
    ) -> Result<Snapshot, AppError> {
        cancel.check()?;
        closing.check()?;
        if directories.len() > MAX_ROOTS || directories.iter().any(|dir| dir.trim().len() > 4096) {
            return Err(limit());
        }

        let mut owner = self.owner.lock();
        if owner.desired != directories {
            owner.desired = directories.to_vec();
            owner.epoch = owner.epoch.wrapping_add(1);
            owner.checked_at = None;
            if let Some(cancel) = &owner.running {
                cancel.cancel();
            }
            owner
                .completion
                .send_modify(|revision| *revision = revision.wrapping_add(1));
        }
        let epoch = owner.epoch;
        let index = owner
            .committed
            .as_ref()
            .filter(|index| index.epoch == epoch)
            .cloned();
        if index.as_ref().is_some_and(|index| index.exceeded) {
            return Err(limit());
        }
        let due = owner
            .checked_at
            .is_none_or(|at| at.elapsed() >= DIRECTORY_RECHECK_INTERVAL);
        // Only a nonempty configuration needs a blocking scan. Wake obsolete
        // waiters above even when the new configuration disables the repository.
        if !directories.is_empty() && owner.running.is_none() && (index.is_none() || due) {
            let library = self.clone();
            match jobs.spawn_blocking(move |closing| library.refresh(&closing)) {
                Ok(_) => {
                    owner.running = Some(Cancellation::default());
                    owner.checked_at = Some(std::time::Instant::now());
                }
                Err(AppError::Busy) if index.is_some() => {}
                Err(error) => return Err(error),
            }
        }

        Ok(Snapshot {
            epoch,
            index,
            refresh: (!directories.is_empty() && owner.running.is_some())
                .then(|| owner.completion.subscribe()),
        })
    }

    /// Return a replacement only if the worker actually rebuilt the index.
    pub(super) async fn refreshed(
        &self,
        snapshot: &mut Snapshot,
        cancel: &Cancellation,
        closing: &Cancellation,
    ) -> Result<Option<Snapshot>, AppError> {
        let Some(mut refresh) = snapshot.refresh.take() else {
            return Ok(None);
        };
        tokio::select! {
            biased;
            _ = closing.cancelled() => return Err(AppError::Cancelled),
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            result = refresh.changed() => result.map_err(|_| AppError::WorkerTerminated("Lyric index"))?,
        }

        let owner = self.owner.lock();
        if owner.epoch != snapshot.epoch {
            return Err(AppError::Conflict(
                "Local lyric configuration changed during refresh".into(),
            ));
        }
        let index = owner
            .committed
            .as_ref()
            .filter(|index| index.epoch == snapshot.epoch)
            .ok_or(AppError::WorkerTerminated("Lyric index"))?;
        if index.exceeded {
            return Err(limit());
        }
        if snapshot
            .index
            .as_ref()
            .is_some_and(|previous| Arc::ptr_eq(previous, index))
        {
            return Ok(None);
        }
        Ok(Some(Snapshot {
            epoch: snapshot.epoch,
            index: Some(index.clone()),
            refresh: None,
        }))
    }

    #[cfg(test)]
    pub(super) fn hold_cold_scan(
        &self,
        directories: &[String],
        jobs: &Jobs,
    ) -> (
        std::sync::mpsc::Sender<()>,
        crate::application::jobs::Ticket<()>,
    ) {
        let (release, wait) = std::sync::mpsc::channel();
        let library = self.clone();
        let mut owner = self.owner.lock();
        assert!(owner.committed.is_none() && owner.running.is_none());
        owner.desired = directories.to_vec();
        owner.epoch += 1;
        owner.running = Some(Cancellation::default());
        let ticket = jobs
            .spawn_blocking(move |closing| {
                library.refresh_with(&closing, &|roots, epoch, check| {
                    let _ = wait.recv_timeout(Duration::from_secs(5));
                    Index::scan(roots, epoch, check)
                })
            })
            .unwrap();
        (release, ticket)
    }

    fn refresh(&self, closing: &Cancellation) -> Result<(), AppError> {
        self.refresh_with(closing, &|roots, epoch, check| {
            Index::scan(roots, epoch, &check)
        })
    }

    fn refresh_with(
        &self,
        closing: &Cancellation,
        scan: &impl Fn(Vec<PathBuf>, u64, &dyn Fn() -> Result<(), AppError>) -> Result<Index, AppError>,
    ) -> Result<(), AppError> {
        loop {
            let (directories, epoch, cancel, previous) = {
                let mut owner = self.owner.lock();
                let cancel = Cancellation::default();
                owner.running = Some(cancel.clone());
                (
                    owner.desired.clone(),
                    owner.epoch,
                    cancel,
                    owner.committed.clone(),
                )
            };
            let check = || {
                closing.check()?;
                cancel.check()
            };
            let result = (|| {
                let roots = roots(&directories, &check)?;
                if let Some(previous) =
                    previous.filter(|index| index.roots == roots && index.epoch == epoch)
                {
                    let mut changed = false;
                    for (path, stamp) in &previous.directories {
                        check()?;
                        if directory_stamp(path) != *stamp {
                            changed = true;
                            break;
                        }
                    }
                    if !changed {
                        return Ok(previous);
                    }
                }
                scan(roots, epoch, &check).map(Arc::new)
            })();
            let mut owner = self.owner.lock();
            if !closing.is_cancelled() && owner.epoch != epoch {
                // One admitted worker consumes only the latest pending version.
                continue;
            }
            owner.running = None;
            if let Ok(index) = &result {
                owner.committed = Some(index.clone());
                owner.checked_at = Some(std::time::Instant::now());
            }
            owner
                .completion
                .send_modify(|revision| *revision = revision.wrapping_add(1));
            return result.map(|_| ());
        }
    }

    pub(super) fn read(
        &self,
        snapshot: &Snapshot,
        identity: Identity<'_>,
        cancel: &Cancellation,
        closing: &Cancellation,
    ) -> Result<Option<CurrentLyrics>, AppError> {
        let check = || {
            cancel.check()?;
            closing.check()
        };
        check()?;
        let Some(index) = &snapshot.index else {
            return Ok(None);
        };
        if index.exceeded {
            return Err(limit());
        }
        let groups = matching_groups(index, &identity);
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
                    format: super::LyricFormat::from_extension(extension),
                    lyrics: lines.into(),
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
        check: &(impl Fn() -> Result<(), AppError> + ?Sized),
    ) -> Result<Self, AppError> {
        let mut index = Self {
            roots,
            epoch,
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

fn roots(
    directories: &[String],
    check: &impl Fn() -> Result<(), AppError>,
) -> Result<Vec<PathBuf>, AppError> {
    let mut roots = Vec::new();
    for dir in directories {
        check()?;
        let dir = dir.trim();
        if dir.is_empty() || crate::source_policy::looks_like_http_url(dir) {
            continue;
        }
        let Ok(path) = crate::source_policy::validate_path(dir) else {
            continue;
        };
        let path = PathBuf::from(path);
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
    super::local::read_lyric_file_lossy(path).ok()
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
