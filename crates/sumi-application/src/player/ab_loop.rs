//! Control-side AB state and bounded PCM retention admission.

use std::sync::{Arc, atomic::Ordering};

use serde::Serialize;

use super::streaming::pcm_window::{PcmWindow, PcmWindowParts, geometry::PcmWindowGeometry};
use super::streaming::rt_view::{StreamingDecodeState, StreamingRtView};
use super::{AudioCommand, AudioPlayer, SharedState};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AbLoopMode {
    #[default]
    Inactive,
    Preparing,
    Resident,
    SourceSeek,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AbLoopSnapshot {
    /// Control-side track token, including gapless identity changes.
    pub generation: u64,
    pub entry_id: Option<i64>,
    pub a: Option<f64>,
    pub b: Option<f64>,
    pub enabled: bool,
    pub mode: AbLoopMode,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AbLoopAction {
    CaptureA,
    CaptureB,
    SetA(f64),
    SetB(f64),
    SetEnabled(bool),
    ClearA,
    ClearB,
    Clear,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum AbLoopError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Failed(String),
}

#[derive(Default)]
pub(super) struct AbLoopState {
    snapshot: AbLoopSnapshot,
    load_generation: u64,
    rt: Option<Arc<StreamingRtView>>,
    baseline: Option<PcmWindowGeometry>,
    requested_geometry: Option<PcmWindowGeometry>,
    prepare_after_epoch: u64,
    pending_cleanup: Option<RetentionCleanup>,
}

struct RetentionCleanup {
    load_generation: u64,
    rt: Arc<StreamingRtView>,
    baseline: PcmWindowGeometry,
    target: u64,
}

impl AbLoopState {
    fn sync_identity(&mut self, shared: &SharedState) {
        let load_generation = shared.loading.load_generation.load(Ordering::Acquire);
        let rt = shared.streaming.windowed_session_rt.load_full();
        let entry_id = shared.current_queue_entry_id();
        let same_rt = match (&self.rt, &rt) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        let identity_changed = load_generation != self.load_generation
            || entry_id != self.snapshot.entry_id
            || !same_rt;
        if identity_changed {
            if load_generation == self.load_generation
                && entry_id != self.snapshot.entry_id
                && same_rt
                && (self.snapshot.enabled || self.requested_geometry.is_some())
                && let Some(rt) = rt.as_ref()
            {
                let baseline = self.baseline.or_else(|| {
                    rt.load_window_after_generation_change()
                        .map(|window| window.geometry())
                });
                if let Some(baseline) = baseline {
                    self.pending_cleanup = Some(RetentionCleanup {
                        load_generation,
                        rt: Arc::clone(rt),
                        baseline,
                        target: (shared.current_time_secs()
                            * shared.sample_rate.load(Ordering::Acquire) as f64)
                            as u64,
                    });
                }
            }
            self.snapshot = AbLoopSnapshot {
                generation: self.snapshot.generation.wrapping_add(1),
                entry_id,
                ..AbLoopSnapshot::default()
            };
            self.load_generation = load_generation;
            self.rt = rt;
            self.baseline = None;
            self.requested_geometry = None;
        }
    }

    fn snapshot(&self, shared: &SharedState) -> AbLoopSnapshot {
        let mut snapshot = self.snapshot.clone();
        if snapshot.enabled
            && self
                .rt
                .as_ref()
                .is_some_and(|rt| rt.producer().decode_state == StreamingDecodeState::Failed)
        {
            snapshot.error = Some("AB loop source decoding failed".into());
        }
        if !snapshot.enabled || snapshot.mode == AbLoopMode::SourceSeek {
            return snapshot;
        }
        let Some(rt) = self.rt.as_ref() else {
            snapshot.mode = AbLoopMode::Resident;
            return snapshot;
        };
        let rate = shared.sample_rate.load(Ordering::Acquire) as f64;
        let a = (snapshot.a.unwrap_or(0.0) * rate) as u64;
        let b = (snapshot.b.unwrap_or(0.0) * rate).ceil() as u64;
        let producer = rt.producer();
        let geometry_ready = rt
            .load_window_after_generation_change()
            .is_some_and(|window| Some(window.geometry()) == self.requested_geometry);
        let identity = rt.identity();
        snapshot.mode = if identity.active
            && identity.epoch > self.prepare_after_epoch
            && rt.retention_floor() == Some(a)
            && geometry_ready
            && producer.retained_start_frame <= a
            && producer.produced_end_frame >= b
            && producer.produced_end_frame > a
        {
            AbLoopMode::Resident
        } else {
            AbLoopMode::Preparing
        };
        snapshot
    }
}

/// Prepared off-RT; consumed only by the audio command owner of this session.
#[doc(hidden)]
pub struct AbLoopRegionCommand {
    pub(crate) load_generation: u64,
    pub(crate) rt: Arc<StreamingRtView>,
    pub(crate) floor: Option<u64>,
    pub(crate) target: u64,
    pub(crate) replacement: Option<PcmWindowParts>,
}

impl std::fmt::Debug for AbLoopRegionCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AbLoopRegionCommand")
            .field("load_generation", &self.load_generation)
            .field("floor", &self.floor)
            .field("target", &self.target)
            .field("resizing", &self.replacement.is_some())
            .finish()
    }
}

