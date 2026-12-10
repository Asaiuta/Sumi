use super::*;
use crate::config::DEFAULT_CROSSFADE_DURATION_MS;
use crate::player::{
    PreloadClaimPhase, RepeatMode,
    streaming::{
        pcm_window::{PcmWindow, geometry::PcmWindowGeometry},
        rt_view::{
            PendingPreloadIdentity, ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
        },
    },
};

const RATE: u32 = 8_000;
const FADE_FRAMES: usize = (RATE * DEFAULT_CROSSFADE_DURATION_MS / 1_000) as usize;
const TRACK_FRAMES: usize = 3 * FADE_FRAMES;
const OUTGOING: [f64; 2] = [0.6, -0.2];

fn incoming(frame: usize) -> [f64; 2] {
    [0.2 + frame as f64 / TRACK_FRAMES as f64 * 0.4, 0.1]
}

fn track(
    is_local: bool,
    frames: usize,
    sample: impl Fn(usize) -> [f64; 2],
) -> Arc<StreamingRtView> {
    let geometry = PcmWindowGeometry::for_slot_count(2, 1).unwrap();
    let slot_frames = geometry.slot_frames();
    let geometry = PcmWindowGeometry::for_slot_count(2, frames.div_ceil(slot_frames)).unwrap();
    let parts = PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow).unwrap();
    let mut writer = parts.writer;
    for (slot, start) in (0..frames).step_by(slot_frames).enumerate() {
        let pcm: Vec<_> = (start..(start + slot_frames).min(frames))
            .flat_map(&sample)
            .collect();
        let mut writer_slot = writer.try_claim_owned(1, slot as u64, 0).unwrap();
        writer_slot.append_interleaved(&pcm).unwrap();
        writer_slot.publish().unwrap();
    }
    let rt = Arc::new(StreamingRtView::for_source(is_local));
    rt.install_window(Some(parts.window));
    rt.publish_identity(WindowIdentitySnapshot {
        generation: 1,
        epoch: 1,
        active: true,
    });
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: frames as u64,
        decode_state: StreamingDecodeState::EndOfStream,
    });
    rt
}

struct Fixture {
    shared: SharedState,
    active: Arc<StreamingRtView>,
    pending: Arc<StreamingRtView>,
    token: u64,
    scratch: CallbackScratch,
    chain: DspChain,
    loudness: Arc<AtomicLoudnessState>,
}

