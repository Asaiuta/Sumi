//! Seek publication and the callback side of the preload claim protocol.
use super::source::SourceState;
use crate::player::state::{PreloadClaimPhase, RetiredAudioResource, SharedState};
use crate::player::streaming::rt_view::StreamingRtView;
use std::sync::{atomic::Ordering, Arc};
/// Consume the lock-free seek-request slot at the top of a callback.
///
/// Requesters ([`SharedState::request_seek_to_frame`]) publish a paired target
/// and request generation through `PlaybackClock`. The callback consumes a
/// stable snapshot with bounded retries and writes `position_frames`; control
/// requests never write that callback-owned position. Gapless epoch changes
/// are distinct from request generations and cannot consume a pending seek.
///
/// Setting `dsp_reset_pending` makes the DSP/resampler state reset part of
/// seek consumption itself: the stage reset runs
/// right after this in the same invocation and resets the chain, noise
/// shaper, and resampler, and clears the output owner's buffered samples, so no
/// pre-seek audio leaks across the discontinuity.
///
/// Returns the serial observed for this invocation; every later
/// `position_frames` publish in the same invocation must re-check it via
/// [`publish_callback_position`]. Atomics only: no lock, no allocation.
pub(super) fn consume_pending_seek_slot(shared: &SharedState) -> u64 {
    let (serial, consumed) = shared.playback_clock.consume_pending_seek();
    if consumed {
        shared
            .preload
            .dsp_reset_pending
            .store(true, Ordering::Release);
    }
    serial
}

/// Publish a callback-derived `position_frames` value unless a fresh seek
/// request landed after `observed_serial` was read at the top of this
/// invocation. On a serial mismatch the publish is refused: the
/// seek target must remain authoritative, and the callback picks the new
/// target up at its next invocation via [`consume_pending_seek_slot`]. A
/// second post-store check closes the tiny check/store window by immediately
/// restoring the seek target if the serial changed after the pre-store check.
///
/// Returns whether the position was published; callers must also skip their
/// render-clock span publication when this returns `false` so the
/// interpolated position display cannot run past a refused publish.
#[inline]
pub(super) fn publish_callback_position(
    shared: &SharedState,
    new_pos: u64,
    observed_serial: u64,
) -> bool {
    publish_callback_position_after_precheck(shared, new_pos, observed_serial, || {})
}

