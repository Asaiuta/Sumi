//! Live telemetry handles neither expose nor retain player ownership.
use super::PlaybackService;
use crate::{
    application::AppError,
    player::{PlayerState, SharedState, SpectrumFrame},
};
use std::sync::{Arc, Weak, atomic::Ordering};

pub struct PlaybackMonitor(Weak<SharedState>);

pub struct Telemetry {
    pub playing: bool,
    pub loading: bool,
    pub load_progress: u64,
    pub needs_preload: bool,
    pub remaining_secs: f64,
    pub spectrum: Option<Arc<SpectrumFrame>>,
}

impl PlaybackService {
    pub fn monitor(&self) -> Result<PlaybackMonitor, AppError> {
        let state = self.0.state()?;
        Ok(PlaybackMonitor(Arc::downgrade(&state.player_shared)))
    }
}

impl PlaybackMonitor {
    pub fn read(&self, spectrum: bool) -> Result<Telemetry, AppError> {
        let shared = self.0.upgrade().ok_or(AppError::Closing)?;
        if spectrum {
            shared.request_spectrum();
        }
        let position = shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Relaxed);
        let total = shared.total_frames.load(Ordering::Relaxed);
        let rate = shared.sample_rate.load(Ordering::Relaxed).max(1);
        Ok(Telemetry {
            playing: shared.state.load() == PlayerState::Playing,
            loading: shared.loading.is_loading.load(Ordering::Acquire),
            load_progress: shared.loading.load_progress.load(Ordering::Relaxed),
            needs_preload: shared.preload.needs_preload.load(Ordering::Acquire),
            remaining_secs: total.saturating_sub(position) as f64 / rate as f64,
            spectrum: spectrum.then(|| shared.streaming.spectrum.frame.load_full()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectrum_reads_keep_each_frames_bins_and_sample_rate_together() {
        let shared = Arc::new(SharedState::new());
        let monitor = PlaybackMonitor(Arc::downgrade(&shared));
        assert!(monitor.read(false).unwrap().spectrum.is_none());
        assert!(!shared.streaming.spectrum.wanted());
        let first = Arc::new(SpectrumFrame {
            sample_rate: 48_000,
            left: [0.25; crate::player::SPECTRUM_BINS],
            right: [0.75; crate::player::SPECTRUM_BINS],
        });
        shared.streaming.spectrum.frame.store(first.clone());
        let read = monitor.read(true).unwrap().spectrum.unwrap();
        assert!(Arc::ptr_eq(&first, &read));
        assert!(shared.streaming.spectrum.wanted());
        shared.sample_rate.store(96_000, Ordering::Relaxed);
        let next = Arc::new(SpectrumFrame {
            sample_rate: 192_000,
            left: [0.5; crate::player::SPECTRUM_BINS],
            right: [1.0; crate::player::SPECTRUM_BINS],
        });
        shared.streaming.spectrum.frame.store(next.clone());
        let latest = monitor.read(true).unwrap().spectrum.unwrap();
        assert!(Arc::ptr_eq(&next, &latest));
        assert_eq!(latest.sample_rate, 192_000);
        assert_eq!(latest.left, next.left);
        assert_eq!(latest.right, next.right);
        assert_eq!(read.sample_rate, 48_000);
        assert_eq!(read.left, [0.25; crate::player::SPECTRUM_BINS]);
        assert_eq!(read.right, [0.75; crate::player::SPECTRUM_BINS]);
    }

    #[test]
    fn monitor_creation_does_not_wait_for_player_control_lock() {
        let root = std::env::temp_dir().join(format!(
            "sumi-monitor-lock-boundary-{}",
            rand::random::<u64>()
        ));
        let state = crate::application::test_support::test_app_state_for_analysis(&root, 1, 1);
        let services = crate::application::AppServices::from_state(&state);
        let player = state.player.lock();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = services
                .playback()
                .monitor()
                .and_then(|monitor| monitor.read(false).map(|telemetry| !telemetry.playing));
            result_tx.send(result).unwrap();
        });

        started_rx.recv().unwrap();
        let result = result_rx.recv_timeout(std::time::Duration::from_secs(1));
        drop(player);
        worker.join().unwrap();
        assert!(matches!(result, Ok(Ok(true))));
    }
}