impl Fixture {
    fn new(pending_local: bool, pending_frames: usize) -> Self {
        let shared = SharedState::new();
        let active = track(true, TRACK_FRAMES, |_| OUTGOING);
        let pending = track(pending_local, pending_frames, incoming);
        shared.loading.load_generation.store(1, Ordering::Release);
        shared.sample_rate.store(u64::from(RATE), Ordering::Release);
        shared.channels.store(2, Ordering::Release);
        shared
            .total_frames
            .store(TRACK_FRAMES as u64, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        shared
            .streaming
            .streaming_active
            .store(true, Ordering::Release);
        shared
            .streaming
            .windowed_streaming_enabled
            .store(true, Ordering::Release);
        shared.crossfade_enabled.store(true, Ordering::Release);
        assert!(shared.publish_windowed_session_rt(Some(Arc::clone(&active))));
        let token = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        pending.publish_pending_preload_identity(PendingPreloadIdentity {
            load_generation: 1,
            preload_generation: token,
            queue_entry_id: Some(9),
        });
        shared
            .preload
            .windowed_pending_rt
            .store(Some(Arc::clone(&pending)));
        shared.set_pending_streaming_format(pending_frames as u64, 2);
        assert!(shared.publish_pending_preload_owner(token));
        let loudness = Arc::new(AtomicLoudnessState::default());
        loudness.set_enabled(false);
        Self {
            shared,
            active,
            pending,
            token,
            scratch: CallbackScratch::new(2),
            chain: DspChain::new(RATE).unwrap(),
            loudness,
        }
    }

    fn render(&mut self, frames: usize) -> Vec<f32> {
        let mut output = vec![0.0; frames * 2];
        assert_no_alloc::assert_no_alloc(|| {
            audio_callback_lockfree(
                &mut output,
                crate::player::CallbackContext {
                    shared: &self.shared,
                    dsp_chain: &mut self.chain,
                    final_noise_shaper: None,
                    loudness_state: &self.loudness,
                    channels: 2,
                    resampler: &mut None,
                    scratch: &mut self.scratch,
                },
            );
        });
        output
    }

    fn seek(&self, frame: usize) {
        self.shared.request_seek_to_frame(frame as u64);
    }
}

#[test]
fn crossfade_mixes_before_dsp_and_promotes_once_at_the_consumed_successor_offset() {
    let mut fixture = Fixture::new(true, TRACK_FRAMES);
    fixture.shared.fade.configure(true, 250);
    let mut rendered = Vec::new();
    while rendered.len() / 2 < TRACK_FRAMES + 19 {
        rendered.extend(fixture.render(509));
    }
    for (position, frame) in rendered.as_chunks::<2>().0.iter().enumerate() {
        let expected = if position < TRACK_FRAMES - FADE_FRAMES {
            let intro = (position as f64 / 2_000.0).min(1.0);
            OUTGOING.map(|sample| intro * sample)
        } else if position < TRACK_FRAMES {
            let position = position - (TRACK_FRAMES - FADE_FRAMES);
            let gain = position as f64 / (FADE_FRAMES - 1) as f64;
            let next = incoming(position);
            [
                OUTGOING[0] * (1.0 - gain) + next[0] * gain,
                OUTGOING[1] * (1.0 - gain) + next[1] * gain,
            ]
        } else {
            incoming(FADE_FRAMES + position - TRACK_FRAMES)
        };
        assert_eq!(
            *frame,
            expected.map(|sample| sample as f32),
            "frame {position}"
        );
    }
    assert_eq!(
        fixture.shared.preload_claim_snapshot(),
        (fixture.token, PreloadClaimPhase::SwappedNatural)
    );
    assert_eq!(
        fixture.shared.position_frames(),
        (rendered.len() / 2 - TRACK_FRAMES + FADE_FRAMES) as u64
    );
    assert!(Arc::ptr_eq(
        fixture
            .shared
            .streaming
            .windowed_session_rt
            .load()
            .as_ref()
            .unwrap(),
        &fixture.pending
    ));
    assert_eq!(
        fixture
            .shared
            .events
            .playback_end_count
            .load(Ordering::Acquire),
        0
    );
}

#[test]
fn crossfade_uses_the_persisted_runtime_duration_setting() {
    let duration_ms = 250_u32;
    let frames = (RATE * duration_ms / 1_000) as usize;
    let mut fixture = Fixture::new(true, TRACK_FRAMES);
    fixture
        .shared
        .crossfade_duration_ms
        .store(u64::from(duration_ms), Ordering::Release);
    fixture.seek(TRACK_FRAMES - frames);

    let output = fixture.render(frames + 1);
    let samples = output.as_chunks::<2>().0;
    assert_eq!(samples[0], OUTGOING.map(|sample| sample as f32));
    assert_eq!(
        samples[frames - 1],
        incoming(frames - 1).map(|sample| sample as f32)
    );
    assert_eq!(
        samples[frames],
        incoming(frames).map(|sample| sample as f32)
    );
    assert_eq!(fixture.shared.position_frames(), (frames + 1) as u64);
    assert_eq!(
        fixture.shared.preload_claim_snapshot(),
        (fixture.token, PreloadClaimPhase::SwappedNatural)
    );
}

#[test]
fn crossfade_falls_back_to_gapless_for_off_remote_or_short_preloads() {
    for (enabled, local, frames) in [
        (false, true, TRACK_FRAMES),
        (true, false, TRACK_FRAMES),
        (true, true, FADE_FRAMES),
    ] {
        let mut fixture = Fixture::new(local, frames);
        fixture
            .shared
            .crossfade_enabled
            .store(enabled, Ordering::Release);
        fixture.seek(TRACK_FRAMES - FADE_FRAMES);
        let tail = fixture.render(FADE_FRAMES + 1);
        assert!(
            tail[..FADE_FRAMES * 2]
                .as_chunks::<2>()
                .0
                .iter()
                .all(|frame| *frame == OUTGOING.map(|sample| sample as f32))
        );
        assert_eq!(
            &tail[FADE_FRAMES * 2..],
            &incoming(0).map(|sample| sample as f32)
        );
        assert_eq!(fixture.shared.position_frames(), 1);
    }
}

#[test]
fn crossfade_cancels_for_seek_and_manual_next() {
    let mut fixture = Fixture::new(true, TRACK_FRAMES);
    fixture.seek(TRACK_FRAMES - FADE_FRAMES);
    let mixed = fixture.render(500);
    assert_ne!(&mixed[998..], &OUTGOING.map(|sample| sample as f32));
    fixture.seek(20);
    assert_eq!(fixture.render(1), OUTGOING.map(|sample| sample as f32));
    assert!(Arc::ptr_eq(
        fixture
            .shared
            .streaming
            .windowed_session_rt
            .load()
            .as_ref()
            .unwrap(),
        &fixture.active
    ));

    fixture.seek(TRACK_FRAMES - FADE_FRAMES);
    let mixed = fixture.render(500);
    assert_ne!(&mixed[998..], &OUTGOING.map(|sample| sample as f32));
    assert!(fixture.shared.arm_manual_promote(fixture.token));
    assert_eq!(fixture.render(1), incoming(0).map(|sample| sample as f32));
    assert_eq!(
        fixture.shared.preload_claim_snapshot(),
        (fixture.token, PreloadClaimPhase::SwappedManual)
    );
    assert_eq!(fixture.shared.position_frames(), 1);
}

#[test]
fn crossfade_discarded_successor_never_promotes_and_outgoing_recovers() {
    let mut fixture = Fixture::new(true, TRACK_FRAMES);
    fixture.seek(TRACK_FRAMES - FADE_FRAMES);
    let _ = fixture.render(500);
    assert!(fixture.shared.withdraw_staged_preload());
    fixture.shared.set_repeat_mode(RepeatMode::One);
    let output = fixture.render(128);
    assert!(output[0] < OUTGOING[0] as f32);
    assert_eq!(&output[254..], &OUTGOING.map(|sample| sample as f32));
    assert!(Arc::ptr_eq(
        fixture
            .shared
            .streaming
            .windowed_session_rt
            .load()
            .as_ref()
            .unwrap(),
        &fixture.active
    ));
}
