use super::{Artwork, Catalog, Lyrics};
use std::sync::{Arc, RwLock};
use std::time::Instant;
use sumi_application::application::playback::PlaybackSnapshot;
pub use sumi_application::player::{RepeatMode, ShuffleMode};

#[derive(Clone, Debug)]
pub struct Playback {
    pub playing: bool,
    pub paused: bool,
    pub duration: f64,
    pub position: f64,
    pub speed: sumi_application::application::playback::SpeedSnapshot,
    pub anchor: Instant,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub file_path: Option<String>,
    pub media_id: Option<String>,
    pub track_id: Option<sumi_application::TrackId>,
    pub provider_metadata: Option<sumi_application::track_metadata::ProviderTrackMetadata>,
    pub track_display: sumi_application::application::catalog::TrackDisplay,
    pub stream_quality: Option<sumi_application::stream_quality::StreamQuality>,
    pub external_artwork_url: Option<String>,
    pub current_queue_entry_id: Option<i64>,
    pub volume: f64,
    pub repeat: RepeatMode,
    pub shuffle: ShuffleMode,
    pub heartbeat: bool,
    pub fm: Option<sumi_application::application::ncm::radio::FmOptions>,
    pub has_cover_art: bool,
    /// Explicit seek identity, independent of periodic clock corrections.
    pub seek_revision: u64,
    pub ab_loop: sumi_application::application::playback::AbLoopSnapshot,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            playing: false,
            paused: false,
            duration: 0.,
            position: 0.,
            speed: Default::default(),
            anchor: Instant::now(),
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            file_path: None,
            media_id: None,
            track_id: None,
            provider_metadata: None,
            track_display: Default::default(),
            stream_quality: None,
            external_artwork_url: None,
            current_queue_entry_id: None,
            volume: 0.7,
            repeat: RepeatMode::Off,
            shuffle: ShuffleMode::Off,
            heartbeat: false,
            fm: None,
            has_cover_art: false,
            seek_revision: 0,
            ab_loop: Default::default(),
        }
    }
}

impl Playback {
    pub fn local_path(&self) -> Option<&str> {
        self.file_path.as_deref().filter(|path| {
            !path.trim().is_empty() && !sumi_application::library_catalog::looks_like_http_url(path)
        })
    }

    pub fn is_stream(&self) -> bool {
        self.file_path
            .as_deref()
            .is_some_and(sumi_application::library_catalog::looks_like_http_url)
    }

    /// Accept a snapshot read from the service projection worker.
    ///
    /// Playback snapshots have one writer, invalidated by domain revisions.
    /// Command replies never merge with independently mutated UI state.
    pub fn apply_snapshot(&mut self, state: &PlaybackSnapshot, now: Instant) -> bool {
        let mut next = self.clone();
        next.project_snapshot(state, now);
        if self.same_projection(&next, now) {
            return false;
        }
        *self = next;
        true
    }

    fn project_snapshot(&mut self, state: &PlaybackSnapshot, now: Instant) {
        self.duration = state.duration.max(0.);
        self.position = state.current_time.clamp(0., self.duration);
        self.speed = state.speed;
        self.playing = state.is_playing;
        self.paused = state.is_paused;
        self.ab_loop = state.ab_loop.clone();
        self.seek_revision = state.seek_revision;
        self.anchor = now;
        self.volume = f64::from(state.volume).clamp(0., 1.);
        self.repeat = state.repeat_mode;
        self.shuffle = state.shuffle_mode;
        self.heartbeat = state.heartbeat;
        self.fm = state.fm.clone();
        self.file_path = state.file_path.clone();
        self.media_id = state.media_id.clone();
        self.track_id = state.track_id;
        self.provider_metadata = state.provider_metadata.clone();
        self.track_display = state.track_display.clone();
        self.stream_quality = state.stream_quality;
        self.external_artwork_url = state.external_artwork_url.clone();
        self.current_queue_entry_id = state.current_queue_entry_id;
        self.title = state
            .title
            .clone()
            .filter(|title| !title.is_empty())
            .or_else(|| self.file_path.clone())
            .unwrap_or_default();
        self.artist = state.artist.clone().unwrap_or_default();
        self.album = state.album.clone().unwrap_or_default();
        self.has_cover_art = state.has_cover_art;
    }

    fn same_projection(&self, next: &Self, now: Instant) -> bool {
        self.playing == next.playing
            && self.paused == next.paused
            && self.duration == next.duration
            && (self.at(now) - next.at(now)).abs() <= 0.05
            && self.speed == next.speed
            && self.title == next.title
            && self.artist == next.artist
            && self.album == next.album
            && self.file_path == next.file_path
            && self.media_id == next.media_id
            && self.track_id == next.track_id
            && self.provider_metadata == next.provider_metadata
            && self.track_display == next.track_display
            && self.stream_quality == next.stream_quality
            && self.external_artwork_url == next.external_artwork_url
            && self.current_queue_entry_id == next.current_queue_entry_id
            && self.volume == next.volume
            && self.repeat == next.repeat
            && self.shuffle == next.shuffle
            && self.heartbeat == next.heartbeat
            && self.fm == next.fm
            && self.has_cover_art == next.has_cover_art
            && self.seek_revision == next.seek_revision
            && self.ab_loop == next.ab_loop
    }

    pub fn at(&self, now: Instant) -> f64 {
        let elapsed = if self.playing {
            now.saturating_duration_since(self.anchor).as_secs_f64() * self.speed.effective_rate
        } else {
            0.
        };
        (self.position + elapsed).clamp(0., self.duration.max(0.))
    }
}

