//! Shared external playback operations and path-free response projections.
use super::{AppError, AppServices, playback::PlaybackSnapshot};
use crate::{
    app_database::{ControlQueuePage, ControlTrack},
    player::{RepeatMode, ShuffleMode},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "command",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Command {
    GetPlaybackStatus {},
    GetQueue {
        offset: Option<u64>,
        #[serde(default = "default_limit")]
        limit: u32,
    },
    SearchSongs {
        query: String,
        #[serde(default = "default_limit")]
        limit: u32,
    },
    GetTrackDetails {
        track_id: String,
    },
    Resume {},
    Pause {},
    Stop {},
    NextTrack {},
    PreviousTrack {},
    Seek {
        position_ms: f64,
    },
    AddToQueue {
        track_id: String,
    },
    PlayNext {
        track_id: String,
    },
    ReplaceQueueAndPlay {
        track_id: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Control,
    Replace,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Reply {
    Playback(PlaybackStatus),
    Queue(ControlQueuePage),
    Search {
        tracks: Vec<ControlTrack>,
    },
    Track(TrackDetails),
    Queued {
        queued: bool,
    },
    Scheduled {
        accepted: bool,
    },
    Replaced {
        #[serde(flatten)]
        playback: PlaybackStatus,
        #[serde(rename = "queueReplaced")]
        queue_replaced: bool,
        #[serde(rename = "queuedCount")]
        queued_count: usize,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackStatus {
    is_playing: bool,
    is_paused: bool,
    is_loading: bool,
    position_ms: f64,
    duration_ms: f64,
    volume: f32,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    repeat: RepeatMode,
    shuffle: ShuffleMode,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackDetails {
    id: String,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    track_number: Option<u32>,
    disc_number: Option<u32>,
    genre: Option<String>,
    year: Option<u32>,
    duration_ms: Option<f64>,
    sample_rate: Option<u32>,
    channels: Option<u32>,
    bitrate_bps: Option<f64>,
    bits_per_sample: Option<u32>,
    size_bytes: Option<u64>,
    has_artwork: bool,
}

fn default_limit() -> u32 {
    20
}

impl Command {
    pub fn access(&self) -> Access {
        match self {
            Self::GetPlaybackStatus {}
            | Self::GetQueue { .. }
            | Self::SearchSongs { .. }
            | Self::GetTrackDetails { .. } => Access::Read,
            Self::ReplaceQueueAndPlay { .. } => Access::Replace,
            _ => Access::Control,
        }
    }

    pub async fn execute(self, services: &AppServices) -> Result<Reply, AppError> {
        let playback = services.playback();
        let queue = services.queue();
        let library = services.library();
        let state = match self {
            Self::GetPlaybackStatus {} => playback.snapshot()?.result().await?,
            Self::GetQueue { offset, limit } => {
                return Ok(Reply::Queue(
                    queue.control_page(offset, limit)?.result().await?,
                ));
            }
            Self::SearchSongs { query, limit } => {
                let tracks = library
                    .search_control_tracks(query, limit as usize)?
                    .result()
                    .await?;
                return Ok(Reply::Search { tracks });
            }
            Self::GetTrackDetails { track_id } => {
                validate_id(&track_id)?;
                let item = library
                    .control_track_details(track_id.clone())?
                    .result()
                    .await?
                    .item;
                return Ok(Reply::Track(TrackDetails {
                    id: track_id,
                    title: bounded(item.title),
                    artist: bounded(item.artist),
                    album: bounded(item.album),
                    track_number: item.track_number,
                    disc_number: item.disc_number,
                    genre: bounded(item.genre),
                    year: item.year,
                    duration_ms: item.duration_secs.map(|seconds| seconds * 1000.),
                    sample_rate: item.sample_rate,
                    channels: item.channels,
                    bitrate_bps: item.bitrate_bps,
                    bits_per_sample: item.bits_per_sample,
                    size_bytes: item.size_bytes,
                    has_artwork: item.has_cover_art || item.external_artwork_url.is_some(),
                }));
            }
            Self::Resume {} => playback.play()?.result().await?,
            Self::Pause {} => playback.pause()?.result().await?,
            Self::Stop {} => playback.stop()?.result().await?,
            Self::NextTrack {} => queue.next()?.result().await?.snapshot,
            Self::PreviousTrack {} => queue.previous()?.result().await?,
            Self::Seek { position_ms } => {
                if !position_ms.is_finite() || position_ms < 0. {
                    return Err(AppError::InvalidInput("Invalid position".into()));
                }
                playback.seek(position_ms / 1000.)?.result().await?
            }
            Self::AddToQueue { ref track_id }
            | Self::PlayNext { ref track_id }
            | Self::ReplaceQueueAndPlay { ref track_id } => {
                validate_id(track_id)?;
                let id = library
                    .resolve_control_track(track_id.clone())?
                    .result()
                    .await?;
                return match self {
                    Self::AddToQueue { .. } => {
                        queue.enqueue_media(vec![id])?.result().await?;
                        Ok(Reply::Queued { queued: true })
                    }
                    Self::PlayNext { .. } => {
                        queue.insert_media_next(vec![id])?.result().await?;
                        Ok(Reply::Scheduled { accepted: true })
                    }
                    _ => {
                        let result = queue.replace_from_media(vec![id], None)?.result().await?;
                        Ok(Reply::Replaced {
                            playback: result.state.into(),
                            queue_replaced: true,
                            queued_count: result.queued_count,
                        })
                    }
                };
            }
        };
        Ok(Reply::Playback(state.into()))
    }
}

fn validate_id(id: &str) -> Result<(), AppError> {
    if !(1..=128).contains(&id.chars().count()) {
        return Err(AppError::InvalidInput("Invalid catalog identity".into()));
    }
    Ok(())
}

pub fn bounded(value: Option<String>) -> Option<String> {
    value.map(|v| v.chars().take(256).collect())
}

impl From<PlaybackSnapshot> for PlaybackStatus {
    fn from(value: PlaybackSnapshot) -> Self {
        Self {
            is_playing: value.is_playing,
            is_paused: value.is_paused,
            is_loading: value.is_loading,
            position_ms: value.current_time * 1000.,
            duration_ms: value.duration * 1000.,
            volume: value.volume,
            title: bounded(value.title),
            artist: bounded(value.artist),
            album: bounded(value.album),
            repeat: value.repeat_mode,
            shuffle: value.shuffle_mode,
        }
    }
}

pub fn public_error(error: &AppError) -> &'static str {
    match error {
        AppError::Busy => "Application is busy; retry later",
        AppError::Closing | AppError::Cancelled => "Application is closing",
        AppError::NotFound(_) => "Catalog or queue item was not found",
        AppError::Conflict(_) => "Application state changed; read it again",
        AppError::InvalidInput(_) => "Invalid tool arguments",
        _ => "Application operation failed; inspect local diagnostics",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_control_inputs_are_rejected_before_service_mutations() {
        let (state, directory) = super::super::test_support::playback_test_state("control-inputs");
        let services = AppServices::from_state(&state);
        let executor = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        executor.block_on(async {
            for position_ms in [-1.0, f64::NAN, f64::INFINITY] {
                assert!(matches!(
                    Command::Seek { position_ms }.execute(&services).await,
                    Err(AppError::InvalidInput(_))
                ));
            }
            for track_id in [String::new(), "x".repeat(129)] {
                for command in [
                    Command::GetTrackDetails {
                        track_id: track_id.clone(),
                    },
                    Command::ReplaceQueueAndPlay {
                        track_id: track_id.clone(),
                    },
                    Command::AddToQueue {
                        track_id: track_id.clone(),
                    },
                    Command::PlayNext {
                        track_id: track_id.clone(),
                    },
                ] {
                    assert!(matches!(
                        command.execute(&services).await,
                        Err(AppError::InvalidInput(_))
                    ));
                }
            }
        });
        assert_eq!(
            state
                .player_shared
                .diagnostics
                .seek_revision
                .load(std::sync::atomic::Ordering::Acquire),
            0
        );
        assert!(
            state
                .app_db
                .list_queue_entries("active")
                .unwrap()
                .is_empty()
        );
        drop(executor);
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