#[inline]
pub(super) fn publish_callback_position_after_precheck(
    shared: &SharedState,
    new_pos: u64,
    observed_serial: u64,
    after_precheck: impl FnOnce(),
) -> bool {
    if !shared
        .playback_clock
        .publish_callback_position_after_precheck(new_pos, observed_serial, after_precheck)
    {
        return false;
    }
    shared.mark_first_position_advanced_after_play();
    true
}
pub(super) fn request_gapless_preload_if_needed(
    shared: &SharedState,
    total: usize,
    current_pos: usize,
) {
    // Signal preload early enough for the next windowed session to decode a
    // renderable prefix before EOF. Five seconds also covers slower sources.
    let sr = shared.sample_rate.load(Ordering::Relaxed) as usize;
    let remaining_frames = total.saturating_sub(current_pos);
    if !shared
        .preload
        .queue_preload_disabled
        .load(Ordering::Relaxed)
        && remaining_frames > 0
        && remaining_frames < sr * 5
        && !shared
            .preload
            .streaming_pending_ready
            .load(Ordering::Acquire)
        && !shared.preload.needs_preload.load(Ordering::Acquire)
        && !shared.preload_failed_for_load(shared.loading.load_generation.load(Ordering::Acquire))
    {
        shared.preload.needs_preload.store(true, Ordering::Release);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GaplessTransition {
    Activated,
    Waiting,
    Unavailable,
    Obsolete,
}

#[derive(Default)]
pub(super) struct GaplessState {
    wait_frames: u64,
    pending_abandon_generation: u64,
}
impl GaplessState {
    #[cfg(test)]
    pub(super) fn pending_abandon_generation(&self) -> u64 {
        self.pending_abandon_generation
    }
    pub(super) fn reset_wait(&mut self) {
        self.wait_frames = 0;
    }
    pub(super) fn wait(&mut self, shared: &SharedState, frames: usize) -> bool {
        self.wait_frames = self.wait_frames.saturating_add(frames as u64);
        self.wait_frames < shared.sample_rate.load(Ordering::Relaxed).max(1) * 5
    }
    pub(super) fn abandon(&self, shared: &SharedState) {
        if self.pending_abandon_generation != 0 {
            shared
                .preload
                .streaming_pending_abandon_generation
                .fetch_max(self.pending_abandon_generation, Ordering::AcqRel);
        }
    }
    /// Activate the staged streaming session at EOF or on a manual next request.
    ///
    /// The callback reserves every retirement outcome before claiming either
    /// shared slot. If capacity is unavailable, the claim and both slots remain
    /// untouched so the next callback can retry.
    pub(super) fn activate(
        &mut self,
        shared: &SharedState,
        source: &mut SourceState,
        current: &Arc<StreamingRtView>,
        manual_token: Option<u64>,
    ) -> GaplessTransition {
        self.pending_abandon_generation = 0;
        let pending_guard = shared.preload.windowed_pending_rt.load();
        let Some(pending_arc) = pending_guard.as_ref() else {
            let in_flight_generation = shared
                .preload
                .preload_inflight_generation
                .load(Ordering::Acquire);
            return if shared.preload_in_progress() {
                self.pending_abandon_generation = in_flight_generation;
                GaplessTransition::Waiting
            } else {
                GaplessTransition::Unavailable
            };
        };
        if !shared
            .preload
            .streaming_pending_ready
            .load(Ordering::Acquire)
        {
            return GaplessTransition::Waiting;
        }
        let Some(identity) = pending_arc.pending_preload_identity() else {
            return GaplessTransition::Unavailable;
        };
        self.pending_abandon_generation = identity.preload_generation;
        if manual_token.is_some_and(|token| token != identity.preload_generation)
            || !shared.matches_pending_preload(identity)
        {
            return GaplessTransition::Unavailable;
        }
        use crate::player::streaming::rt_view::StreamingDecodeState;
        match pending_arc.producer().decode_state {
            StreamingDecodeState::Loading | StreamingDecodeState::Inactive => {
                return GaplessTransition::Waiting
            }
            StreamingDecodeState::Ready | StreamingDecodeState::EndOfStream => {}
            StreamingDecodeState::Failed => return GaplessTransition::Unavailable,
        }
        if !source.successor_ready(pending_arc) {
            return GaplessTransition::Waiting;
        }

        // Pending can be detached if the active compare-and-swap loses to an
        // owner publication. The active view and cached PCM reader retire only
        // on the successful path; reserve all three outcomes before claiming.
        let Some(pending_failure_credit) = shared.try_reserve_audio_resource() else {
            return GaplessTransition::Waiting;
        };
        let active_credit = if Arc::ptr_eq(current, pending_arc) {
            None
        } else {
            let Some(credit) = shared.try_reserve_audio_resource() else {
                return GaplessTransition::Waiting;
            };
            Some(credit)
        };
        let window_credit = if source.has_cached_window() {
            let Some(credit) = shared.try_reserve_audio_resource() else {
                return GaplessTransition::Waiting;
            };
            Some(credit)
        } else {
            None
        };

        let Some(manual_claim) = shared.claim_preload_for_activation(identity.preload_generation)
        else {
            return GaplessTransition::Unavailable;
        };
        if manual_token.is_some() && !manual_claim {
            shared.unclaim_preload(identity.preload_generation, false);
            return GaplessTransition::Waiting;
        }
        let pending = Arc::clone(pending_arc);
        // The audio thread's session teardown competes for this exact slot.
        let removed = shared
            .preload
            .windowed_pending_rt
            .compare_and_swap(&*pending_guard, None);
        let claimed = removed.as_ref().is_some_and(|rt| Arc::ptr_eq(rt, &pending));
        drop(removed);
        drop(pending_guard);
        if !claimed {
            shared.unclaim_preload(identity.preload_generation, manual_claim);
            // The winning owner-side detach carries its own retirement credit;
            // this local clone is only a temporary CAS witness.
            return GaplessTransition::Obsolete;
        }
        let next_frames = shared
            .preload
            .streaming_pending_total_frames
            .load(Ordering::Acquire);
        let next_channels = shared
            .preload
            .streaming_pending_channels
            .load(Ordering::Acquire);

        let expected = Some(Arc::clone(current));
        let displaced = shared
            .streaming
            .windowed_session_rt
            .compare_and_swap(&expected, Some(Arc::clone(&pending)));
        let activated = displaced
            .as_ref()
            .is_some_and(|rt| Arc::ptr_eq(rt, current));
        drop(displaced);
        if !activated {
            shared.unclaim_preload(identity.preload_generation, manual_claim);
            shared.retire_audio_resource(
                pending_failure_credit,
                RetiredAudioResource::StreamingRtView(pending),
            );
            return GaplessTransition::Obsolete;
        }
        drop(pending_failure_credit);
        if let Some(credit) = active_credit {
            shared.retire_audio_resource(
                credit,
                RetiredAudioResource::StreamingRtView(Arc::clone(current)),
            );
        }
        // The control thread retains the claimed producer until this completion signal.
        shared
            .preload
            .gapless_swap_pending
            .store(true, Ordering::Release);
        shared
            .preload
            .streaming_pending_ready
            .store(false, Ordering::Release);

        shared.total_frames.store(next_frames, Ordering::Release);
        shared.channels.store(next_channels, Ordering::Release);
        shared.preload.needs_preload.store(false, Ordering::Relaxed);

        // Same-format tracks share the running DSP and resampler history. The
        // output stage continues filling the current device buffer after swapping.
        // The promoted preload session carries the SAME generation as the
        // displaced active session (both derive from load_generation), so the
        // window cache's generation check would keep rendering from the OLD
        // track's window. The reader was pre-reserved above; the next frame
        // rebinds to the promoted rt's window.
        source.retire_track(shared, window_credit);
        shared
            .preload
            .preload_inflight_generation
            .store(0, Ordering::Release);
        if !shared.mark_preload_swapped(identity.preload_generation, manual_claim) {
            shared
                .preload
                .gapless_swap_pending
                .store(false, Ordering::Release);
            shared
                .preload
                .streaming_swap_requested
                .store(true, Ordering::Release);
            self.pending_abandon_generation = identity.preload_generation;
            return GaplessTransition::Obsolete;
        }
        if manual_claim {
            shared
                .preload
                .streaming_promote_requested
                .store(false, Ordering::Release);
        }
        self.pending_abandon_generation = 0;
        GaplessTransition::Activated
    }

    pub(super) fn manual_promote(
        &mut self,
        shared: &SharedState,
        source: &mut SourceState,
        current: Option<&Arc<StreamingRtView>>,
    ) -> GaplessTransition {
        shared
            .realtime_metrics
            .manual_next_promote_seen_count
            .fetch_add(1, Ordering::Relaxed);
        let (token, phase) = shared.preload_claim_snapshot();
        if phase != PreloadClaimPhase::Armed {
            return GaplessTransition::Unavailable;
        }
        let transition = current.map_or(GaplessTransition::Unavailable, |rt| {
            self.activate(shared, source, rt, Some(token))
        });
        match transition {
            GaplessTransition::Activated => {
                shared
                    .realtime_metrics
                    .manual_next_promote_activated_count
                    .fetch_add(1, Ordering::Relaxed);
                shared
                    .preload
                    .streaming_promote_requested
                    .store(false, Ordering::Release);
            }
            GaplessTransition::Waiting => {
                // The producer has not published a renderable window yet.
                // Leave the request pending; the requester's own bounded
                // wait decides when to give up and load cold.
                shared
                    .realtime_metrics
                    .manual_next_promote_waiting_count
                    .fetch_add(1, Ordering::Relaxed);
            }
            GaplessTransition::Unavailable | GaplessTransition::Obsolete => {
                shared
                    .realtime_metrics
                    .manual_next_promote_abandoned_count
                    .fetch_add(1, Ordering::Relaxed);
                let _ = shared.cancel_manual_promote(token);
                if transition == GaplessTransition::Obsolete {
                    self.abandon(shared);
                }
            }
        }
        transition
    }
}
