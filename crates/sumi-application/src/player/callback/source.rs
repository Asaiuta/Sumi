//! Callback-owned source state: window identity, resident seek acknowledgement,
//! stretch delivery and bounded PCM reads. No output-rate buffering lives here.
use super::AUDIO_PROCESS_BUFFER_FRAMES;
use crate::player::state::{EVENT_PLAYBACK_SEEKED, RetiredAudioResource, SharedState};
use crate::player::streaming::callback_window::{
    CallbackWindowCache, WindowRenderProgress, render_window_frames,
};
use crate::player::streaming::pcm_window::PcmWindowAccessError;
use crate::player::streaming::rt_view::{
    AppliedWindowSeek, StreamingDecodeState, StreamingRtView, WindowSeekResult,
};
use crate::player::stretch::{delivery::Delivery, playback::Playback};
use std::sync::{Arc, atomic::Ordering};

pub(in crate::player) struct SourceState {
    stretch: Option<Playback>,
    pub(super) process_buffer: Vec<f64>,
    generation: u64,
    callback_window: CallbackWindowCache,
    window_seek_serial: u64,
}
impl SourceState {
    pub(in crate::player) fn new(channels: usize) -> Self {
        Self {
            stretch: None,
            process_buffer: vec![0.; AUDIO_PROCESS_BUFFER_FRAMES * channels],
            generation: 0,
            callback_window: CallbackWindowCache::default(),
            window_seek_serial: 0,
        }
    }
    pub(super) fn attach_stretch(
        &mut self,
        shared: &Arc<SharedState>,
        rate: u32,
        channels: usize,
    ) -> Result<(), String> {
        self.stretch = Playback::new(shared, rate, channels)?;
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn stretch_active(&self) -> bool {
        self.stretch
            .as_ref()
            .is_some_and(|stretch| stretch.active())
    }
    #[cfg(test)]
    pub(super) fn seek_serial(&self) -> u64 {
        self.window_seek_serial
    }
    pub(super) fn sync_paused(&mut self, shared: &SharedState) {
        if let Some(stretch) = self.stretch.as_mut() {
            stretch.sync(shared, shared.position_frames());
        }
    }
    pub(super) fn refresh_generation(&mut self, generation: u64) -> bool {
        if self.generation == generation {
            return false;
        }
        self.generation = generation;
        self.window_seek_serial = 0;
        true
    }
    pub(super) fn successor_ready(&self, rt: &Arc<StreamingRtView>) -> bool {
        self.stretch
            .as_ref()
            .is_none_or(|stretch| stretch.successor_ready(Arc::as_ptr(rt) as usize))
    }
    pub(super) fn has_cached_window(&self) -> bool {
        self.callback_window.has_reader()
    }

    pub(super) fn retire_track(
        &mut self,
        shared: &SharedState,
        mut credit: Option<crate::player::state::RetirementCredit>,
    ) -> bool {
        let retired = self.callback_window.retire_reader(
            || credit.take(),
            |credit, window| {
                shared.retire_audio_resource(
                    credit,
                    RetiredAudioResource::Window { _window: window },
                );
            },
        );
        if retired {
            self.window_seek_serial = 0;
        }
        retired
    }

    pub(super) fn read(
        &mut self,
        shared: &SharedState,
        rt: Option<&Arc<StreamingRtView>>,
        current_pos: usize,
        frames: usize,
        channels: usize,
    ) -> Option<Delivery> {
        let mut frames_to_read = frames.min(self.process_buffer.capacity() / channels);
        if let Some(stretch) = self.stretch.as_mut() {
            stretch.sync(shared, current_pos as u64);
            if !stretch.active() {
                frames_to_read = stretch.direct_limit(current_pos as u64, frames_to_read);
            }
        }
        if let Some(stretch) = self.stretch.as_mut().filter(|stretch| stretch.active()) {
            self.process_buffer.resize(frames_to_read * channels, 0.);
            let delivery = stretch.read(&mut self.process_buffer);
            self.process_buffer
                .truncate(delivery.span.frames * channels);
            if let Some(rt) = rt
                && self
                    .callback_window
                    .refresh(
                        rt,
                        || shared.try_reserve_audio_resource(),
                        |credit, window| {
                            shared.retire_audio_resource(
                                credit,
                                RetiredAudioResource::Window { _window: window },
                            );
                        },
                    )
                    .is_some()
                && let Some(reader) = self.callback_window.reader_mut()
            {
                stretch.blend_entry(
                    &mut self.process_buffer,
                    channels,
                    delivery.span,
                    |frame, output| {
                        render_window_frames(reader, rt.identity().epoch, frame, output)
                            .rendered_frames
                    },
                );
            }
            stretch.leave_unity(delivery);
            return Some(delivery);
        }
        self.process_buffer.clear();
        if let Some(rt) = rt {
            let available = rt
                .producer()
                .produced_end_frame
                .saturating_sub(current_pos as u64)
                .min(usize::MAX as u64) as usize;
            let bounded = frames_to_read.min(available);
            if bounded > 0 {
                self.fill_window(shared, rt, current_pos as u64, channels, bounded);
            }
        }
        None
    }
    pub(super) fn decoded_end_frame(&self, rt: &StreamingRtView) -> Option<u64> {
        let identity = rt.identity();
        if !identity.active {
            return None;
        }
        let producer = rt.producer();
        // A source seek can replace the producer snapshot for this window.
        (producer.decode_state == StreamingDecodeState::EndOfStream
            && rt
                .seek_request()
                .is_none_or(|request| request.serial == self.window_seek_serial)
            && rt.identity() == identity)
            .then_some(producer.produced_end_frame)
    }
    pub(in crate::player) fn consume_window_seek(
        &mut self,
        shared: &SharedState,
        rt: &StreamingRtView,
        current_pos: &mut usize,
    ) -> bool {
        self.consume_window_seek_with_before_publish(shared, rt, current_pos, || {})
    }

    pub(super) fn consume_window_seek_with_before_publish(
        &mut self,
        shared: &SharedState,
        rt: &StreamingRtView,
        current_pos: &mut usize,
        before_publish: impl FnOnce(),
    ) -> bool {
        let Some(request) = rt.seek_request() else {
            return false;
        };
        if !rt.identity().active {
            return false;
        }
        if request.serial == self.window_seek_serial {
            return false;
        }
        let Some(identity) = self.callback_window.refresh(
            rt,
            || shared.try_reserve_audio_resource(),
            |credit, window| {
                shared.retire_audio_resource(
                    credit,
                    RetiredAudioResource::Window { _window: window },
                );
            },
        ) else {
            return false;
        };
        let producer = rt.producer();
        let _direction = request.kind;
        let mut result = if !identity.active
            || request.generation != identity.generation
            || request.epoch != identity.epoch
        {
            WindowSeekResult::StaleIdentity
        } else if request.target_frame < producer.retained_start_frame
            || request.target_frame >= producer.produced_end_frame
        {
            WindowSeekResult::OutsideResidentRange
        } else {
            match self.callback_window.reader_mut() {
                Some(reader) => {
                    match reader.try_claim_frame(identity.epoch, request.target_frame) {
                        Ok(slot) => {
                            slot.release();
                            WindowSeekResult::Applied
                        }
                        // A worker's bounded copy can own this slot briefly. Leave the
                        // request (and backward retention floor) pending for the next
                        // callback; never spin, wake a worker or acknowledge a miss.
                        Err(PcmWindowAccessError::SlotBusy { .. }) => return false,
                        Err(_) => WindowSeekResult::SlotUnavailable,
                    }
                }
                None => WindowSeekResult::SlotUnavailable,
            }
        };
        before_publish();
        if !rt.is_latest_seek_serial(request.serial) {
            result = WindowSeekResult::Superseded;
        } else if rt.identity() != identity {
            result = WindowSeekResult::StaleIdentity;
        }
        self.window_seek_serial = request.serial;
        rt.publish_applied_seek(AppliedWindowSeek {
            serial: request.serial,
            result,
            audible_frame: if result == WindowSeekResult::Applied {
                request.target_frame
            } else {
                *current_pos as u64
            },
            observed_generation: identity.generation,
            observed_epoch: identity.epoch,
        });
        if result != WindowSeekResult::Applied {
            return false;
        }
        *current_pos = request.target_frame.min(usize::MAX as u64) as usize;
        shared
            .playback_clock
            .callback
            .position_frames
            .store(request.target_frame, Ordering::Release);
        // Publish completion after the clock, including while paused: there may
        // be no subsequent periodic position event to repair an early snapshot.
        // The seeked event below is the ready signal; stamp dispatch and
        // confirmation for the seek's generation.
        shared.mark_seek_ready_sent(request.generation);
        shared
            .diagnostics
            .seek_revision
            .fetch_add(1, Ordering::AcqRel);
        shared
            .events
            .event_flags
            .fetch_or(EVENT_PLAYBACK_SEEKED, Ordering::Release);
        shared.mark_seek_ready(request.generation);
        true
    }
    fn fill_window(
        &mut self,
        shared: &SharedState,
        rt: &StreamingRtView,
        start_frame: u64,
        channels: usize,
        frames_to_read: usize,
    ) -> WindowRenderProgress {
        let requested_samples = frames_to_read * channels;
        self.process_buffer.clear();
        self.process_buffer.resize(requested_samples, 0.0);
        let Some(identity) = self.callback_window.refresh(
            rt,
            || shared.try_reserve_audio_resource(),
            |credit, window| {
                shared.retire_audio_resource(
                    credit,
                    RetiredAudioResource::Window { _window: window },
                );
            },
        ) else {
            self.process_buffer.clear();
            return WindowRenderProgress { rendered_frames: 0 };
        };
        let progress = if identity.active {
            match self.callback_window.reader_mut() {
                Some(reader) => render_window_frames(
                    reader,
                    identity.epoch,
                    start_frame,
                    &mut self.process_buffer,
                ),
                None => WindowRenderProgress { rendered_frames: 0 },
            }
        } else {
            WindowRenderProgress { rendered_frames: 0 }
        };
        self.process_buffer
            .truncate(progress.rendered_frames * channels);
        progress
    }
}