/// The configured limit bounds a single window's PCM payload. During handoff
/// old and new windows coexist until the existing callback retirement drains.
fn region_geometry(
    baseline: PcmWindowGeometry,
    sample_rate: u64,
    a: f64,
    b: f64,
    limit_bytes: usize,
) -> Option<PcmWindowGeometry> {
    let max_slots = limit_bytes / baseline.slot_payload_bytes();
    if max_slots == 0 {
        return None;
    }
    // Retain the region, the ordinary ahead horizon, a slot for alignment and
    // one second of control-lane / callback overshoot beyond B.
    let region_frames = ((b - a) * sample_rate as f64).ceil() as u64;
    let frames = region_frames
        .checked_add((baseline.capacity_frames() / 2) as u64)?
        .checked_add(sample_rate)?
        .checked_add(baseline.slot_frames() as u64)?;
    let slots = usize::try_from(frames.div_ceil(baseline.slot_frames() as u64)).ok()?;
    if slots > max_slots {
        return None;
    }
    PcmWindowGeometry::for_slot_count(
        baseline.channels(),
        slots.max(baseline.slot_count().min(max_slots)),
    )
    .ok()
}

impl AudioPlayer {
    pub fn ab_loop_snapshot(&self) -> AbLoopSnapshot {
        let mut state = self.ab_loop.lock();
        state.sync_identity(&self.shared_state);
        self.flush_ab_loop_cleanup(&mut state);
        state.snapshot(&self.shared_state)
    }

    fn flush_ab_loop_cleanup(&self, state: &mut AbLoopState) {
        let Some(cleanup) = state.pending_cleanup.take() else {
            return;
        };
        let limit_bytes = usize::try_from(self.config.streaming_pcm_window_limit_mib)
            .ok()
            .and_then(|mib| mib.checked_mul(1024 * 1024))
            .unwrap_or(0);
        let Some(baseline) =
            PcmWindowGeometry::for_capacity_bytes(cleanup.baseline.channels(), limit_bytes)
                .ok()
                .and_then(|limit| {
                    PcmWindowGeometry::for_slot_count(
                        cleanup.baseline.channels(),
                        cleanup.baseline.slot_count().min(limit.slot_count()),
                    )
                    .ok()
                })
        else {
            state.pending_cleanup = Some(cleanup);
            state.snapshot.error = Some("Release AB retention: invalid PCM limit".into());
            return;
        };
        let replacement = match PcmWindow::create(
            baseline,
            0,
            0,
            super::streaming::memory::DecodedMemoryOwner::ActiveWindow,
        ) {
            Ok(parts) => Some(parts),
            Err(error) => {
                state.pending_cleanup = Some(cleanup);
                state.snapshot.error = Some(format!("Release AB retention: {error}"));
                return;
            }
        };
        let command = AbLoopRegionCommand {
            load_generation: cleanup.load_generation,
            rt: Arc::clone(&cleanup.rt),
            floor: None,
            target: cleanup.target,
            replacement,
        };
        if let Err(error) = self
            .cmd_tx
            .send(AudioCommand::SetAbLoopRegion(Box::new(command)))
        {
            state.pending_cleanup = Some(RetentionCleanup {
                load_generation: cleanup.load_generation,
                rt: cleanup.rt,
                baseline: cleanup.baseline,
                target: cleanup.target,
            });
            state.snapshot.error = Some(format!("Release AB retention: {error}"));
        }
    }