/// The current immutable UI projection of the application services.
///
/// Readers retain the shared projection they are rendering while producers
/// publish a new root snapshot. Large catalog and lyric payloads remain shared
/// through their existing `Arc` fields.
#[derive(Clone)]
pub struct Snapshot {
    pub playback: Arc<Playback>,
    pub catalog: Arc<Catalog>,
    pub(super) queue_revision: Option<u64>,
    pub lyrics: Arc<Lyrics>,
    pub artwork: Arc<Artwork>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            playback: Arc::new(Playback::default()),
            catalog: Arc::new(Catalog::default()),
            queue_revision: None,
            lyrics: Arc::new(Lyrics::default()),
            artwork: Arc::new(Artwork::default()),
        }
    }
}

#[derive(Clone, Default)]
pub struct State(Arc<RwLock<Arc<Snapshot>>>);

impl State {
    pub fn snapshot(&self) -> Arc<Snapshot> {
        // A poisoned projection may be partially mutated; fail closed on every access.
        let current = self.0.read().expect("client projection state poisoned");
        Arc::clone(&current)
    }

    fn update<R>(&self, update: impl FnOnce(&mut Snapshot) -> R) -> R {
        let mut current = self.0.write().expect("client projection state poisoned");
        update(Arc::make_mut(&mut current))
    }

    /// Atomically update track-scoped outputs only while their playback identity is current.
    pub(super) fn update_track_if<R>(
        &self,
        is_current: impl FnOnce(&Playback) -> bool,
        update: impl FnOnce(&mut Lyrics, &mut Artwork) -> R,
    ) -> Option<R> {
        let mut current = self.0.write().expect("client projection state poisoned");
        let snapshot = Arc::make_mut(&mut current);
        if !is_current(&snapshot.playback) {
            return None;
        }
        let lyrics = Arc::make_mut(&mut snapshot.lyrics);
        let artwork = Arc::make_mut(&mut snapshot.artwork);
        Some(update(lyrics, artwork))
    }

    pub(super) fn update_playback(&self, update: impl FnOnce(&mut Playback) -> bool) -> bool {
        let mut current = self.0.write().expect("client projection state poisoned");
        let mut playback = current.playback.as_ref().clone();
        if !update(&mut playback) {
            return false;
        }
        let mut snapshot = current.as_ref().clone();
        snapshot.playback = Arc::new(playback);
        *current = Arc::new(snapshot);
        true
    }

    /// Commit rows prepared outside the root lock without replacing unrelated domains.
    /// `None` keeps the existing rows when a full read confirms the same projection.
    pub(super) fn publish_queue(
        &self,
        base: &Snapshot,
        revision: u64,
        rows: Option<Arc<Vec<Arc<sumi_application::app_database::QueueEntryRecord>>>>,
    ) -> bool {
        let mut current = self.0.write().expect("client projection state poisoned");
        if current.queue_revision != base.queue_revision
            || current
                .queue_revision
                .is_some_and(|current| revision < current)
            || !Arc::ptr_eq(&current.catalog.queue, &base.catalog.queue)
        {
            return false;
        }
        let next = Arc::make_mut(&mut current);
        if let Some(rows) = rows {
            let catalog = Arc::make_mut(&mut next.catalog);
            catalog.queue = rows;
            catalog.revision += 1;
        }
        next.queue_revision = Some(revision);
        true
    }

    pub(super) fn update_catalog<R>(&self, update: impl FnOnce(&mut Catalog) -> R) -> R {
        self.update(|snapshot| update(Arc::make_mut(&mut snapshot.catalog)))
    }

    pub(super) fn update_lyrics<R>(&self, update: impl FnOnce(&mut Lyrics) -> R) -> R {
        self.update(|snapshot| update(Arc::make_mut(&mut snapshot.lyrics)))
    }
}

#[cfg(test)]
mod tests {
    use super::State;
    use std::{
        panic::{AssertUnwindSafe, catch_unwind},
        sync::Arc,
    };

    #[test]
    fn panicking_update_invalidates_projection_access() {
        let state = State::default();
        let previous = state.snapshot();

        let interrupted = catch_unwind(AssertUnwindSafe(|| {
            state.update(|snapshot| {
                Arc::make_mut(&mut snapshot.playback).title = "Partial update".into();
                panic!("interrupted projection update");
            });
        }));

        assert!(interrupted.is_err());
        assert_eq!(previous.playback.title, "");
        assert!(catch_unwind(AssertUnwindSafe(|| state.snapshot())).is_err());

        let mut ran = false;
        let rejected = catch_unwind(AssertUnwindSafe(|| {
            state.update(|_| ran = true);
        }));
        assert!(rejected.is_err());
        assert!(!ran);
    }

    #[test]
    fn publishing_a_domain_snapshot_preserves_older_root_readers() {
        let state = State::default();
        let previous = state.snapshot();

        state.update_playback(|playback| {
            playback.title = "Updated title".into();
            true
        });

        let current = state.snapshot();
        assert_eq!(previous.playback.title, "");
        assert_eq!(current.playback.title, "Updated title");
        assert!(!Arc::ptr_eq(&previous, &current));
        assert!(Arc::ptr_eq(&previous.catalog, &current.catalog));
        assert!(Arc::ptr_eq(&previous.lyrics, &current.lyrics));
        assert!(Arc::ptr_eq(&previous.artwork, &current.artwork));
    }
}

#[cfg(test)]
mod playback_tests;
