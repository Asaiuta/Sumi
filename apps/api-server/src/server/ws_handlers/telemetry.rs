//! Per-client telemetry policy: sampling cadence, progress, preload and spectrum deltas.
use super::session::{Delivery, Frame};
use crate::server::ws_events;
use std::time::Duration;
use sumi_application::application::{
    diagnostics::{WS_IDLE_AFTER_TICKS, WS_IDLE_SLEEP_MS, WS_TICK_INTERVAL_MS},
    playback::monitor::{PlaybackMonitor, Telemetry},
    AppError,
};
use tokio::time::{interval, Interval, MissedTickBehavior};

pub(super) struct TelemetryFeed {
    timer: Interval,
    projection: Projection,
}
impl TelemetryFeed {
    pub fn new(spectrum: bool) -> Self {
        let mut timer = interval(Duration::from_millis(WS_TICK_INTERVAL_MS));
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        Self {
            timer,
            projection: Projection {
                spectrum,
                ..Default::default()
            },
        }
    }

    pub async fn tick(&mut self) {
        self.timer.tick().await;
    }

    pub fn reset_preload(&mut self) {
        self.projection.preload_announced = false;
    }

    pub fn sample(&mut self, monitor: &PlaybackMonitor) -> Result<Vec<Frame>, AppError> {
        let sample = monitor.read(self.projection.spectrum)?;
        let frames = self.projection.project(sample);
        if self.projection.idle_ticks > WS_IDLE_AFTER_TICKS {
            // Slow only this source; application events and inbound close/ping remain ready.
            self.timer
                .reset_after(Duration::from_millis(WS_IDLE_SLEEP_MS));
        }
        Ok(frames)
    }
}

#[derive(Default)]
struct Projection {
    spectrum: bool,
    last_spectrum: Vec<f32>,
    idle_ticks: u32,
    last_load_progress: u64,
    preload_announced: bool,
}
impl Projection {
    fn project(&mut self, sample: Telemetry) -> Vec<Frame> {
        let mut frames = Vec::new();
        if sample.loading && sample.load_progress != self.last_load_progress {
            self.last_load_progress = sample.load_progress;
            frames.push(Frame::event(ws_events::loading_progress(
                sample.load_progress,
            )));
        }
        if !sample.playing && !sample.loading {
            self.idle_ticks = self.idle_ticks.saturating_add(1);
            if self.idle_ticks > WS_IDLE_AFTER_TICKS {
                return frames;
            }
        } else {
            self.idle_ticks = 0;
        }
        if sample.needs_preload && !self.preload_announced {
            frames.push(Frame::event(ws_events::needs_preload(
                sample.remaining_secs,
            )));
        }
        self.preload_announced = sample.needs_preload;
        if self.spectrum {
            if let Some(spectrum) = sample.spectrum {
                let bins = spectrum.data.as_slice();
                if bins != self.last_spectrum.as_slice() || sample.playing {
                    self.last_spectrum.clear();
                    self.last_spectrum.extend_from_slice(bins);
                    frames.push(Frame {
                        payload: ws_events::spectrum_data(bins),
                        delivery: Some(Delivery::Spectrum),
                    });
                }
            }
        }
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use sumi_application::player::SpectrumFrame;

    fn sample(playing: bool) -> Telemetry {
        Telemetry {
            playing,
            loading: false,
            load_progress: 0,
            needs_preload: true,
            remaining_secs: 2.,
            spectrum: Some(Arc::new(SpectrumFrame {
                sample_rate: 48_000,
                data: vec![0.25; 256],
            })),
        }
    }

    #[test]
    fn preload_reset_and_spectrum_subscription_have_independent_state() {
        let mut projection = Projection::default();
        let frames = projection.project(sample(true));
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].payload["type"], "needs_preload");
        assert!(projection.project(sample(true)).is_empty());
        projection.preload_announced = false;
        assert_eq!(projection.project(sample(true)).len(), 1);
        projection.spectrum = true;
        let frames = projection.project(sample(false));
        assert_eq!(frames.len(), 1);
        assert!(matches!(frames[0].delivery, Some(Delivery::Spectrum)));
        assert_eq!(frames[0].payload["data"].as_array().unwrap().len(), 64);
        assert!(projection.project(sample(false)).is_empty());
        assert_eq!(projection.project(sample(true)).len(), 1);
    }

    #[test]
    fn idle_throttling_releases_when_playback_or_loading_resumes() {
        let mut projection = Projection::default();
        for _ in 0..=WS_IDLE_AFTER_TICKS {
            projection.project(sample(false));
        }
        assert!(projection.idle_ticks > WS_IDLE_AFTER_TICKS);
        let mut loading = sample(false);
        loading.loading = true;
        loading.load_progress = 42;
        let frames = projection.project(loading);
        assert_eq!(projection.idle_ticks, 0);
        assert_eq!(frames[0].payload["type"], "loading_progress");
        assert_eq!(frames[0].payload["progress"], 42);
    }
}