    pub fn apply_ab_loop(
        &mut self,
        expected_generation: u64,
        action: AbLoopAction,
    ) -> Result<(), AbLoopError> {
        let shared = Arc::clone(&self.shared_state);
        let _publication = shared.loading.load_publication.lock();
        let mut state = self.ab_loop.lock();
        state.sync_identity(&shared);
        self.flush_ab_loop_cleanup(&mut state);
        if state.pending_cleanup.is_some() {
            return Err(AbLoopError::Failed(
                state
                    .snapshot
                    .error
                    .clone()
                    .unwrap_or_else(|| "AB retention cleanup pending".into()),
            ));
        }
        if state.snapshot.generation != expected_generation || shared.preload_swap_claimed() {
            return Err(AbLoopError::Conflict("AB loop track changed".into()));
        }
        let previous = state.snapshot.clone();
        let mut next = previous.clone();
        next.error = None;
        match action {
            AbLoopAction::CaptureA => next.a = Some(shared.current_time_secs()),
            AbLoopAction::CaptureB => next.b = Some(shared.current_time_secs()),
            AbLoopAction::SetA(value) => next.a = Some(value),
            AbLoopAction::SetB(value) => next.b = Some(value),
            AbLoopAction::SetEnabled(enabled) => next.enabled = enabled,
            AbLoopAction::ClearA => {
                next.a = None;
                next.enabled = false;
            }
            AbLoopAction::ClearB => {
                next.b = None;
                next.enabled = false;
            }
            AbLoopAction::Clear => {
                next.a = None;
                next.b = None;
                next.enabled = false;
            }
        }
        validate_region(&next, shared.duration_secs())?;
        if next.enabled {
            self.cancel_preload();
            // A callback that won the claim owns the pending identity even
            // before it publishes the swap flag. Do not mutate its successor.
            if shared.preload_swap_claimed() {
                return Err(AbLoopError::Conflict(
                    "Gapless track transition already claimed".into(),
                ));
            }
            state.sync_identity(&shared);
            if state.snapshot.generation != expected_generation {
                return Err(AbLoopError::Conflict("AB loop track changed".into()));
            }
        }
        let changed_region =
            previous.enabled != next.enabled || previous.a != next.a || previous.b != next.b;
        if changed_region && (previous.enabled || next.enabled) {
            let region = next
                .enabled
                .then(|| (next.a.unwrap_or(0.0), next.b.unwrap_or(0.0)));
            next.mode = self.set_ab_loop_region(&mut state, region)?;
        } else if !next.enabled {
            next.mode = AbLoopMode::Inactive;
        }
        state.snapshot = next;
        Ok(())
    }

