//! Playback fade control and callback-owned envelopes.
//!
//! Track fades follow source frames before DSP. Transport fades follow final
//! output frames after resampling and are acknowledged when the buffer is
//! committed to the backend.
use crate::config::DEFAULT_FADE_DURATION_MS;
use std::{
    sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

const FADE_WAIT_GRACE: Duration = Duration::from_millis(150);
const FADE_POLL_INTERVAL: Duration = Duration::from_millis(2);
const REQUEST_DURATION_BITS: u32 = 10;
const REQUEST_DURATION_MASK: u64 = (1 << REQUEST_DURATION_BITS) - 1;
const RESUME_BIT: u64 = 1 << REQUEST_DURATION_BITS;
const INTENT_BITS: u32 = REQUEST_DURATION_BITS + 1;

#[derive(Clone, Copy)]
struct TransportIntent {
    id: u64,
    duration_ms: u32,
    resume: bool,
}

impl TransportIntent {
    fn decode(word: u64) -> Self {
        Self {
            id: word >> INTENT_BITS,
            duration_ms: (word & REQUEST_DURATION_MASK) as u32,
            resume: word & RESUME_BIT != 0,
        }
    }

    fn encode(self) -> u64 {
        (self.id << INTENT_BITS)
            | u64::from(self.duration_ms).min(REQUEST_DURATION_MASK)
            | if self.resume { RESUME_BIT } else { 0 }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FadeRequest {
    id: u64,
    duration_ms: u32,
}

pub(crate) struct FadeControl {
    enabled: AtomicBool,
    duration_ms: AtomicU32,
    request: AtomicU64,
    acknowledged_id: AtomicU64,
}

impl FadeControl {
    pub(crate) fn new() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            duration_ms: AtomicU32::new(DEFAULT_FADE_DURATION_MS),
            request: AtomicU64::new(0),
            acknowledged_id: AtomicU64::new(0),
        }
    }

    pub(crate) fn configure(&self, enabled: bool, duration_ms: u32) {
        self.duration_ms.store(duration_ms, Ordering::Release);
        self.enabled.store(enabled, Ordering::Release);
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub(crate) fn duration_ms(&self) -> u32 {
        self.duration_ms.load(Ordering::Acquire)
    }

    pub(crate) fn request_resume(&self) {
        let mut current = self.request.load(Ordering::Acquire);
        loop {
            let next = self.resume_after(current);
            match self
                .request
                .compare_exchange(current, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return,
                Err(latest) => current = latest,
            }
        }
    }

    fn resume_after(&self, current: u64) -> u64 {
        TransportIntent {
            id: TransportIntent::decode(current).id + 1,
            duration_ms: if self.enabled() {
                self.duration_ms()
            } else {
                0
            },
            resume: true,
        }
        .encode()
    }

    fn cancel_fade_out(&self, request: FadeRequest) {
        let expected = TransportIntent {
            id: request.id,
            duration_ms: request.duration_ms,
            resume: false,
        }
        .encode();
        // A withdrawn manual transition may not overwrite a newer control intent.
        let _ = self.request.compare_exchange(
            expected,
            self.resume_after(expected),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    fn intent(&self) -> TransportIntent {
        TransportIntent::decode(self.request.load(Ordering::Acquire))
    }

    pub(crate) fn has_pending_fade_out(&self) -> bool {
        let intent = self.intent();
        !intent.resume && intent.id > self.acknowledged_id.load(Ordering::Acquire)
    }

    pub(crate) fn request_fade_out(&self) -> Option<FadeRequest> {
        loop {
            let current = self.request.load(Ordering::Acquire);
            let intent = TransportIntent::decode(current);
            if !intent.resume && intent.id > self.acknowledged_id.load(Ordering::Acquire) {
                return Some(FadeRequest {
                    id: intent.id,
                    duration_ms: intent.duration_ms,
                });
            }
            if !self.enabled() {
                return None;
            }
            let next = TransportIntent {
                id: intent.id + 1,
                duration_ms: self.duration_ms(),
                resume: false,
            };
            let word = next.encode();
            if self
                .request
                .compare_exchange(current, word, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                let published = TransportIntent::decode(word);
                return Some(FadeRequest {
                    id: published.id,
                    duration_ms: published.duration_ms,
                });
            }
        }
    }

    pub(crate) fn acknowledge(&self, id: u64) {
        self.acknowledged_id.fetch_max(id, Ordering::AcqRel);
    }

    pub(crate) fn is_acknowledged(&self, id: u64) -> bool {
        self.acknowledged_id.load(Ordering::Acquire) >= id
    }

    pub(crate) fn wait_blocking(&self, request: FadeRequest) -> bool {
        let deadline = Instant::now() + request.timeout();
        while !self.is_acknowledged(request.id) && Instant::now() < deadline {
            thread::sleep(FADE_POLL_INTERVAL);
        }
        self.is_acknowledged(request.id)
    }
}

impl FadeRequest {
    fn timeout(self) -> Duration {
        Duration::from_millis(u64::from(self.duration_ms)) + FADE_WAIT_GRACE
    }
}

#[derive(Clone, Copy, Debug, Default)]
enum OutputEnvelope {
    #[default]
    Audible,
    Resume {
        start: f32,
        total: u64,
        position: u64,
    },
    FadingOut {
        id: u64,
        start: f32,
        total: u64,
        remaining: u64,
    },
    Muted,
}

impl OutputEnvelope {
    fn current_gain(self) -> f32 {
        match self {
            Self::Audible => 1.0,
            Self::Muted => 0.0,
            Self::Resume {
                start,
                total,
                position,
            } => start + (1.0 - start) * position.saturating_sub(1) as f32 / total.max(1) as f32,
            Self::FadingOut {
                start,
                total,
                remaining,
                ..
            } => start * remaining as f32 / total.max(1) as f32,
        }
    }
}

/// One per-output owner for source-track and final-output transport envelopes.
#[derive(Default)]
pub(crate) struct FadeEnvelope {
    generation: Option<u64>,
    fade_in_start: f64,
    fade_in_duration_ms: u32,
    manual_request: Option<FadeRequest>,
    seen_request_id: u64,
    output_envelope: OutputEnvelope,
    pending_acknowledgement: Option<u64>,
}

impl FadeEnvelope {
    pub(crate) fn observe_track(&mut self, generation: u64, position: f64, control: &FadeControl) {
        if self.generation == Some(generation) {
            return;
        }
        self.generation = Some(generation);
        self.fade_in_start = position.max(0.0);
        self.fade_in_duration_ms = if control.enabled() {
            control.duration_ms()
        } else {
            0
        };
        self.manual_request = None;
        let intent = control.intent();
        if self.seen_request_id < intent.id {
            self.pending_acknowledgement = Some(intent.id);
            self.seen_request_id = intent.id;
        }
        self.output_envelope = OutputEnvelope::Audible;
    }

    pub(crate) fn manual_transition_ready(&mut self, control: &FadeControl) -> bool {
        if self.manual_request.is_none() {
            self.manual_request = control.request_fade_out();
        }
        self.manual_request
            .is_none_or(|request| control.is_acknowledged(request.id))
    }

    pub(crate) fn cancel_manual_transition(&mut self, control: &FadeControl) {
        if let Some(request) = self.manual_request.take() {
            control.cancel_fade_out(request);
        }
    }

    pub(crate) fn begin_gapless_track(
        &mut self,
        generation: u64,
        start_frame: u64,
        control: &FadeControl,
    ) {
        self.generation = None;
        self.observe_track(generation, start_frame as f64, control);
        if start_frame != 0 {
            self.fade_in_duration_ms = 0;
        }
    }

    /// Apply the track envelope before DSP so processor latency cannot consume
    /// the audible fade-in interval.
    pub(crate) fn apply_source(
        &mut self,
        samples: &mut [f64],
        channels: usize,
        source: std::ops::Range<f64>,
        total_frames: u64,
        sample_rate: u32,
        control: &FadeControl,
    ) {
        if channels == 0 || samples.is_empty() {
            return;
        }
        let frames = samples.len() / channels;
        if frames == 0 {
            return;
        }
        let span = source.end - source.start;
        let fade_frames = duration_frames(self.fade_in_duration_ms, sample_rate) as f64;
        let natural_frames = duration_frames(control.duration_ms(), sample_rate) as f64;
        let natural_fade = control.enabled() && total_frames > 0 && control.duration_ms() > 0;

        for (index, frame) in samples.chunks_exact_mut(channels).enumerate() {
            let fraction = index as f64 / frames as f64;
            let position = if span.is_finite() && span > 0.0 {
                source.start + span * fraction
            } else {
                source.start + index as f64
            };
            let mut gain = 1.0_f64;
            if self.fade_in_duration_ms > 0 {
                gain = gain.min(((position - self.fade_in_start) / fade_frames).clamp(0.0, 1.0));
            }
            if natural_fade {
                gain =
                    gain.min(((total_frames as f64 - position) / natural_frames).clamp(0.0, 1.0));
            }
            for sample in frame {
                *sample *= gain;
            }
        }
    }

    /// Apply transport gain once to the final backend buffer. A completed fade
    /// stays muted until a new track or explicit resume intent. Returns the
    /// complete-sample range whose transport gain is exactly zero (empty 0..0
    /// when absent), so output quantization cannot add dither back to mute.
    pub(crate) fn apply_output<T: From<f32> + std::ops::MulAssign<T>>(
        &mut self,
        control: &FadeControl,
        samples: &mut [T],
        channels: usize,
        sample_rate: u32,
    ) -> std::ops::Range<usize> {
        if channels == 0 || samples.is_empty() {
            return 0..0;
        }
        let intent = control.intent();
        if intent.id > self.seen_request_id {
            self.seen_request_id = intent.id;
            let total = duration_frames(intent.duration_ms, sample_rate);
            let start = self.output_envelope.current_gain();
            self.output_envelope = if intent.resume {
                // A paused backend need not have called Render in the interim.
                self.pending_acknowledgement = Some(intent.id);
                if total == 0 {
                    OutputEnvelope::Audible
                } else {
                    OutputEnvelope::Resume {
                        start: if matches!(self.output_envelope, OutputEnvelope::Audible) {
                            0.0
                        } else {
                            start
                        },
                        total,
                        position: 0,
                    }
                }
            } else if total == 0 {
                self.pending_acknowledgement = Some(intent.id);
                OutputEnvelope::Muted
            } else {
                OutputEnvelope::FadingOut {
                    id: intent.id,
                    start,
                    total,
                    remaining: total,
                }
            };
        }

        let mut silence = 0..0;
        for (index, frame) in samples.chunks_exact_mut(channels).enumerate() {
            let gain = match self.output_envelope {
                OutputEnvelope::Audible => 1.0,
                OutputEnvelope::Resume {
                    start,
                    total,
                    position,
                } if position < total => {
                    self.output_envelope = OutputEnvelope::Resume {
                        start,
                        total,
                        position: position + 1,
                    };
                    start + (1.0 - start) * position as f32 / total.max(1) as f32
                }
                OutputEnvelope::Resume { .. } => {
                    self.output_envelope = OutputEnvelope::Audible;
                    1.0
                }
                OutputEnvelope::FadingOut {
                    id,
                    start,
                    total,
                    remaining,
                } => {
                    let remaining = remaining.saturating_sub(1);
                    if remaining == 0 {
                        self.output_envelope = OutputEnvelope::Muted;
                        self.pending_acknowledgement = Some(id);
                    } else {
                        self.output_envelope = OutputEnvelope::FadingOut {
                            id,
                            start,
                            total,
                            remaining,
                        };
                    }
                    start * remaining as f32 / total.max(1) as f32
                }
                OutputEnvelope::Muted => 0.0,
            };
            if gain == 0.0 {
                if silence.is_empty() {
                    silence.start = index * channels;
                }
                silence.end = (index + 1) * channels;
                for sample in frame {
                    *sample = T::from(0.0);
                }
            } else {
                for sample in frame {
                    *sample *= T::from(gain);
                }
            }
        }
        silence
    }

    pub(crate) fn publish_acknowledgement(&mut self, control: &FadeControl) {
        if let Some(id) = self.pending_acknowledgement.take() {
            control.acknowledge(id);
        }
    }
}

fn duration_frames(duration_ms: u32, sample_rate: u32) -> u64 {
    if duration_ms == 0 {
        return 0;
    }
    u64::from(duration_ms)
        .saturating_mul(u64::from(sample_rate.max(1)))
        .div_ceil(1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_silence_range_is_frame_aligned_bounded_and_handles_nonfinite_mute() {
        let control = FadeControl::new();
        control.configure(true, 50);
        let mut envelope = FadeEnvelope::default();
        let mut empty: [f32; 0] = [];
        assert_eq!(envelope.apply_output(&control, &mut empty, 2, 1000), 0..0);
        let mut audible = [0.5_f64; 6];
        assert_eq!(envelope.apply_output(&control, &mut audible, 2, 1000), 0..0);
        control.request_fade_out().unwrap();
        let mut partial = [0.5_f64; 106];
        assert_eq!(
            envelope.apply_output(&control, &mut partial, 2, 1000),
            98..106
        );
        assert!(partial[..98].iter().all(|sample| *sample > 0.0));
        assert!(partial[98..].iter().all(|sample| *sample == 0.0));
        let mut held = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5];
        assert_eq!(envelope.apply_output(&control, &mut held, 2, 1000), 0..4);
        assert_eq!(held, [0.0; 4]);
        control.request_resume();
        let mut resumed = [0.5_f32; 8];
        assert_eq!(envelope.apply_output(&control, &mut resumed, 2, 1000), 0..2);
        assert!(resumed[2..].iter().all(|sample| *sample > 0.0));
        assert_eq!(envelope.apply_output(&control, &mut resumed, 0, 1000), 0..0);
    }

    #[test]
    fn concurrent_fade_requests_share_one_generation() {
        use std::sync::{Arc, Barrier};
        const REQUESTERS: usize = 8;
        let control = Arc::new(FadeControl::new());
        control.configure(true, 100);
        let barrier = Arc::new(Barrier::new(REQUESTERS));
        let requesters = (0..REQUESTERS)
            .map(|_| {
                let control = Arc::clone(&control);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    control.request_fade_out().unwrap()
                })
            })
            .collect::<Vec<_>>();
        let requests = requesters
            .into_iter()
            .map(|requester| requester.join().unwrap())
            .collect::<Vec<_>>();
        assert!(requests.iter().all(|request| request.id == requests[0].id));
    }

    #[test]
    fn source_fades_follow_track_position() {
        let control = FadeControl::new();
        control.configure(true, 100);
        let mut envelope = FadeEnvelope::default();
        envelope.observe_track(1, 0.0, &control);
        let mut head = vec![1.0; 100];
        envelope.apply_source(&mut head, 1, 0.0..100.0, 200, 1000, &control);
        assert!(head[0] < head[50]);
        let mut tail = vec![1.0; 100];
        envelope.apply_source(&mut tail, 1, 100.0..200.0, 200, 1000, &control);
        assert!(tail[99] < tail[50]);
    }

    #[test]
    fn output_fade_latches_zero_and_explicit_resume_rearms() {
        let control = FadeControl::new();
        control.configure(true, 50);
        let request = control.request_fade_out().unwrap();
        let mut envelope = FadeEnvelope::default();
        let mut exact = vec![1.0; 50];
        envelope.apply_output(&control, &mut exact, 1, 1000);
        assert_eq!(exact[49], 0.0);
        envelope.publish_acknowledgement(&control);
        assert!(control.is_acknowledged(request.id));
        let mut tail = vec![1.0; 160];
        envelope.apply_output(&control, &mut tail, 1, 1000);
        assert!(tail.iter().all(|sample| *sample == 0.0));
        control.request_resume();
        let mut resumed = vec![1.0; 50];
        envelope.apply_output(&control, &mut resumed, 1, 1000);
        assert_eq!(resumed[0], 0.0);
        assert!(resumed[49] < 1.0);
    }

    #[test]
    fn output_fade_matrix_holds_zero_and_acknowledges_only_at_commit() {
        for rate in [44_100, 48_000] {
            for ms in [50, 250, 500] {
                for channels in [1, 2] {
                    let control = FadeControl::new();
                    control.configure(true, ms);
                    let mut envelope = FadeEnvelope::default();
                    envelope.observe_track(1, 0.0, &control);
                    let request = control.request_fade_out().unwrap();
                    let n = (u64::from(ms) * u64::from(rate)).div_ceil(1000) as usize;
                    let mut output = Vec::new();
                    let mut left = n - 1;
                    while left > 0 {
                        let frames = left.min(511);
                        let mut block = vec![0.5; frames * channels];
                        envelope.apply_output(&control, &mut block, channels, rate);
                        output.extend(block.chunks_exact(channels).map(|frame| frame[0]));
                        envelope.publish_acknowledgement(&control);
                        assert!(
                            !control.is_acknowledged(request.id),
                            "early ack {rate}/{ms}"
                        );
                        left -= frames;
                    }
                    assert!(output.last().unwrap() > &0.0);
                    let mut last = vec![0.5; channels];
                    envelope.apply_output(&control, &mut last, channels, rate);
                    assert_eq!(last, vec![0.0; channels]);
                    assert!(!control.is_acknowledged(request.id));
                    envelope.publish_acknowledgement(&control);
                    assert!(control.is_acknowledged(request.id));
                    for frames in [1, 257, 512, 513] {
                        let mut block = vec![0.5; frames * channels];
                        envelope.apply_output(&control, &mut block, channels, rate);
                        assert!(block.iter().all(|sample| *sample == 0.0));
                    }
                    for (index, sample) in output.into_iter().enumerate() {
                        let expected = 0.5 * (n - index - 1) as f32 / n as f32;
                        assert!((sample - expected).abs() < 1e-6);
                    }
                    control.request_resume();
                    let mut resumed = vec![0.5; (n + 1) * channels];
                    envelope.apply_output(&control, &mut resumed, channels, rate);
                    assert_eq!(resumed[0], 0.0);
                    assert_eq!(resumed[n * channels], 0.5);
                    assert!(
                        resumed
                            .chunks_exact(channels)
                            .map(|frame| frame[0])
                            .collect::<Vec<_>>()
                            .windows(2)
                            .all(|pair| pair[0] <= pair[1])
                    );
                }
            }
        }
    }

    #[test]
    fn resume_supersedes_unobserved_fade_without_a_paused_callback() {
        let control = FadeControl::new();
        control.configure(true, 50);
        let mut envelope = FadeEnvelope::default();
        envelope.observe_track(1, 0.0, &control);
        let request = control.request_fade_out().unwrap();
        control.request_resume();
        let mut block = vec![0.5; 51];
        envelope.apply_output(&control, &mut block, 1, 1000);
        assert_eq!(block[0], 0.0);
        assert_eq!(block[50], 0.5);
        assert!(block.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(!control.is_acknowledged(request.id));
        envelope.publish_acknowledgement(&control);
        assert!(control.is_acknowledged(request.id));
    }

    #[test]
    fn interrupted_resume_and_manual_cancel_continue_from_actual_gain() {
        let control = FadeControl::new();
        control.configure(true, 50);
        let mut envelope = FadeEnvelope::default();
        control.request_resume();
        let mut head = vec![1.0_f32; 20];
        envelope.apply_output(&control, &mut head, 1, 1000);
        let last_gain = head[19];
        assert!(!envelope.manual_transition_ready(&control));
        let mut fading = vec![1.0; 10];
        envelope.apply_output(&control, &mut fading, 1, 1000);
        assert!(fading[0] <= last_gain);
        assert!((fading[0] - last_gain).abs() < 0.02);
        envelope.cancel_manual_transition(&control);
        let mut resumed = vec![1.0; 51];
        envelope.apply_output(&control, &mut resumed, 1, 1000);
        assert_eq!(resumed[0], fading[9]);
        assert_eq!(resumed[50], 1.0);
    }

    #[test]
    fn stale_manual_cancel_preserves_newer_fade_intent() {
        let control = FadeControl::new();
        control.configure(true, 50);
        let mut envelope = FadeEnvelope::default();
        assert!(!envelope.manual_transition_ready(&control));
        control.request_resume();
        let newer = control.request_fade_out().unwrap();
        envelope.cancel_manual_transition(&control);
        let intent = control.intent();
        assert_eq!(intent.id, newer.id);
        assert!(!intent.resume);
        let mut block = vec![1.0; 51];
        envelope.apply_output(&control, &mut block, 1, 1000);
        assert_eq!(block[50], 0.0);
    }

    #[test]
    fn track_generation_releases_hold_but_same_track_reset_does_not() {
        let control = FadeControl::new();
        control.configure(true, 50);
        let mut envelope = FadeEnvelope::default();
        envelope.observe_track(7, 0.0, &control);
        control.request_fade_out().unwrap();
        let mut block = vec![1.0; 50];
        envelope.apply_output(&control, &mut block, 1, 1000);
        envelope.observe_track(7, 500.0, &control);
        block.fill(1.0);
        envelope.apply_output(&control, &mut block, 1, 1000);
        assert!(block.iter().all(|sample| *sample == 0.0));
        envelope.observe_track(8, 0.0, &control);
        block.fill(1.0);
        envelope.apply_output(&control, &mut block, 1, 1000);
        assert!(block.iter().all(|sample| *sample == 1.0));
        envelope.begin_gapless_track(8, 0, &control);
        envelope.observe_track(8, 25.0, &control);
        let mut source = vec![1.0];
        envelope.apply_source(&mut source, 1, 25.0..26.0, 200, 1000, &control);
        assert_eq!(
            source[0], 0.5,
            "next callback must retain the gapless track origin"
        );
    }

    #[test]
    fn source_fade_matrix_uses_each_source_position_once() {
        for rate in [44_100, 48_000] {
            for ms in [50, 250, 500] {
                let control = FadeControl::new();
                control.configure(true, ms);
                let mut envelope = FadeEnvelope::default();
                envelope.observe_track(1, 0.0, &control);
                let n = (u64::from(ms) * u64::from(rate)).div_ceil(1000) as usize;
                let total = n * 4;
                let mut position = 0;
                while position < total {
                    let frames = (total - position).min(511);
                    let mut block = vec![0.5; frames * 2];
                    envelope.apply_source(
                        &mut block,
                        2,
                        position as f64..(position + frames) as f64,
                        total as u64,
                        rate,
                        &control,
                    );
                    for (index, frame) in block.as_chunks::<2>().0.iter().enumerate() {
                        let p = position + index;
                        let expected = 0.5
                            * (p as f64 / n as f64)
                                .min(1.0)
                                .min((total - p) as f64 / n as f64);
                        assert!((frame[0] - expected).abs() < 1e-12);
                        assert_eq!(frame[0], frame[1]);
                    }
                    position += frames;
                }
            }
        }
    }
}
