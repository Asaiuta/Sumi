use std::time::{Duration, Instant};

use crate::application::lastfm_api::{Scrobble, TrackMetadata};

const MIN_TRACK_DURATION_SECS: u32 = 30;
const MAX_SCROBBLE_THRESHOLD: Duration = Duration::from_secs(240);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PlaybackUpdate {
    Started(TrackMetadata),
    Scrobble(Scrobble),
}

/// Monotonic playback clock for one queue occurrence. It is intentionally
/// separate from NCM markers: Last.fm has different thresholds and identity.
pub(crate) struct Session {
    track: TrackMetadata,
    duration: Option<Duration>,
    accumulated: Duration,
    segment_started: Option<Instant>,
    started_at_epoch_secs: Option<i64>,
    now_playing_offered: bool,
    scrobble_offered: bool,
}

impl Session {
    pub(crate) fn new(
        artist: impl Into<String>,
        title: impl Into<String>,
        album: Option<String>,
        duration_secs: Option<f64>,
    ) -> Self {
        let duration = duration_secs
            .filter(|value| value.is_finite() && *value > 0.0)
            .and_then(|value| Duration::try_from_secs_f64(value).ok());
        let duration_seconds =
            duration.map(|value| value.as_secs().min(u64::from(u32::MAX)) as u32);
        let mut track = TrackMetadata::new(artist, title);
        track.album = album;
        track.duration = duration_seconds;
        Self {
            track,
            duration,
            accumulated: Duration::ZERO,
            segment_started: None,
            started_at_epoch_secs: None,
            now_playing_offered: false,
            scrobble_offered: false,
        }
    }

    /// Reconcile an audible-playback sample. Loading, paused and stopped time
    /// must be passed as `false`; seek position is deliberately not consulted.
    pub(crate) fn sync(
        &mut self,
        audible: bool,
        now: Instant,
        wall_clock_epoch_secs: i64,
    ) -> Vec<PlaybackUpdate> {
        if audible {
            if self.segment_started.is_none() {
                self.segment_started = Some(now);
                if self.started_at_epoch_secs.is_none() {
                    self.started_at_epoch_secs = Some(wall_clock_epoch_secs.max(0));
                }
            }
        } else if let Some(started) = self.segment_started.take() {
            self.accumulated += now.saturating_duration_since(started);
        }

        let mut updates = Vec::with_capacity(2);
        if audible && !self.now_playing_offered && self.metadata_valid() {
            self.now_playing_offered = true;
            updates.push(PlaybackUpdate::Started(self.track.clone()));
        }
        if !self.scrobble_offered
            && self.metadata_valid()
            && self.duration.is_none_or(|duration| {
                duration > Duration::from_secs(u64::from(MIN_TRACK_DURATION_SECS))
            })
            && self.played(now) >= self.scrobble_threshold()
            && let Some(timestamp) = self.started_at_epoch_secs
        {
            self.scrobble_offered = true;
            updates.push(PlaybackUpdate::Scrobble(Scrobble {
                track: self.track.clone(),
                timestamp,
            }));
        }
        updates
    }

    pub(crate) fn finish(&mut self, now: Instant) -> Vec<PlaybackUpdate> {
        self.sync(false, now, 0)
    }

    fn played(&self, now: Instant) -> Duration {
        self.accumulated
            + self.segment_started.map_or(Duration::ZERO, |started| {
                now.saturating_duration_since(started)
            })
    }

    fn scrobble_threshold(&self) -> Duration {
        self.duration
            .map(|duration| duration.div_f32(2.0).min(MAX_SCROBBLE_THRESHOLD))
            .unwrap_or(MAX_SCROBBLE_THRESHOLD)
    }

