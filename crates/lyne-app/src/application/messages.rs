//! Typed application events. JSON encoding belongs to executable adapters.
use super::playback::PlaybackSnapshot;
use crate::audio_settings::AudioSettingsSnapshot;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum Event {
    Position {
        position: f64,
        timestamp: u64,
    },
    LoadComplete {
        file_path: Option<String>,
        duration: f64,
    },
    LoadError(String),
    TrackChanged(Arc<PlaybackSnapshot>),
    QueueUpdated,
    PlaybackEnded(f64),
    Play {
        position: f64,
        timestamp: u64,
    },
    Pause {
        position: f64,
        timestamp: u64,
    },
    Stop {
        position: f64,
        timestamp: u64,
    },
    Seek {
        position: f64,
        timestamp: u64,
        revision: u64,
    },
    HistoryUpdated(u64),
    LikesUpdated,
    SettingsChanged(Arc<AudioSettingsSnapshot>),
    PreloadReset,
}

pub(crate) fn channel() -> tokio::sync::broadcast::Sender<Event> {
    tokio::sync::broadcast::channel(256).0
}
