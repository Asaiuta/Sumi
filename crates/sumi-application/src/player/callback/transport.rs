//! Seek publication and realtime track transitions.
use super::{crossfade::Crossfade, source::SourceState};
use crate::player::streaming::rt_view::StreamingRtView;
use crate::player::{
    fade::FadeEnvelope,
    state::{
        EVENT_NEEDS_PRELOAD_RESET, EVENT_TRACK_CHANGED, EVENT_TRACK_EOF, PlayerState, RepeatMode,
        RetiredAudioResource, SharedState,
    },
};
use std::sync::{Arc, atomic::Ordering};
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
        && shared.repeat_mode() != RepeatMode::One
        && remaining_frames > 0
        && remaining_frames < sr * 5
        && !shared.pending_preload_is_installed()
        && !shared.preload.needs_preload.load(Ordering::Acquire)
        && !shared.preload_failed_for_load(shared.loading.load_generation.load(Ordering::Acquire))
    {
        shared.preload.needs_preload.store(true, Ordering::Release);
    }
}

pub(super) enum TrackBoundary {
    Promoted(u64),
    Superseded,
    Continue,
}

pub(super) enum EndOfTrack {
    Promoted(u64),
    Superseded,
    WaitForPreload,
    Drain { waiting_for_fade: bool },
}

/// Owns the interaction between the fade envelopes and the staged successor.
pub(crate) struct TrackTransition {
    pub(super) gapless: GaplessState,
    crossfade: Crossfade,
    pub(in crate::player) fade: FadeEnvelope,
}

impl TrackTransition {
    pub(super) fn new(channels: usize) -> Self {
        Self {
            gapless: GaplessState::default(),
            crossfade: Crossfade::new(channels),
            fade: FadeEnvelope::default(),
        }
    }

    pub(super) fn reset(&mut self, shared: &SharedState) {
        self.reset_overlap(shared);
        self.gapless.reset_wait();
    }

    pub(super) fn reset_overlap(&mut self, shared: &SharedState) {
        self.crossfade.reset(shared);
    }

    pub(super) fn observe_seek(&mut self, shared: &SharedState, serial: u64) {
        self.crossfade.observe_seek(shared, serial);
    }

    pub(super) fn begin_render(&mut self, shared: &SharedState, frame: usize) {
        self.fade.observe_track(
            shared.loading.load_generation.load(Ordering::Acquire),
            frame as f64,
            &shared.fade,
        );
        if !shared.manual_promotion_pending() {
            self.fade.cancel_manual_transition(&shared.fade);
        }
    }

    pub(super) fn before_read(
        &mut self,
        shared: &SharedState,
        source: &mut SourceState,
        active: Option<&Arc<StreamingRtView>>,
        can_promote: bool,
    ) -> TrackBoundary {
        if !can_promote
            || !shared.manual_promotion_pending()
            || !self.fade.manual_transition_ready(&shared.fade)
        {
            return TrackBoundary::Continue;
        }
        match self.gapless.manual_promote(shared, source, active) {
            GaplessTransition::Activated => TrackBoundary::Promoted(0),
            GaplessTransition::Obsolete => {
                self.gapless.abandon(shared);
                TrackBoundary::Superseded
            }
            _ => TrackBoundary::Continue,
        }
    }

    pub(super) fn decoded_end(
        &self,
        shared: &SharedState,
        source: &SourceState,
        active: Option<&Arc<StreamingRtView>>,
        empty: bool,
    ) -> Option<u64> {
        if empty || shared.fade.enabled() || shared.crossfade_enabled.load(Ordering::Acquire) {
            active.and_then(|rt| source.decoded_end_frame(rt))
        } else {
            None
        }
    }

    pub(super) fn at_eof(
        &mut self,
        shared: &SharedState,
        source: &mut SourceState,
        successor: Option<&Arc<StreamingRtView>>,
        frame: u64,
        output_frames: usize,
    ) -> EndOfTrack {
        let manual = shared.manual_promotion_pending();
        let waiting_for_fade = if manual {
            !self.fade.manual_transition_ready(&shared.fade)
        } else {
            shared.fade.has_pending_fade_out()
        };
        // A ready successor may predate repeat-one. Leave it staged for an
        // explicit Next and let the supervisor restart this lap at EOF.
        if !waiting_for_fade
            && (manual || shared.repeat_mode() != RepeatMode::One)
            && let Some(active) = successor
        {
            let (promotion, start) = self
                .crossfade
                .successor_offset(shared, active, frame)
                .map_or((Promotion::Natural, 0), |(token, start)| {
                    (Promotion::Crossfade(token), start)
                });
            match self.gapless.activate(shared, source, active, promotion) {
                GaplessTransition::Activated => return EndOfTrack::Promoted(start),
                GaplessTransition::Obsolete => {
                    self.gapless.abandon(shared);
                    return EndOfTrack::Superseded;
                }
                GaplessTransition::Waiting if self.gapless.wait(shared, output_frames) => {
                    return EndOfTrack::WaitForPreload;
                }
                _ => {}
            }
        }
        EndOfTrack::Drain { waiting_for_fade }
    }

    pub(super) fn commit(&mut self, shared: &SharedState, start: u64) -> u64 {
        let seek = shared.begin_gapless_track(start, || {});
        self.reset(shared);
        self.fade.begin_gapless_track(
            shared.loading.load_generation.load(Ordering::Acquire),
            start,
            &shared.fade,
        );
        seek
    }