    fn metadata_valid(&self) -> bool {
        !self.track.artist.trim().is_empty() && !self.track.track.trim().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::{MIN_TRACK_DURATION_SECS, PlaybackUpdate, Session};
    use std::time::{Duration, Instant};

    fn session(duration: f64) -> Session {
        Session::new("Artist", "Track", Some("Album".into()), Some(duration))
    }

    #[test]
    fn skips_tracks_at_or_below_thirty_seconds_and_scrobbles_long_tracks_at_half() {
        let now = Instant::now();
        for length in [1.0, MIN_TRACK_DURATION_SECS as f64] {
            let mut short = session(length);
            assert!(
                short
                    .sync(true, now, 100)
                    .iter()
                    .any(|item| matches!(item, PlaybackUpdate::Started(_)))
            );
            assert!(
                short
                    .sync(false, now + Duration::from_secs(600), 0)
                    .iter()
                    .all(|item| !matches!(item, PlaybackUpdate::Scrobble(_)))
            );
        }

        let mut just_above_limit = session(30.99);
        just_above_limit.sync(true, now, 100);
        assert!(
            just_above_limit
                .sync(false, now + Duration::from_secs(16), 0)
                .iter()
                .any(|item| matches!(item, PlaybackUpdate::Scrobble(_)))
        );

        let mut track = session(600.0);
        track.sync(true, now, 1234);
        let updates = track.sync(true, now + Duration::from_secs(240), 0);
        let scrobble = updates
            .iter()
            .find_map(|item| match item {
                PlaybackUpdate::Scrobble(scrobble) => Some(scrobble),
                _ => None,
            })
            .expect("four minutes reaches min(duration / 2, 240s)");
        assert_eq!(scrobble.timestamp, 1234);
        assert_eq!(
            track
                .sync(true, now + Duration::from_secs(400), 0)
                .iter()
                .filter(|item| matches!(item, PlaybackUpdate::Scrobble(_)))
                .count(),
            0
        );
    }

    #[test]
    fn paused_and_loading_time_do_not_count_and_resume_is_idempotent() {
        let now = Instant::now();
        let mut track = session(120.0);
        track.sync(true, now, 1000);
        track.sync(true, now + Duration::from_secs(10), 0);
        track.sync(false, now + Duration::from_secs(10), 0);
        track.sync(false, now + Duration::from_secs(90), 0);
        assert!(
            track
                .sync(true, now + Duration::from_secs(90), 0)
                .is_empty()
        );
        let updates = track.sync(true, now + Duration::from_secs(150), 0);
        assert!(
            updates
                .iter()
                .any(|item| matches!(item, PlaybackUpdate::Scrobble(_)))
        );
    }

    #[test]
    fn repeat_occurrence_gets_its_own_now_playing_and_scrobble() {
        let now = Instant::now();
        let mut first = session(60.0);
        let first_updates = first.sync(true, now, 200);
        assert_eq!(
            first_updates
                .iter()
                .filter(|item| matches!(item, PlaybackUpdate::Started(_)))
                .count(),
            1
        );
        let mut second = session(60.0);
        assert_eq!(
            second
                .sync(true, now, 300)
                .iter()
                .filter(|item| matches!(item, PlaybackUpdate::Started(_)))
                .count(),
            1
        );
    }

    #[test]
    fn unknown_or_invalid_duration_uses_bounded_four_minute_threshold() {
        let now = Instant::now();
        let mut unknown = Session::new("Artist", "Track", None, None);
        unknown.sync(true, now, 50);
        assert!(
            unknown
                .sync(true, now + Duration::from_secs(239), 0)
                .is_empty()
        );
        assert!(
            unknown
                .sync(true, now + Duration::from_secs(240), 0)
                .iter()
                .any(|item| matches!(item, PlaybackUpdate::Scrobble(_)))
        );

        let mut invalid = Session::new("Artist", "Track", None, Some(f64::NAN));
        invalid.sync(true, now, 50);
        assert!(
            invalid
                .sync(true, now + Duration::from_secs(240), 0)
                .iter()
                .any(|item| matches!(item, PlaybackUpdate::Scrobble(_)))
        );
    }
}
