mod modes;
pub use modes::{repeat_icon, repeat_label_key, shuffle_icon, shuffle_label_key};
use serde::Serialize;
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
pub use sumi_app::player::{RepeatMode, ShuffleMode};

/// A seek the user asked for that the engine has not confirmed yet.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SeekIntent {
    position: f64,
    until: Instant,
}

/// Upper bound on how long a requested seek stands in for the engine clock.
/// The V2 callback confirms within a few milliseconds; this only covers a seek
/// the engine never applies, so the display returns to the real clock instead
/// of freezing on a target that will not arrive.
const SEEK_INTENT_TIMEOUT: Duration = Duration::from_millis(2_000);

pub type Word = sumi_app::application::lyrics::LyricWord;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct LyricLine {
    pub time: f64,
    pub end_time: Option<f64>,
    pub text: String,
    pub translated: Option<String>,
    pub roman: Option<String>,
    pub words: Vec<Word>,
}

#[derive(Clone, Debug)]
pub struct Playback {
    pub playing: bool,
    pub paused: bool,
    pub duration: f64,
    pub position: f64,
    pub speed: sumi_app::application::playback::SpeedSnapshot,
    pub anchor: Instant,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub file_path: Option<String>,
    pub media_id: Option<String>,
    pub track_id: Option<sumi_app::TrackId>,
    pub current_queue_entry_id: Option<i64>,
    pub volume: f64,
    pub repeat: RepeatMode,
    pub shuffle: ShuffleMode,
    pub heartbeat: bool,
    pub fm: Option<sumi_app::application::ncm::radio::FmOptions>,
    pub has_cover_art: bool,
    pub revision: u64,
    pub transport_revision: u64,
    pub clock_revision: u64,
    pub ancillary_revision: u64,
    /// Explicit seek identity, independent of periodic clock corrections.
    pub seek_revision: u64,
    pub ab_loop: sumi_app::application::playback::AbLoopSnapshot,
    /// The pending seek target. Shared by every clone: each surface keeps its
    /// own projection of the same playback state, and they must agree on the
    /// target or one of them rewinds the others.
    pub(crate) seek_intent: Arc<Mutex<Option<SeekIntent>>>,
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
            current_queue_entry_id: None,
            volume: 0.7,
            repeat: RepeatMode::Off,
            shuffle: ShuffleMode::Off,
            heartbeat: false,
            fm: None,
            has_cover_art: false,
            revision: 0,
            transport_revision: 0,
            clock_revision: 0,
            ancillary_revision: 0,
            seek_revision: 0,
            ab_loop: Default::default(),
            seek_intent: Arc::new(Mutex::new(None)),
        }
    }
}

#[derive(Clone, Copy)]
pub enum ReplyScope {
    Snapshot,
    Volume,
    Repeat,
    Shuffle,
}

pub struct StateStamp {
    transport: u64,
    clock: u64,
    ancillary: u64,
    identity: (Option<String>, Option<String>, Option<sumi_app::TrackId>),
    queue_entry_id: Option<i64>,
}

impl Playback {
    pub fn stamp(&self) -> StateStamp {
        StateStamp {
            transport: self.transport_revision,
            clock: self.clock_revision,
            ancillary: self.ancillary_revision,
            identity: (self.file_path.clone(), self.media_id.clone(), self.track_id),
            queue_entry_id: self.current_queue_entry_id,
        }
    }

    pub fn apply_snapshot_reply(
        &mut self,
        snapshot: &sumi_app::application::playback::PlaybackSnapshot,
        before: &StateStamp,
        scope: ReplyScope,
        now: Instant,
    ) -> bool {
        let mut next = self.clone();
        let confirmed_seek = next.project_snapshot(snapshot, now);
        let accepted = self.merge_reply(next, before, scope, now);
        if accepted && matches!(scope, ReplyScope::Snapshot) && confirmed_seek {
            self.confirm_seek();
        }
        accepted
    }

    pub fn apply_snapshot(
        &mut self,
        state: &sumi_app::application::playback::PlaybackSnapshot,
        now: Instant,
    ) {
        if self.project_snapshot(state, now) {
            self.confirm_seek();
        }
    }

