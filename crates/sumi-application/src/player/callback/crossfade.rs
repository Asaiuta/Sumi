//! Overlap a published successor with the current track before its EOF.
use super::AUDIO_PROCESS_BUFFER_FRAMES;
use crate::player::{
    PendingPreloadReadiness, PreloadClaimPhase,
    state::{RepeatMode, RetiredAudioResource, RetirementCredit, SharedState},
    streaming::{
        callback_window::render_window_frames,
        pcm_window::reader::PcmWindowReader,
        rt_view::{PendingPreloadIdentity, StreamingRtView, WindowIdentitySnapshot},
    },
};
use std::sync::{Arc, atomic::Ordering};

pub(super) struct Crossfade {
    incoming: Vec<f64>,
    overlap: Option<Overlap>,
    recovery: Option<Recovery>,
    seek_serial: u64,
}

struct Overlap {
    next: Arc<StreamingRtView>,
    reader: PcmWindowReader,
    retirement: RetirementCredit,
    identity: PendingPreloadIdentity,
    next_window: WindowIdentitySnapshot,
    current_window: WindowIdentitySnapshot,
    start: u64,
    frames: u64,
    mixed: u64,
}

struct Recovery {
    gain: f64,
    remaining: u64,
    frames: u64,
}

impl Crossfade {
    pub(super) fn new(channels: usize) -> Self {
        Self {
            incoming: vec![0.0; AUDIO_PROCESS_BUFFER_FRAMES * channels],
            overlap: None,
            recovery: None,
            seek_serial: 0,
        }
    }

    pub(super) fn observe_seek(&mut self, shared: &SharedState, serial: u64) {
        if self.seek_serial != serial {
            self.reset(shared);
            self.seek_serial = serial;
        }
    }

    pub(super) fn reset(&mut self, shared: &SharedState) {
        if let Some(active) = self.overlap.take() {
            active.retire(shared);
        }
        self.recovery = None;
    }

    fn cancel(&mut self, shared: &SharedState, rate: u64) {
        if let Some(active) = self.overlap.take() {
            if active.mixed != 0 {
                let frames = rate.div_ceil(100).max(1);
                self.recovery = Some(Recovery {
                    gain: 1.0 - active.gain(active.mixed - 1),
                    remaining: frames,
                    frames,
                });
            }
            active.retire(shared);
        }
    }

    pub(super) fn successor_offset(
        &mut self,
        shared: &SharedState,
        current: &StreamingRtView,
        position: u64,
    ) -> Option<(u64, u64)> {
        let overlap = self.overlap.as_ref()?;
        if overlap.mixed == overlap.frames
            && overlap.start + overlap.frames == position
            && overlap.valid(shared, current, self.seek_serial)
        {
            return Some((overlap.identity.preload_generation, overlap.mixed));
        }
        self.reset(shared);
        None
    }

