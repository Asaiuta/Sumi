//! Display clock shared by lyric surfaces; positive offsets advance the lyrics.
use crate::model::Playback;
use std::time::{Duration, Instant};
#[derive(Clone, Copy)]
pub struct LyricClock<'a> {
    pub playback: &'a Playback,
    pub offset: f64,
}
impl<'a> LyricClock<'a> {
    pub fn new(playback: &'a Playback, offset_ms: i32) -> Self {
        Self {
            playback,
            offset: f64::from(offset_ms) / 1000.,
        }
    }
    pub fn at(self, now: Instant) -> f64 {
        self.playback.at(now) + self.offset
    }
    pub fn end(self) -> f64 {
        self.playback.duration + self.offset
    }
    pub fn seek(self, lyric_time: f64) -> f64 {
        (lyric_time - self.offset).clamp(0., self.playback.duration.max(0.))
    }
    pub fn deadline(self, lyric_time: f64) -> Option<Instant> {
        // While a requested seek is unconfirmed the anchor still describes the
        // old position, so a deadline computed from it fires at the wrong time.
        // The confirming update reschedules every lyric surface.
        if self.playback.seek_intent_position(Instant::now()).is_some() {
            return None;
        }
        let delay =
            Duration::try_from_secs_f64(lyric_time - self.offset - self.playback.position).ok()?;
        self.playback.anchor.checked_add(delay)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delayed_lyrics_keep_preroll_and_deadlines_in_audio_time() {
        let p = Playback {
            position: 0.,
            duration: 10.,
            ..Default::default()
        };
        let delayed = LyricClock::new(&p, -500);
        assert_eq!(delayed.at(p.anchor), -0.5);
        assert_eq!(
            delayed.deadline(0.),
            Some(p.anchor + Duration::from_millis(500))
        );
        assert_eq!(delayed.seek(2.), 2.5);
        let advanced = LyricClock::new(&p, 500);
        assert_eq!(advanced.seek(0.), 0.);
        assert_eq!(advanced.end(), 10.5);
        assert_eq!(
            advanced.deadline(2.),
            Some(p.anchor + Duration::from_millis(1500))
        );
    }
}