    fn project_snapshot(
        &mut self,
        state: &sumi_app::application::playback::PlaybackSnapshot,
        now: Instant,
    ) -> bool {
        self.duration = state.duration.max(0.);
        self.position = state.current_time.clamp(0., self.duration);
        self.speed = state.speed;
        self.playing = state.is_playing;
        self.paused = state.is_paused;
        self.ab_loop = state.ab_loop.clone();
        // A reported revision above ours is the engine saying it applied a
        // seek; that is the only signal that retires a pending target.
        let confirmed = state.seek_revision > self.seek_revision;
        self.seek_revision = self.seek_revision.max(state.seek_revision);
        self.anchor = now;
        self.volume = f64::from(state.volume).clamp(0., 1.);
        self.repeat = state.repeat_mode;
        self.shuffle = state.shuffle_mode;
        self.heartbeat = state.heartbeat;
        self.fm = state.fm.clone();
        self.file_path = state.file_path.clone();
        self.media_id = state.media_id.clone();
        self.track_id = state.track_id;
        self.current_queue_entry_id = state.current_queue_entry_id;
        self.title = state
            .title
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| self.file_path.clone())
            .unwrap_or_default();
        self.artist = state.artist.clone().unwrap_or_default();
        self.album = state.album.clone().unwrap_or_default();
        self.has_cover_art = state.has_cover_art;
        confirmed
    }

    fn merge_reply(
        &mut self,
        mut next: Self,
        before: &StateStamp,
        scope: ReplyScope,
        now: Instant,
    ) -> bool {
        if self.ancillary_revision != before.ancillary {
            return false;
        }
        let same_track = self.file_path == next.file_path
            && self.media_id == next.media_id
            && self.track_id == next.track_id
            && self.current_queue_entry_id == next.current_queue_entry_id;
        let seeked = next.seek_revision != self.seek_revision;
        if !matches!(scope, ReplyScope::Snapshot) {
            if !same_track
                || before.identity.0 != self.file_path
                || before.identity.1 != self.media_id
                || before.identity.2 != self.track_id
                || before.queue_entry_id != self.current_queue_entry_id
            {
                return false;
            }
            let changed = match scope {
                ReplyScope::Volume => {
                    let changed = self.volume != next.volume;
                    self.volume = next.volume;
                    changed
                }
                ReplyScope::Repeat => {
                    let changed = self.repeat != next.repeat;
                    self.repeat = next.repeat;
                    changed
                }
                ReplyScope::Shuffle => {
                    let changed = self.shuffle != next.shuffle;
                    self.shuffle = next.shuffle;
                    changed
                }
                ReplyScope::Snapshot => unreachable!(),
            };
            if changed {
                self.ancillary_revision += 1;
                self.revision += 1;
            }
            return changed;
        }
        if self.transport_revision != before.transport {
            return false;
        }
        if self.clock_revision != before.clock {
            // The query started before a newer event sample. Retaining only
            // the newest position without its anchor would also rewind time.
            if !same_track {
                return false;
            }
            if !seeked {
                next.position = self.position;
                next.anchor = self.anchor;
            }
        }
        let ancillary = self.volume != next.volume
            || self.repeat != next.repeat
            || self.heartbeat != next.heartbeat
            || self.fm != next.fm
            || self.shuffle != next.shuffle
            || self.ab_loop != next.ab_loop
            || self.speed != next.speed;
        let content = !same_track
            || self.playing != next.playing
            || self.paused != next.paused
            || self.duration != next.duration
            || self.title != next.title
            || self.artist != next.artist
            || self.album != next.album
            || self.has_cover_art != next.has_cover_art;
        let clock = (self.at(now) - next.at(now)).abs() > 0.05
            || self.speed.effective_rate != next.speed.effective_rate;
        if !content && !ancillary && !clock && !seeked {
            return false;
        }
        if !clock && !content && !seeked {
            next.position = self.position;
            next.anchor = self.anchor;
        }
        next.revision = self.revision + 1;
        next.transport_revision = self.transport_revision + u64::from(content || seeked);
        next.clock_revision = self.clock_revision + u64::from(clock || content || seeked);
        next.ancillary_revision = self.ancillary_revision + u64::from(ancillary);
        *self = next;
        true
    }
    /// Record the target of a seek the user has asked for. Display clocks read
    /// it until the engine confirms, so no surface can rewind to the position
    /// the drag started from.
    pub fn intend_seek(&self, position: f64, now: Instant) {
        let position = position.clamp(0., self.duration.max(0.));
        *self.intent_slot() = Some(SeekIntent {
            position,
            until: now + SEEK_INTENT_TIMEOUT,
        });
    }

    /// The pending target while it is still unconfirmed and unexpired.
    pub fn seek_intent_position(&self, now: Instant) -> Option<f64> {
        let mut slot = self.intent_slot();
        match *slot {
            Some(intent) if now < intent.until => Some(intent.position),
            Some(_) => {
                *slot = None;
                None
            }
            None => None,
        }
    }

    fn confirm_seek(&self) {
        *self.intent_slot() = None;
    }

    fn intent_slot(&self) -> MutexGuard<'_, Option<SeekIntent>> {
        self.seek_intent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn at(&self, now: Instant) -> f64 {
        if let Some(position) = self.seek_intent_position(now) {
            return position;
        }
        let elapsed = if self.playing {
            now.saturating_duration_since(self.anchor).as_secs_f64() * self.speed.effective_rate
        } else {
            0.
        };
        (self.position + elapsed).clamp(0., self.duration.max(0.))
    }

    pub fn apply_application_event(
        &mut self,
        event: &sumi_app::application::messages::Event,
        now: Instant,
    ) -> bool {
        use sumi_app::application::messages::Event;
        if matches!(event, Event::Seek { revision, .. } if *revision < self.seek_revision) {
            return false;
        }
        match event {
            Event::Position { position, .. }
            | Event::Play { position, .. }
            | Event::Pause { position, .. }
            | Event::Seek { position, .. }
            | Event::Stop { position, .. }
            | Event::PlaybackEnded(position) => {
                if !position.is_finite() || *position < 0. {
                    return false;
                }
                self.position = position.min(self.duration);
                self.anchor = now;
                match event {
                    Event::Play { .. } => {
                        self.playing = true;
                        self.paused = false;
                    }
                    Event::Pause { .. } => {
                        self.playing = false;
                        self.paused = true;
                    }
                    Event::Stop { .. } | Event::PlaybackEnded(_) => {
                        self.playing = false;
                        self.paused = false;
                        // The target belongs to the track that just ended.
                        self.confirm_seek();
                    }
                    Event::Seek { revision, .. } => {
                        self.seek_revision = self.seek_revision.max(*revision);
                        self.confirm_seek();
                    }
                    _ => {}
                }
                self.transport_revision += u64::from(!matches!(event, Event::Position { .. }));
                self.clock_revision += 1;
            }
            Event::LoadError(_) => {
                self.playing = false;
                self.paused = false;
                self.confirm_seek();
                self.transport_revision += 1;
            }
            Event::TrackChanged(snapshot) => {
                self.apply_snapshot(snapshot, now);
                self.confirm_seek();
                self.transport_revision += 1;
                self.clock_revision += 1;
            }
            _ => return false,
        }
        self.revision += 1;
        true
    }
}

