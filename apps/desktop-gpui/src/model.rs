mod modes;
pub use modes::{repeat_icon, repeat_label_key, shuffle_icon, shuffle_label_key};
use serde::Serialize;
use std::time::Instant;
pub use sumi_application::player::{RepeatMode, ShuffleMode};

pub type Word = sumi_application::application::lyrics::LyricWord;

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
    pub speed: sumi_application::application::playback::SpeedSnapshot,
    pub anchor: Instant,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub file_path: Option<String>,
    pub media_id: Option<String>,
    pub track_id: Option<sumi_application::TrackId>,
    pub provider_metadata: Option<sumi_application::track_metadata::ProviderTrackMetadata>,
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
    /// Accept a snapshot read from the service projection worker.
    ///
    /// Playback snapshots have one writer. Events and command completions only
    /// invalidate that worker, so replies never merge with independently mutated
    /// UI state.
    pub fn apply_snapshot(
        &mut self,
        state: &sumi_application::application::playback::PlaybackSnapshot,
        now: Instant,
    ) -> bool {
        let mut next = self.clone();
        next.project_snapshot(state, now);
        if self.same_projection(&next, now) {
            return false;
        }
        *self = next;
        true
    }

    fn project_snapshot(
        &mut self,
        state: &sumi_application::application::playback::PlaybackSnapshot,
        now: Instant,
    ) {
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

pub type Track = sumi_application::library_catalog::LibraryTrackSummaryRecord;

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
pub type Library = sumi_application::application::library::LibraryCatalogRecord;

pub type QueueEntry = sumi_application::app_database::QueueEntryRecord;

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
            .unwrap_or_else(|| match &self.source {
                sumi_application::app_database::QueueEntrySource::Path { path, .. } => {
                    path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()
                }
                sumi_application::app_database::QueueEntrySource::OnlinePending { online } => {
                    online.track_id.to_string()
                }
            })
    }
    fn is_current(&self, playback: &Playback) -> bool {
        playback.current_queue_entry_id == Some(self.entry_id)
    }

    fn same_projection(&self, other: &Self) -> bool {
        self.entry_id == other.entry_id
            && self.order_index() == other.order_index()
            && self.source == other.source
            && self.title == other.title
            && self.artist == other.artist
            && self.media_id == other.media_id
            && self.external_artwork_url == other.external_artwork_url
    }
}

pub fn empty_library() -> Library {
    sumi_application::application::library::LibraryCatalogRecord {
        stats: sumi_application::library_catalog::LibrarySummaryStatsRecord {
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