    pub(super) fn announce_successor(&self, shared: &SharedState) {
        shared.events.event_flags.fetch_or(
            EVENT_TRACK_CHANGED | EVENT_NEEDS_PRELOAD_RESET,
            Ordering::Release,
        );
        shared.request_pending_streaming_swap();
    }

    pub(super) fn finish_eof(&mut self, shared: &SharedState, streaming: bool) {
        self.gapless.reset_wait();
        if shared.state.load() == PlayerState::Playing {
            shared.state.store(PlayerState::Stopped);
            shared
                .events
                .playback_end_count
                .fetch_add(1, Ordering::AcqRel);
            shared
                .events
                .event_flags
                .fetch_or(EVENT_TRACK_EOF, Ordering::Release);
        }
        if streaming {
            self.gapless.abandon(shared);
        }
    }

    pub(super) fn shape_source(
        &mut self,
        shared: &SharedState,
        samples: &mut [f64],
        span: std::ops::Range<f64>,
        channels: usize,
        decoded_end: Option<u64>,
        overlap: Option<&Arc<StreamingRtView>>,
    ) {
        let frames = samples.len() / channels;
        let plain_frames = match overlap {
            Some(active) => self.crossfade.mix(
                shared,
                active,
                span.start.round() as u64,
                decoded_end,
                channels,
                samples,
            ),
            None => {
                self.reset_overlap(shared);
                None
            }
        }
        .unwrap_or(frames);

        if plain_frames > 0 {
            let end = decoded_end.unwrap_or_else(|| shared.total_frames.load(Ordering::Acquire));
            let plain_end =
                span.start + (span.end - span.start) * plain_frames as f64 / frames as f64;
            self.fade.apply_source(
                &mut samples[..plain_frames * channels],
                channels,
                span.start..plain_end,
                end,
                shared.sample_rate.load(Ordering::Acquire) as u32,
                &shared.fade,
            );
        }
        self.crossfade.restore_outgoing_gain(samples, channels);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GaplessTransition {
    Activated,
    Waiting,
    Unavailable,
    Obsolete,
}

#[derive(Clone, Copy)]
pub(super) enum Promotion {
    Natural,
    Manual(u64),
    Crossfade(u64),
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
            shared.request_pending_preload_abandon(self.pending_abandon_generation);
        }
    }
    pub(super) fn activate(
        &mut self,
        shared: &SharedState,
        source: &mut SourceState,
        current: &Arc<StreamingRtView>,
        promotion: Promotion,
    ) -> GaplessTransition {
        self.pending_abandon_generation = 0;
        let Some((pending_arc, identity)) = shared.pending_preload_snapshot() else {
            return if let Some(generation) = shared.preload_in_progress_generation() {
                self.pending_abandon_generation = generation;
                GaplessTransition::Waiting
            } else {
                GaplessTransition::Unavailable
            };
        };
        self.pending_abandon_generation = identity.preload_generation;
        match promotion {
            Promotion::Manual(token) if token != identity.preload_generation => {
                return GaplessTransition::Unavailable;
            }
            Promotion::Crossfade(token) if token != identity.preload_generation => {
                return GaplessTransition::Waiting;
            }
            _ => {}
        }
        match shared.pending_preload_readiness(&pending_arc, identity) {
            crate::player::PendingPreloadReadiness::Waiting => return GaplessTransition::Waiting,
            crate::player::PendingPreloadReadiness::Renderable => {}
            crate::player::PendingPreloadReadiness::Unavailable => {
                return GaplessTransition::Unavailable;
            }
        }
        if !source.successor_ready(&pending_arc) {
            return GaplessTransition::Waiting;
        }
        let Some(pending_failure_credit) = shared.try_reserve_audio_resource() else {
            return GaplessTransition::Waiting;
        };
        let active_credit = if Arc::ptr_eq(current, &pending_arc) {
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
        if matches!(promotion, Promotion::Manual(_)) && !manual_claim
            || matches!(promotion, Promotion::Crossfade(_)) && manual_claim
        {
            shared.unclaim_preload(identity.preload_generation, manual_claim);
            return GaplessTransition::Waiting;
        }
        let pending = Arc::clone(&pending_arc);
        if !shared.take_pending_preload_rt(&pending) {
            shared.unclaim_preload(identity.preload_generation, manual_claim);
            return GaplessTransition::Obsolete;
        }
        let (next_frames, next_channels) = shared.pending_streaming_format();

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
        shared.total_frames.store(next_frames, Ordering::Release);
        shared.channels.store(next_channels, Ordering::Release);
        shared.preload.needs_preload.store(false, Ordering::Relaxed);
        source.retire_track(shared, window_credit);
        if !shared.mark_preload_swapped(identity.preload_generation, manual_claim) {
            shared.request_pending_streaming_swap();
            self.pending_abandon_generation = identity.preload_generation;
            return GaplessTransition::Obsolete;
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
        let (token, _) = shared.preload_claim_snapshot();
        if !shared.manual_promotion_pending() {
            return GaplessTransition::Unavailable;
        }
        let transition = current.map_or(GaplessTransition::Unavailable, |rt| {
            self.activate(shared, source, rt, Promotion::Manual(token))
        });
        match transition {
            GaplessTransition::Activated => {
                shared
                    .realtime_metrics
                    .manual_next_promote_activated_count
                    .fetch_add(1, Ordering::Relaxed);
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