pub fn active_line(lines: &[LyricLine], position: f64) -> Option<usize> {
    lines
        .partition_point(|line| line.time <= position)
        .checked_sub(1)
}

pub fn validate_lyrics(lines: &[LyricLine]) -> bool {
    let mut previous = -1.;
    for line in lines {
        if !line.time.is_finite() || line.time < previous || line.time < 0. {
            return false;
        }
        if line
            .end_time
            .is_some_and(|end| !end.is_finite() || end < line.time)
        {
            return false;
        }
        previous = line.time;
        let mut word_start = line.time;
        for word in &line.words {
            if !word.start_time.is_finite()
                || !word.end_time.is_finite()
                || word.start_time < word_start
                || word.end_time < word.start_time
            {
                return false;
            }
            word_start = word.start_time;
        }
    }
    true
}

#[cfg(test)]
mod tests;

pub type Track = sumi_app::app_database::LibraryTrackSummaryRecord;

pub trait TrackPresentation {
    fn quality(&self) -> Option<&'static str>;
    fn label(&self) -> &str;
}

impl TrackPresentation for Track {
    fn quality(&self) -> Option<&'static str> {
        let extension = self
            .file_name
            .rsplit_once('.')
            .map(|(_, ext)| ext)
            .unwrap_or_default();
        let is = |extensions: &[&str]| {
            extensions
                .iter()
                .any(|ext| extension.eq_ignore_ascii_case(ext))
        };
        if is(&["dsd", "dsf", "dff"])
            || (self.sample_rate.is_some_and(|r| r >= 96000)
                && self.bits_per_sample.is_some_and(|b| b >= 24))
        {
            return Some("Hi-Res");
        }
        if is(&[
            "flac", "wav", "wave", "aiff", "aif", "aifc", "alac", "ape", "wv", "tak", "tta",
        ]) {
            return Some("SQ");
        }
        self.bitrate_bps.map(|bps| {
            if bps >= 320000. {
                "HQ"
            } else if bps >= 160000. {
                "MQ"
            } else {
                "LQ"
            }
        })
    }

    fn label(&self) -> &str {
        self.title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.file_name)
    }
}
pub type Library = sumi_app::app_database::LibraryCatalogRecord;

pub type QueueEntry = sumi_app::app_database::QueueEntryRecord;

#[cfg(test)]
pub(crate) mod test_support;

pub trait QueueEntryPresentation {
    fn order_index(&self) -> i64;
    fn label(&self) -> String;
    fn is_current(&self, playback: &Playback) -> bool;
    fn same_projection(&self, other: &Self) -> bool;
}

impl QueueEntryPresentation for QueueEntry {
    fn order_index(&self) -> i64 {
        self.shuffle_index.unwrap_or(self.position_index)
    }

    fn label(&self) -> String {
        self.title
            .as_ref()
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| {
                self.source_path
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(&self.source_path)
                    .to_owned()
            })
    }
    fn is_current(&self, playback: &Playback) -> bool {
        playback.current_queue_entry_id == Some(self.entry_id)
    }

    fn same_projection(&self, other: &Self) -> bool {
        self.entry_id == other.entry_id
            && self.order_index() == other.order_index()
            && self.source_path == other.source_path
            && self.title == other.title
            && self.artist == other.artist
            && self.media_id == other.media_id
            && self.external_artwork_url == other.external_artwork_url
    }
}

pub fn empty_library() -> Library {
    sumi_app::app_database::LibraryCatalogRecord {
        stats: sumi_app::app_database::LibrarySummaryStatsRecord {
            total_count: 0,
            total_size_bytes: 0,
            revision: String::new(),
        },
        tracks: Vec::new(),
        folders: Vec::new(),
        roots: Vec::new(),
    }
}

pub fn format_bytes(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < units.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

pub fn timestamp(seconds: f64) -> String {
    let seconds = if seconds.is_finite() {
        seconds.max(0.) as u64
    } else {
        0
    };
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}