    /// Returns the first mixed frame in the outgoing block. Earlier frames
    /// still use the ordinary single-track envelope.
    pub(super) fn mix(
        &mut self,
        shared: &SharedState,
        current: &StreamingRtView,
        start: u64,
        decoded_end: Option<u64>,
        channels: usize,
        outgoing: &mut [f64],
    ) -> Option<usize> {
        let enabled = shared.crossfade_enabled.load(Ordering::Acquire);
        if !enabled && self.overlap.is_none() {
            return None;
        }
        let rate = shared.sample_rate.load(Ordering::Relaxed);
        let eligible = enabled
            && current.is_local
            && shared.repeat_mode() != RepeatMode::One
            && !shared
                .preload
                .queue_preload_disabled
                .load(Ordering::Acquire)
            && !shared.fade.has_pending_fade_out()
            && !shared.manual_promotion_pending()
            && shared.stretch.desired().bypass()
            && shared.stretch.effective().bypass();
        if !eligible {
            self.cancel(shared, rate);
            return None;
        }

        let frames_in_block = outgoing.len() / channels;
        let end = start + frames_in_block as u64;
        if self.overlap.is_none() && self.recovery.is_none() {
            let duration_ms = shared.crossfade_duration_ms.load(Ordering::Acquire);
            let frames = (rate * duration_ms).div_ceil(1000);
            let track_end = decoded_end?;
            if frames < 2 || track_end < 2 * frames {
                return None;
            }
            let overlap_start = track_end - frames;
            if !(start <= overlap_start && end > overlap_start) {
                return None;
            }
            self.overlap = Overlap::prepare(shared, current, overlap_start, frames);
        }

        let overlap = self.overlap.as_mut()?;
        let first = (overlap.start.saturating_sub(start)) as usize;
        let mixed_start = start + first as u64;
        if end > overlap.start + overlap.frames
            || decoded_end != Some(overlap.start + overlap.frames)
            || mixed_start != overlap.start + overlap.mixed
            || !overlap.valid(shared, current, self.seek_serial)
        {
            self.cancel(shared, rate);
            return None;
        }
        let mixed_samples = &mut outgoing[first * channels..];
        let incoming = &mut self.incoming[..mixed_samples.len()];
        let read = render_window_frames(
            &mut overlap.reader,
            overlap.next_window.epoch,
            overlap.mixed,
            incoming,
        );
        if read.rendered_frames != mixed_samples.len() / channels
            || !overlap.valid(shared, current, self.seek_serial)
        {
            self.cancel(shared, rate);
            return None;
        }
        for (index, (old, new)) in mixed_samples
            .chunks_exact_mut(channels)
            .zip(incoming.chunks_exact(channels))
            .enumerate()
        {
            let gain = overlap.gain(overlap.mixed + index as u64);
            for (old, new) in old.iter_mut().zip(new) {
                *old = *old * (1.0 - gain) + new * gain;
            }
        }
        overlap.mixed += read.rendered_frames as u64;
        Some(first)
    }

    pub(super) fn restore_outgoing_gain(&mut self, samples: &mut [f64], channels: usize) {
        let Some(recovery) = self.recovery.as_mut() else {
            return;
        };
        for frame in samples
            .chunks_exact_mut(channels)
            .take(recovery.remaining as usize)
        {
            let gain =
                1.0 - (1.0 - recovery.gain) * recovery.remaining as f64 / recovery.frames as f64;
            for sample in frame {
                *sample *= gain;
            }
            recovery.remaining -= 1;
        }
        if recovery.remaining == 0 {
            self.recovery = None;
        }
    }
}

impl Overlap {
    fn prepare(
        shared: &SharedState,
        current: &StreamingRtView,
        start: u64,
        frames: u64,
    ) -> Option<Self> {
        let slot = shared.preload.windowed_pending_rt.load();
        let next = slot.as_ref()?;
        let identity = next.pending_preload_identity()?;
        let next_window = next.identity();
        let producer = next.producer();
        if !next.is_local
            || !next_window.active
            || identity.queue_entry_id.is_none()
            || producer.retained_start_frame != 0
            || producer.produced_end_frame <= frames
            || shared.preload_claim_snapshot()
                != (identity.preload_generation, PreloadClaimPhase::Published)
            || shared.pending_preload_readiness(next, identity)
                != PendingPreloadReadiness::Renderable
        {
            return None;
        }
        let retirement = shared.try_reserve_audio_resource()?;
        let window = next.load_window_after_generation_change()?;
        Some(Self {
            next: Arc::clone(next),
            reader: PcmWindowReader::from_window(window),
            retirement,
            identity,
            next_window,
            current_window: current.identity(),
            start,
            frames,
            mixed: 0,
        })
    }

    fn valid(&self, shared: &SharedState, current: &StreamingRtView, seek_serial: u64) -> bool {
        shared
            .playback_clock
            .requested
            .seek_slot_serial
            .load(Ordering::Acquire)
            == seek_serial
            && current.identity() == self.current_window
            && self.next.identity() == self.next_window
            && shared
                .preload
                .windowed_pending_rt
                .load()
                .as_ref()
                .is_some_and(|pending| Arc::ptr_eq(pending, &self.next))
            && shared.preload_claim_snapshot()
                == (
                    self.identity.preload_generation,
                    PreloadClaimPhase::Published,
                )
            && shared.pending_preload_readiness(&self.next, self.identity)
                == PendingPreloadReadiness::Renderable
    }

    fn gain(&self, frame: u64) -> f64 {
        frame as f64 / (self.frames - 1) as f64
    }

    fn retire(self, shared: &SharedState) {
        shared.retire_audio_resource(
            self.retirement,
            RetiredAudioResource::Crossfade {
                _view: self.next,
                _window: self.reader.into_window(),
            },
        );
    }
}