    fn set_ab_loop_region(
        &self,
        state: &mut AbLoopState,
        region: Option<(f64, f64)>,
    ) -> Result<AbLoopMode, AbLoopError> {
        let Some(rt) = state.rt.as_ref() else {
            return Ok(if region.is_some() {
                AbLoopMode::Resident
            } else {
                AbLoopMode::Inactive
            });
        };
        let window = rt
            .load_window_after_generation_change()
            .ok_or_else(|| AbLoopError::Failed("AB loop has no active PCM window".into()))?;
        let baseline = *state.baseline.get_or_insert(window.geometry());
        let rate = self.shared_state.sample_rate.load(Ordering::Acquire);
        let limit = usize::try_from(self.config.streaming_pcm_window_limit_mib)
            .ok()
            .and_then(|mib| mib.checked_mul(1024 * 1024))
            .ok_or_else(|| AbLoopError::Failed("AB PCM window limit overflow".into()))?;
        let limit_geometry = PcmWindowGeometry::for_capacity_bytes(baseline.channels(), limit)
            .map_err(|error| AbLoopError::Failed(format!("AB PCM limit geometry: {error}")))?;
        let baseline = PcmWindowGeometry::for_slot_count(
            baseline.channels(),
            baseline.slot_count().min(limit_geometry.slot_count()),
        )
        .map_err(|error| AbLoopError::Failed(format!("AB baseline geometry: {error}")))?;
        let geometry = region.and_then(|(a, b)| region_geometry(baseline, rate, a, b, limit));
        let mode = match (region, geometry) {
            (None, _) => AbLoopMode::Inactive,
            (Some(_), None) => AbLoopMode::SourceSeek,
            (Some(_), Some(_)) => AbLoopMode::Preparing,
        };
        let desired = geometry.unwrap_or(baseline);
        let previous = state.requested_geometry.unwrap_or(window.geometry());
        let replacement = if previous != desired {
            Some(
                PcmWindow::create(
                    desired,
                    0,
                    0,
                    super::streaming::memory::DecodedMemoryOwner::ActiveWindow,
                )
                .map_err(|error| AbLoopError::Failed(format!("Prepare AB PCM window: {error}")))?,
            )
        } else {
            None
        };
        let floor = geometry.and(region).map(|(a, _)| (a * rate as f64) as u64);
        let target =
            floor.unwrap_or_else(|| (self.shared_state.current_time_secs() * rate as f64) as u64);
        let prepare_after_epoch = rt.identity().epoch;
        self.cmd_tx
            .send(AudioCommand::SetAbLoopRegion(Box::new(
                AbLoopRegionCommand {
                    load_generation: state.load_generation,
                    rt: Arc::clone(rt),
                    floor,
                    target,
                    replacement,
                },
            )))
            .map_err(|error| AbLoopError::Failed(format!("Send AB retention command: {error}")))?;
        state.requested_geometry = Some(desired);
        state.prepare_after_epoch = prepare_after_epoch;
        Ok(mode)
    }

    pub(crate) fn fail_ab_loop(&mut self, message: String) {
        let snapshot = self.ab_loop_snapshot();
        let result = self.apply_ab_loop(snapshot.generation, AbLoopAction::SetEnabled(false));
        let mut state = self.ab_loop.lock();
        state.sync_identity(&self.shared_state);
        if state.snapshot.generation == snapshot.generation {
            state.snapshot.enabled = false;
            state.snapshot.mode = AbLoopMode::Inactive;
            state.snapshot.error = Some(match result {
                Ok(()) => message,
                Err(error) => format!("{message}; release retention: {error}"),
            });
        }
    }

    pub(super) fn clear_ab_loop_for_load(&self) {
        let mut state = self.ab_loop.lock();
        state.snapshot.a = None;
        state.snapshot.b = None;
        state.snapshot.enabled = false;
        state.snapshot.mode = AbLoopMode::Inactive;
        state.snapshot.error = None;
        state.baseline = None;
        state.requested_geometry = None;
        state.pending_cleanup = None;
        state.rt = None;
    }
}

