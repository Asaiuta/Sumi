use std::time::{Duration, Instant};

use crate::application::lastfm_api::{Scrobble, TrackMetadata};

const MIN_TRACK_DURATION_SECS: u32 = 30;
const MAX_SCROBBLE_THRESHOLD: Duration = Duration::from_secs(240);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PlaybackUpdate {
    Started(TrackMetadata),
    Scrobble(Scrobble),
}

/// Monotonic playback clock for one queue occurrence, bound to the Last.fm
/// account generation that was connected when playback started. Timing is
/// tracked independently of metadata readiness so late tags still report.
pub(crate) struct Session {
    account_generation: u64,
    artist: Option<String>,
    title: Option<String>,
    album: Option<String>,
    duration: Option<Duration>,
    accumulated: Duration,
    segment_started: Option<Instant>,
    started_at_epoch_secs: Option<i64>,
    now_playing_offered: bool,
    scrobble_offered: bool,
}

impl Session {
    pub(crate) fn new(account_generation: u64) -> Self {
        Self {
            account_generation,
            artist: None,
            title: None,
            album: None,
            duration: None,
            accumulated: Duration::ZERO,
            segment_started: None,
            started_at_epoch_secs: None,
            now_playing_offered: false,
            scrobble_offered: false,
        }
    }

    pub(crate) fn account_generation(&self) -> u64 {
        self.account_generation
    }

    /// Fill missing metadata fields without overwriting already populated values
    /// (for example, CUE or library-enriched track metadata).
    pub(crate) fn update_metadata(
        &mut self,
        artist: Option<&str>,
        title: Option<&str>,
        album: Option<&str>,
        duration_secs: Option<f64>,
    ) {
        if self.scrobble_offered {
            return;
        }
        if self.artist.is_none() {
            self.artist = normalize_text(artist);
        }
        if self.title.is_none() {
            self.title = normalize_text(title);
        }
        if self.album.is_none() {
            self.album = normalize_text(album);
        }
        if self.duration.is_none() {
            self.duration = parse_duration(duration_secs);
        }
    }

    pub(crate) fn needs_metadata(&self) -> bool {
        !self.scrobble_offered
            && (self.artist.is_none()
                || self.title.is_none()
                || self.album.is_none()
                || self.duration.is_none())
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

        let Some(track) = self.resolved_track() else {
            return Vec::new();
        };

        let mut updates = Vec::with_capacity(2);
        if audible && !self.now_playing_offered {
            self.now_playing_offered = true;
            updates.push(PlaybackUpdate::Started(track.clone()));
        }
        if !self.scrobble_offered
            && self.duration.is_none_or(|duration| {
                duration > Duration::from_secs(u64::from(MIN_TRACK_DURATION_SECS))
            })
            && self.played(now) >= self.scrobble_threshold()
            && let Some(timestamp) = self.started_at_epoch_secs
        {
            self.scrobble_offered = true;
            updates.push(PlaybackUpdate::Scrobble(Scrobble { track, timestamp }));
        }
        updates
    }

    pub(crate) fn finish(&mut self, now: Instant) -> Vec<PlaybackUpdate> {
        self.sync(false, now, 0)
    }

    #[cfg(test)]
    pub(crate) fn add_test_accumulated(&mut self, elapsed: Duration, started_at: i64) {
        self.accumulated += elapsed;
        self.started_at_epoch_secs.get_or_insert(started_at);
    }

    fn resolved_track(&self) -> Option<TrackMetadata> {
        let artist = self.artist.as_ref()?;
        let title = self.title.as_ref()?;
        let mut track = TrackMetadata::new(artist, title);
        track.album = self.album.clone();
        track.duration = self
            .duration
            .map(|value| value.as_secs().min(u64::from(u32::MAX)) as u32);
        Some(track)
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
}

fn normalize_text(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn parse_duration(duration_secs: Option<f64>) -> Option<Duration> {
    duration_secs
        .filter(|value| value.is_finite() && *value > 0.0)
        .and_then(|value| Duration::try_from_secs_f64(value).ok())
}

#[cfg(test)]
mod tests {
    use super::{MIN_TRACK_DURATION_SECS, PlaybackUpdate, Session};
    use std::time::{Duration, Instant};

    fn session_with(
        artist: Option<&str>,
        title: Option<&str>,
        album: Option<&str>,
        duration: Option<f64>,
    ) -> Session {
        let mut session = Session::new(1);
        session.update_metadata(artist, title, album, duration);
        session
    }

    fn session(duration: f64) -> Session {
        session_with(Some("Artist"), Some("Track"), Some("Album"), Some(duration))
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
        let mut unknown = session_with(Some("Artist"), Some("Track"), None, None);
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

        let mut invalid = session_with(Some("Artist"), Some("Track"), None, Some(f64::NAN));
        invalid.sync(true, now, 50);
        assert!(
            invalid
                .sync(true, now + Duration::from_secs(240), 0)
                .iter()
                .any(|item| matches!(item, PlaybackUpdate::Scrobble(_)))
        );
    }

    #[test]
    fn accumulates_time_before_late_metadata_and_preserves_start_timestamp() {
        let now = Instant::now();
        let mut track = Session::new(7);
        assert_eq!(track.account_generation(), 7);
        assert!(track.needs_metadata());
        assert!(track.sync(true, now, 1_700_000_000).is_empty());
        assert!(
            track
                .sync(true, now + Duration::from_secs(50), 0)
                .is_empty()
        );

        track.update_metadata(Some("  Artist "), Some("Track"), Some("   "), Some(80.0));
        let updates = track.sync(true, now + Duration::from_secs(50), 1_700_000_050);
        assert_eq!(updates.len(), 2);
        let PlaybackUpdate::Started(started) = &updates[0] else {
            panic!("expected Started");
        };
        assert_eq!(started.artist, "Artist");
        assert_eq!(started.track, "Track");
        assert_eq!(started.album, None);
        assert_eq!(started.duration, Some(80));
        let PlaybackUpdate::Scrobble(scrobble) = &updates[1] else {
            panic!("expected Scrobble");
        };
        assert_eq!(scrobble.timestamp, 1_700_000_000);
        assert!(!track.needs_metadata());
    }

    #[test]
    fn late_metadata_fills_missing_fields_without_overwriting_existing_and_respects_short_duration()
    {
        let now = Instant::now();
        let mut cue = session_with(
            Some("CUE Artist"),
            Some("CUE Track"),
            Some("CUE Album"),
            Some(120.0),
        );
        assert!(!cue.needs_metadata());
        cue.update_metadata(
            Some("Disc Artist"),
            Some("Disc"),
            Some("Disc Album"),
            Some(3600.0),
        );
        let updates = cue.sync(true, now, 100);
        let PlaybackUpdate::Started(started) = &updates[0] else {
            panic!("expected Started");
        };
        assert_eq!(started.artist, "CUE Artist");
        assert_eq!(started.track, "CUE Track");
        assert_eq!(started.album.as_deref(), Some("CUE Album"));
        assert_eq!(started.duration, Some(120));

        let mut short = session_with(Some("Artist"), None, None, Some(0.0));
        assert!(short.sync(true, now, 100).is_empty());
        short.update_metadata(None, Some("Interlude"), None, Some(20.0));
        let updates = short.sync(false, now + Duration::from_secs(20), 0);
        assert!(updates.is_empty());

        let mut untagged = Session::new(1);
        assert!(untagged.sync(true, now, 100).is_empty());
        assert!(untagged.finish(now + Duration::from_secs(300)).is_empty());
    }
}