fn validate_region(snapshot: &AbLoopSnapshot, duration: f64) -> Result<(), AbLoopError> {
    if snapshot.a.is_some() || snapshot.b.is_some() || snapshot.enabled {
        if !duration.is_finite() || duration <= 0.0 {
            return Err(AbLoopError::InvalidInput(
                "AB loop requires a known track duration".into(),
            ));
        }
        for value in [snapshot.a, snapshot.b].into_iter().flatten() {
            if !value.is_finite() || value < 0.0 || value > duration {
                return Err(AbLoopError::InvalidInput(
                    "AB point must be finite and within the track".into(),
                ));
            }
        }
    }
    if let (Some(a), Some(b)) = (snapshot.a, snapshot.b)
        && a >= b
    {
        return Err(AbLoopError::InvalidInput("AB loop requires A < B".into()));
    }
    if snapshot.enabled && (snapshot.a.is_none() || snapshot.b.is_none()) {
        return Err(AbLoopError::InvalidInput(
            "Set both A and B before enabling AB loop".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::streaming::rt_view::WindowIdentitySnapshot;
    use super::*;

    fn player() -> AudioPlayer {
        let player = AudioPlayer::new(crate::config::EngineSettings::default()).unwrap();
        player
            .shared_state
            .sample_rate
            .store(48_000, Ordering::Release);
        player
            .shared_state
            .total_frames
            .store(48_000 * 300, Ordering::Release);
        player
    }

    fn set_points(player: &mut AudioPlayer) -> u64 {
        let generation = player.ab_loop_snapshot().generation;
        player
            .apply_ab_loop(generation, AbLoopAction::SetA(10.0))
            .unwrap();
        player
            .apply_ab_loop(generation, AbLoopAction::SetB(40.0))
            .unwrap();
        generation
    }

    #[test]
    fn ab_geometry_grows_with_region_and_never_exceeds_payload_limit() {
        let baseline = PcmWindowGeometry::for_slot_count(2, 64).unwrap();
        let limit = 128 * 1024 * 1024;
        let geometries = [5.0, 30.0, 180.0].map(|seconds| {
            let geometry = region_geometry(baseline, 44_100, 10.0, 10.0 + seconds, limit).unwrap();
            assert!(geometry.payload_bytes() <= limit);
            assert!(geometry.capacity_frames() as f64 > seconds * 44_100.0);
            geometry
        });
        assert!(geometries[0].payload_bytes() < geometries[1].payload_bytes());
        assert!(geometries[1].payload_bytes() < geometries[2].payload_bytes());
        assert!(region_geometry(baseline, 44_100, 0.0, 1_000.0, limit).is_none());
        let multichannel = PcmWindowGeometry::for_slot_count(8, 256).unwrap();
        assert!(region_geometry(multichannel, 192_000, 0.0, 180.0, limit).is_none());

        let mono = PcmWindowGeometry::for_slot_count(1, 64).unwrap();
        let region = region_geometry(mono, 48_000, 0.0, 180.0, limit).unwrap();
        assert!(region.payload_bytes() < 70 * 1024 * 1024);
        assert!(!region.slot_count().is_power_of_two());
    }

    #[test]
    fn ab_snapshot_requires_new_epoch_and_complete_region_before_resident() {
        use super::super::streaming::rt_view::ProducerSnapshot;
        let mut player = player();
        let rt = Arc::new(StreamingRtView::new());
        let parts = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(2, 64).unwrap(),
            1,
            0,
            super::super::streaming::memory::DecodedMemoryOwner::ActiveWindow,
        )
        .unwrap();
        rt.install_window(Some(parts.window));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 0,
            epoch: 1,
            active: true,
        });
        player
            .shared_state
            .publish_windowed_session_rt(Some(Arc::clone(&rt)));
        let generation = player.ab_loop_snapshot().generation;
        player
            .apply_ab_loop(generation, AbLoopAction::SetA(0.1))
            .unwrap();
        player
            .apply_ab_loop(generation, AbLoopAction::SetB(0.2))
            .unwrap();
        player
            .apply_ab_loop(generation, AbLoopAction::SetEnabled(true))
            .unwrap();
        rt.set_retention_floor(Some(4_800));
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 4_800,
            produced_end_frame: 9_600,
            decode_state: StreamingDecodeState::Ready,
        });
        assert_eq!(player.ab_loop_snapshot().mode, AbLoopMode::Preparing);
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 0,
            epoch: 2,
            active: true,
        });
        assert_eq!(player.ab_loop_snapshot().mode, AbLoopMode::Resident);
        assert_eq!(player.ab_loop_snapshot().generation, generation);
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 4_800,
            produced_end_frame: 8_000,
            decode_state: StreamingDecodeState::Ready,
        });
        assert_eq!(player.ab_loop_snapshot().mode, AbLoopMode::Preparing);
    }

    #[test]
    fn ab_region_above_pcm_limit_explicitly_reports_source_seek() {
        let mut player = player();
        player.config.streaming_pcm_window_limit_mib = 1;
        let rt = Arc::new(StreamingRtView::new());
        let parts = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(2, 4).unwrap(),
            1,
            0,
            super::super::streaming::memory::DecodedMemoryOwner::ActiveWindow,
        )
        .unwrap();
        rt.install_window(Some(parts.window));
        player.shared_state.publish_windowed_session_rt(Some(rt));
        let generation = set_points(&mut player);
        player
            .apply_ab_loop(generation, AbLoopAction::SetEnabled(true))
            .unwrap();
        assert_eq!(player.ab_loop_snapshot().mode, AbLoopMode::SourceSeek);
        assert!(!player.can_preload_next_track());
    }

    #[test]
    fn ab_source_seek_failure_is_visible_even_after_output_stops() {
        use super::super::streaming::rt_view::ProducerSnapshot;
        let mut player = player();
        let rt = Arc::new(StreamingRtView::new());
        let parts = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(2, 4).unwrap(),
            1,
            0,
            super::super::streaming::memory::DecodedMemoryOwner::ActiveWindow,
        )
        .unwrap();
        rt.install_window(Some(parts.window));
        player
            .shared_state
            .publish_windowed_session_rt(Some(Arc::clone(&rt)));
        let generation = set_points(&mut player);
        player.config.streaming_pcm_window_limit_mib = 1;
        player
            .apply_ab_loop(generation, AbLoopAction::SetEnabled(true))
            .unwrap();
        assert_eq!(player.ab_loop_snapshot().mode, AbLoopMode::SourceSeek);
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: 0,
            decode_state: StreamingDecodeState::Failed,
        });
        player
            .shared_state
            .state
            .store(super::super::PlayerState::Stopped);
        let failed = player.ab_loop_snapshot();
        assert_eq!(failed.mode, AbLoopMode::SourceSeek);
        assert_eq!(
            failed.error.as_deref(),
            Some("AB loop source decoding failed")
        );
    }

    #[test]
    fn ab_lowered_limit_caps_fallback_and_restored_baseline() {
        let mut player = player();
        let rt = Arc::new(StreamingRtView::new());
        let original = PcmWindowGeometry::for_slot_count(2, 64).unwrap();
        let parts = PcmWindow::create(
            original,
            1,
            0,
            super::super::streaming::memory::DecodedMemoryOwner::ActiveWindow,
        )
        .unwrap();
        rt.install_window(Some(parts.window));
        player.shared_state.publish_windowed_session_rt(Some(rt));
        let generation = set_points(&mut player);
        player.config.streaming_pcm_window_limit_mib = 1;
        player
            .apply_ab_loop(generation, AbLoopAction::SetEnabled(true))
            .unwrap();
        assert_eq!(player.ab_loop_snapshot().mode, AbLoopMode::SourceSeek);
        assert_eq!(player.ab_loop.lock().baseline, Some(original));
        assert!(
            player
                .ab_loop
                .lock()
                .requested_geometry
                .unwrap()
                .payload_bytes()
                <= 1024 * 1024
        );
        player
            .apply_ab_loop(generation, AbLoopAction::SetEnabled(false))
            .unwrap();
        assert!(
            player
                .ab_loop
                .lock()
                .requested_geometry
                .unwrap()
                .payload_bytes()
                <= 1024 * 1024
        );
    }

    #[test]
    fn ab_invalid_edits_leave_the_previous_points_unchanged() {
        let mut player = player();
        let generation = set_points(&mut player);
        let original = player.ab_loop_snapshot();
        for action in [
            AbLoopAction::SetA(f64::NAN),
            AbLoopAction::SetB(f64::INFINITY),
            AbLoopAction::SetA(-1.0),
            AbLoopAction::SetB(301.0),
            AbLoopAction::SetA(40.0),
            AbLoopAction::SetB(9.0),
        ] {
            assert!(matches!(
                player.apply_ab_loop(generation, action),
                Err(AbLoopError::InvalidInput(_))
            ));
            assert_eq!(player.ab_loop_snapshot(), original);
        }
    }

    #[test]
    fn ab_enable_cancels_staged_preload_and_disable_retains_points() {
        let mut player = player();
        let generation = set_points(&mut player);
        player
            .shared_state
            .begin_preload("next.wav".into(), Some(12))
            .unwrap();
        let preload_generation = player.shared_state.preload_generation();
        assert!(
            player
                .shared_state
                .publish_pending_preload_owner(preload_generation)
        );
        player
            .apply_ab_loop(generation, AbLoopAction::SetEnabled(true))
            .unwrap();
        assert!(!player.can_preload_next_track());
        assert!(player.shared_state.preload_cancelled(generation));
        assert!(
            player
                .shared_state
                .preload
                .pending_file_path
                .read()
                .is_none()
        );
        assert_eq!(player.ab_loop_snapshot().mode, AbLoopMode::Resident);
        player
            .apply_ab_loop(generation, AbLoopAction::SetEnabled(false))
            .unwrap();
        assert!(player.can_preload_next_track());
        assert_eq!(player.ab_loop_snapshot().a, Some(10.0));
        assert_eq!(player.ab_loop_snapshot().b, Some(40.0));
    }

    #[test]
    fn ab_enable_losing_preload_claim_does_not_touch_promoted_identity() {
        let mut player = player();
        let generation = set_points(&mut player);
        let preload_generation = player
            .shared_state
            .begin_preload("promoted.wav".into(), Some(13))
            .unwrap();
        assert!(
            player
                .shared_state
                .publish_pending_preload_owner(preload_generation)
        );
        assert_eq!(
            player
                .shared_state
                .claim_preload_for_activation(preload_generation),
            Some(false)
        );
        assert!(matches!(
            player.apply_ab_loop(generation, AbLoopAction::SetEnabled(true)),
            Err(AbLoopError::Conflict(_))
        ));
        assert!(!player.ab_loop_snapshot().enabled);
        assert_eq!(player.shared_state.pending_queue_entry_id(), Some(13));
        assert_eq!(
            player
                .shared_state
                .preload
                .pending_file_path
                .read()
                .as_deref(),
            Some("promoted.wav")
        );
    }

    #[test]
    fn ab_gapless_identity_changes_token_without_reusing_load_generation() {
        let mut player = player();
        let generation = set_points(&mut player);
        let load_generation = player
            .shared_state
            .loading
            .load_generation
            .load(Ordering::Acquire);
        player
            .shared_state
            .publish_windowed_session_rt(Some(Arc::new(StreamingRtView::new())));
        let next = player.ab_loop_snapshot();
        assert_ne!(next.generation, generation);
        assert_eq!(
            player
                .shared_state
                .loading
                .load_generation
                .load(Ordering::Acquire),
            load_generation
        );
        assert_eq!(next.a, None);
        assert!(matches!(
            player.apply_ab_loop(generation, AbLoopAction::SetB(20.0)),
            Err(AbLoopError::Conflict(_))
        ));
    }

    #[test]
    fn ab_entry_change_releases_same_session_before_new_region() {
        let mut player = player();
        let (tx, rx) = crossbeam::channel::unbounded();
        let original_sender = std::mem::replace(&mut player.cmd_tx, tx);
        let rt = Arc::new(StreamingRtView::new());
        let baseline = PcmWindowGeometry::for_slot_count(2, 64).unwrap();
        let parts = PcmWindow::create(
            baseline,
            1,
            0,
            super::super::streaming::memory::DecodedMemoryOwner::ActiveWindow,
        )
        .unwrap();
        rt.install_window(Some(parts.window));
        player
            .shared_state
            .publish_windowed_session_rt(Some(Arc::clone(&rt)));
        let generation = set_points(&mut player);
        player
            .apply_ab_loop(generation, AbLoopAction::SetEnabled(true))
            .unwrap();
        let _: Vec<_> = rx.try_iter().collect();
        player.shared_state.set_current_queue_entry_id(Some(7));
        let snapshot = player.ab_loop_snapshot();
        assert_ne!(snapshot.generation, generation);
        assert!(!snapshot.enabled);
        assert_eq!(snapshot.a, None);
        let AudioCommand::SetAbLoopRegion(cleanup) = rx.try_recv().unwrap() else {
            panic!("cleanup command");
        };
        assert!(Arc::ptr_eq(&cleanup.rt, &rt));
        assert_eq!(cleanup.floor, None);
        assert_eq!(cleanup.replacement.unwrap().window.geometry(), baseline);
        assert!(rx.try_recv().is_err());
        let generation = set_points(&mut player);
        player
            .apply_ab_loop(generation, AbLoopAction::SetEnabled(true))
            .unwrap();
        let next = rx
            .try_iter()
            .find_map(|command| match command {
                AudioCommand::SetAbLoopRegion(command) => Some(command),
                _ => None,
            })
            .unwrap();
        assert_eq!(next.floor, Some(480_000));
        player.cmd_tx = original_sender;
    }

    #[test]
    fn ab_failed_entry_cleanup_remains_retryable_and_blocks_new_enable() {
        let mut player = player();
        let rt = Arc::new(StreamingRtView::new());
        let parts = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(2, 64).unwrap(),
            1,
            0,
            super::super::streaming::memory::DecodedMemoryOwner::ActiveWindow,
        )
        .unwrap();
        rt.install_window(Some(parts.window));
        player.shared_state.publish_windowed_session_rt(Some(rt));
        let generation = set_points(&mut player);
        player
            .apply_ab_loop(generation, AbLoopAction::SetEnabled(true))
            .unwrap();
        let (tx, rx) = crossbeam::channel::unbounded();
        drop(rx);
        let original_sender = std::mem::replace(&mut player.cmd_tx, tx);
        player.shared_state.set_current_queue_entry_id(Some(8));
        let snapshot = player.ab_loop_snapshot();
        assert!(!snapshot.enabled);
        assert!(snapshot.error.unwrap().contains("Release AB retention"));
        assert!(player.ab_loop.lock().pending_cleanup.is_some());
        assert!(matches!(
            player.apply_ab_loop(snapshot.generation, AbLoopAction::SetA(1.0)),
            Err(AbLoopError::Failed(_))
        ));
        player.cmd_tx = original_sender;
        let _ = player.ab_loop_snapshot();
        assert!(player.ab_loop.lock().pending_cleanup.is_none());
    }

    #[test]
    fn ab_resize_epoch_keeps_track_token_and_points() {
        let mut player = player();
        let rt = Arc::new(StreamingRtView::new());
        player
            .shared_state
            .publish_windowed_session_rt(Some(Arc::clone(&rt)));
        let generation = set_points(&mut player);
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 9,
            active: true,
        });
        assert_eq!(player.ab_loop_snapshot().generation, generation);
        assert_eq!(player.ab_loop_snapshot().a, Some(10.0));
    }

    #[test]
    fn ab_failure_disables_loop_and_stop_clears_points() {
        let mut player = player();
        let generation = set_points(&mut player);
        player
            .apply_ab_loop(generation, AbLoopAction::SetEnabled(true))
            .unwrap();
        player.fail_ab_loop("seek timed out".into());
        let failed = player.ab_loop_snapshot();
        assert!(!failed.enabled);
        assert_eq!(failed.a, Some(10.0));
        assert_eq!(failed.error.as_deref(), Some("seek timed out"));
        player.stop();
        let stopped = player.ab_loop_snapshot();
        assert!(!stopped.enabled);
        assert_eq!(stopped.a, None);
        assert_eq!(stopped.error, None);
    }

    #[test]
    fn ab_new_load_clears_points_at_admission() {
        let mut player = player();
        let generation = set_points(&mut player);
        player
            .apply_ab_loop(generation, AbLoopAction::SetEnabled(true))
            .unwrap();
        player.load("ab-loop-nonexistent-test-fixture.wav").unwrap();
        let snapshot = player.ab_loop_snapshot();
        assert_ne!(snapshot.generation, generation);
        assert!(!snapshot.enabled);
        assert_eq!(snapshot.a, None);
        assert_eq!(snapshot.b, None);
    }
}
