use super::*;
use crate::player::streaming::rt_view::StreamingDecodeState;

#[test]
fn radio_preload_gate_stays_quiet_until_normal_queue_playback_resumes() {
    let shared = prepare_playing_shared(100_000, TEST_CHANNELS);
    shared
        .preload
        .queue_preload_disabled
        .store(true, Ordering::Release);
    for current in [90_000, 95_000, 99_000] {
        request_gapless_preload_if_needed(&shared, 100_000, current);
        assert!(!shared.preload.needs_preload.load(Ordering::Acquire));
    }
    shared
        .preload
        .queue_preload_disabled
        .store(false, Ordering::Release);
    request_gapless_preload_if_needed(&shared, 100_000, 99_000);
    assert!(shared.preload.needs_preload.load(Ordering::Acquire));
}

#[test]
fn failed_preload_suppresses_retries_only_for_its_load_generation() {
    let shared = prepare_playing_shared(100_000, TEST_CHANNELS);
    shared.loading.load_generation.store(4, Ordering::Release);
    let failed_generation = shared.begin_preload("failed.wav".into(), Some(17)).unwrap();
    shared.report_preload_failure(4, failed_generation, Some(17));

    request_gapless_preload_if_needed(&shared, 100_000, 90_000);
    assert!(!shared.preload.needs_preload.load(Ordering::Acquire));

    assert!(crate::player::gapless::GaplessManager::cancel_preload(
        &shared
    ));
    let _new_generation = shared.begin_preload("next.wav".into(), Some(18)).unwrap();
    request_gapless_preload_if_needed(&shared, 100_000, 90_000);
    assert!(shared.preload.needs_preload.load(Ordering::Acquire));

    shared.loading.load_generation.store(5, Ordering::Release);
    shared.preload.needs_preload.store(false, Ordering::Release);
    request_gapless_preload_if_needed(&shared, 100_000, 90_000);
    assert!(shared.preload.needs_preload.load(Ordering::Acquire));
}

#[test]
fn v_gapless_swap_consumes_pending_rt_and_resets_position() {
    use crate::player::streaming::pcm_window::{PcmWindow, geometry::PcmWindowGeometry};
    use crate::player::streaming::rt_view::{
        ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
    };

    let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");

    // Active session at EOF.
    let active_parts =
        PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow).expect("active window");
    let mut active_writer = active_parts.writer;
    let mut active_slot = active_writer
        .try_claim_owned(1, 0, 0)
        .expect("active claim");
    active_slot
        .append_interleaved(&vec![0.5; geometry.slot_samples()])
        .expect("append");
    active_slot.publish().expect("publish");
    let active_rt = Arc::new(StreamingRtView::new());
    active_rt.install_window(Some(active_parts.window));
    active_rt.publish_identity(WindowIdentitySnapshot {
        generation: 1,
        epoch: 1,
        active: true,
    });
    active_rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: geometry.slot_frames() as u64,
        decode_state: StreamingDecodeState::EndOfStream,
    });

    // Pending preloaded session, Ready.
    let pending_parts = PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow)
        .expect("pending window");
    let mut pending_writer = pending_parts.writer;
    let mut pending_slot = pending_writer
        .try_claim_owned(1, 0, 0)
        .expect("pending claim");
    pending_slot
        .append_interleaved(&vec![0.25; geometry.slot_samples()])
        .expect("pending append");
    pending_slot.publish().expect("pending publish");
    let pending_rt = Arc::new(StreamingRtView::new());
    pending_rt.install_window(Some(pending_parts.window));
    pending_rt.publish_identity(WindowIdentitySnapshot {
        generation: 1,
        epoch: 1,
        active: true,
    });
    pending_rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: geometry.slot_frames() as u64,
        decode_state: StreamingDecodeState::Ready,
    });

    let shared = SharedState::new();
    shared.begin_preload("next.wav".into(), Some(9)).unwrap();
    pending_rt.publish_pending_preload_identity(
        crate::player::streaming::rt_view::PendingPreloadIdentity {
            load_generation: 1,
            preload_generation: shared.preload_generation(),
            queue_entry_id: Some(9),
        },
    );
    shared.loading.load_generation.store(1, Ordering::Release);
    shared
        .streaming
        .streaming_active
        .store(true, Ordering::Release);
    shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    shared.publish_windowed_session_rt(Some(Arc::clone(&active_rt)));
    shared
        .preload
        .windowed_pending_rt
        .store(Some(Arc::clone(&pending_rt)));
    assert!(shared.publish_pending_preload_owner(shared.preload_generation()));
    shared
        .preload
        .streaming_pending_total_frames
        .store(2_000, Ordering::Release);
    shared
        .preload
        .streaming_pending_channels
        .store(2, Ordering::Release);
    shared.total_frames.store(500, Ordering::Release);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(geometry.slot_frames() as u64, Ordering::Release);
    shared.state.store(PlayerState::Playing);

    let mut scratch = CallbackScratch::new(2);
    let mut chain = DspChain::with_capacity(0, 44_100).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    let mut current_pos = geometry.slot_frames();

    // The same callback renders the next track without inserting silence.
    let mut swap_frame = [1.0; 8];
    let written = assert_no_alloc::assert_no_alloc(|| {
        render_audio_output(
            &mut swap_frame,
            crate::player::callback::RenderContext {
                shared: &shared,
                dsp_chain: &mut chain,
                loudness_state: &loudness,
                channels: 2,
                resampler: &mut None,
                scratch: &mut scratch,
                output_path: OutputPath::Direct,
                current_pos: &mut current_pos,
                observed_seek_serial: 0,
                streaming: true,
            },
        )
    });
    assert_eq!(written, 8);
    assert!(swap_frame.iter().all(|s| (*s - 0.25).abs() < 0.000_1));
    assert!(
        shared
            .preload
            .streaming_swap_requested
            .load(Ordering::Acquire)
    );
    assert!(!shared.pending_preload_is_installed());
    assert!(shared.preload.windowed_pending_rt.load_full().is_none());
    assert!(
        Arc::ptr_eq(
            shared
                .streaming
                .windowed_session_rt
                .load_full()
                .as_ref()
                .unwrap(),
            &pending_rt
        ),
        "pending RT must be promoted to the active slot"
    );
    assert_eq!(shared.total_frames.load(Ordering::Acquire), 2_000);
    assert_eq!(
        shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Acquire),
        4
    );
    assert!(shared.gapless_swap_pending());
    // A cancel landing after the swap leaves the promoted identity for the
    // post-swap publication.
    crate::player::gapless::GaplessManager::cancel_preload(&shared);
    assert!(shared.gapless_swap_pending());
    assert_eq!(
        shared.preload.pending_file_path.read().as_deref(),
        Some("next.wav")
    );
    assert_eq!(shared.pending_queue_entry_id(), Some(9));

    // Next callback renders from the swapped-in pending window at frame 4.
    shared
        .preload
        .streaming_swap_requested
        .store(false, Ordering::Release);
    let mut next_output = [0.0; 8];
    let mut next_pos = 4;
    let second_written = assert_no_alloc::assert_no_alloc(|| {
        render_audio_output(
            &mut next_output,
            crate::player::callback::RenderContext {
                shared: &shared,
                dsp_chain: &mut chain,
                loudness_state: &loudness,
                channels: 2,
                resampler: &mut None,
                scratch: &mut scratch,
                output_path: OutputPath::Direct,
                current_pos: &mut next_pos,
                observed_seek_serial: 0,
                streaming: true,
            },
        )
    });
    assert_eq!(second_written, 8);
    assert!(next_output.iter().all(|s| (*s - 0.25).abs() < 0.000_1));
    assert_eq!(next_pos, 8);
    assert!(shared.streaming.streaming_active.load(Ordering::Acquire));
}

struct ManualPromotionFixture {
    shared: SharedState,
    pending: Arc<StreamingRtView>,
    active_end: u64,
}

fn arm_manual_promotion(active_decode_state: StreamingDecodeState) -> ManualPromotionFixture {
    use crate::player::streaming::pcm_window::{PcmWindow, geometry::PcmWindowGeometry};
    use crate::player::streaming::rt_view::{ProducerSnapshot, WindowIdentitySnapshot};

    let geometry = PcmWindowGeometry::for_slot_count(2, 2).expect("geometry");
    let active_end = geometry.slot_frames() as u64;
    let ready_window = |sample, decode_state| {
        let parts =
            PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow).expect("window");
        let mut writer = parts.writer;
        let mut slot = writer.try_claim_owned(1, 0, 0).expect("claim");
        slot.append_interleaved(&vec![sample; geometry.slot_samples()])
            .expect("append");
        slot.publish().expect("publish");
        let rt = Arc::new(StreamingRtView::new());
        rt.install_window(Some(parts.window));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: active_end,
            decode_state,
        });
        rt
    };

    let active_rt = ready_window(0.5, active_decode_state);
    let pending_rt = ready_window(0.25, StreamingDecodeState::Ready);

    let shared = SharedState::new();
    shared.loading.load_generation.store(1, Ordering::Release);
    let preload_token = shared.begin_preload("next.wav".into(), None).unwrap();
    pending_rt.publish_pending_preload_identity(
        crate::player::streaming::rt_view::PendingPreloadIdentity {
            load_generation: 1,
            preload_generation: 1,
            queue_entry_id: None,
        },
    );
    shared
        .streaming
        .streaming_active
        .store(true, Ordering::Release);
    shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    shared.publish_windowed_session_rt(Some(active_rt));
    shared
        .preload
        .windowed_pending_rt
        .store(Some(Arc::clone(&pending_rt)));
    assert!(shared.publish_pending_preload_owner(shared.preload_generation()));
    shared
        .preload
        .streaming_pending_total_frames
        .store(4_000, Ordering::Release);
    shared
        .preload
        .streaming_pending_channels
        .store(2, Ordering::Release);
    shared.total_frames.store(9_000, Ordering::Release);
    shared.state.store(PlayerState::Playing);
    assert!(shared.arm_manual_promote(preload_token));
    ManualPromotionFixture {
        shared,
        pending: pending_rt,
        active_end,
    }
}

#[test]
fn manual_promote_swaps_mid_track_and_consumes_the_request() {
    let ManualPromotionFixture {
        shared, pending, ..
    } = arm_manual_promotion(StreamingDecodeState::Ready);
    let mut scratch = CallbackScratch::new(2);
    let mut chain = DspChain::with_capacity(0, 44_100).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    let mut current_pos = 0;

    let mut frame = [0.0; 8];
    let written = assert_no_alloc::assert_no_alloc(|| {
        render_audio_output(
            &mut frame,
            crate::player::callback::RenderContext {
                shared: &shared,
                dsp_chain: &mut chain,
                loudness_state: &loudness,
                channels: 2,
                resampler: &mut None,
                scratch: &mut scratch,
                output_path: OutputPath::Direct,
                current_pos: &mut current_pos,
                observed_seek_serial: 0,
                streaming: true,
            },
        )
    });

    // The swap happened and the promoted window is what rendered.
    assert_eq!(written, 8);
    assert!(
        frame.iter().all(|sample| (*sample - 0.25).abs() < 0.000_1),
        "promoted track must render, got {:?}",
        frame
    );
    assert_eq!(
        shared.preload_claim_snapshot().1,
        crate::player::PreloadClaimPhase::SwappedManual
    );
    assert!(Arc::ptr_eq(
        shared
            .streaming
            .windowed_session_rt
            .load_full()
            .as_ref()
            .unwrap(),
        &pending
    ));
    assert_eq!(shared.total_frames.load(Ordering::Acquire), 4_000);
    assert!(
        shared
            .preload
            .streaming_swap_requested
            .load(Ordering::Acquire)
    );

    // A later callback must not swap a second time: there is nothing pending.
    shared
        .preload
        .streaming_swap_requested
        .store(false, Ordering::Release);
    let mut next_frame = [0.0; 8];
    let mut next_pos = current_pos;
    render_audio_output(
        &mut next_frame,
        crate::player::callback::RenderContext {
            shared: &shared,
            dsp_chain: &mut chain,
            loudness_state: &loudness,
            channels: 2,
            resampler: &mut None,
            scratch: &mut scratch,
            output_path: OutputPath::Direct,
            current_pos: &mut next_pos,
            observed_seek_serial: 0,
            streaming: true,
        },
    );
    assert!(
        next_frame
            .iter()
            .all(|sample| (*sample - 0.25).abs() < 0.000_1)
    );
    assert_eq!(
        shared.preload_claim_snapshot().1,
        crate::player::PreloadClaimPhase::SwappedManual
    );
}

#[test]
fn manual_promotion_at_eof_waits_for_the_output_fade() {
    const SAMPLE_RATE: u32 = 44_100;
    const FADE_MS: u32 = 50;
    const CHANNELS: usize = 2;
    const BLOCK_FRAMES: usize = 256;
    let ManualPromotionFixture {
        shared, active_end, ..
    } = arm_manual_promotion(StreamingDecodeState::EndOfStream);
    shared.total_frames.store(active_end, Ordering::Release);
    shared
        .sample_rate
        .store(u64::from(SAMPLE_RATE), Ordering::Release);
    shared.channels.store(CHANNELS as u64, Ordering::Release);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(active_end - 1, Ordering::Release);
    shared.fade.configure(true, FADE_MS);

    let mut scratch = CallbackScratch::new(CHANNELS);
    let mut chain = DspChain::with_capacity(0, SAMPLE_RATE).unwrap();
    let loudness = Arc::new(AtomicLoudnessState::default());
    let mut output = [0.0; BLOCK_FRAMES * CHANNELS];
    let mut render_block = || {
        super::super::audio_callback_lockfree(
            &mut output,
            crate::player::CallbackContext {
                shared: &shared,
                dsp_chain: &mut chain,
                final_noise_shaper: None,
                loudness_state: &loudness,
                channels: CHANNELS,
                resampler: &mut None,
                scratch: &mut scratch,
            },
        );
    };
    let fade_frames = (SAMPLE_RATE as usize * FADE_MS as usize).div_ceil(1000);
    for _ in 0..fade_frames.div_ceil(BLOCK_FRAMES) {
        assert_no_alloc::assert_no_alloc(&mut render_block);
        assert_eq!(shared.state.load(), PlayerState::Playing);
        assert!(shared.manual_promotion_pending());
        assert_eq!(shared.events.playback_end_count.load(Ordering::Acquire), 0);
    }
    assert!(!shared.fade.has_pending_fade_out());
    assert_no_alloc::assert_no_alloc(render_block);
    assert_eq!(
        shared.preload_claim_snapshot().1,
        crate::player::PreloadClaimPhase::SwappedManual
    );
    assert_eq!(shared.state.load(), PlayerState::Playing);
    assert_eq!(shared.events.playback_end_count.load(Ordering::Acquire), 0);
}

#[test]
fn manual_promote_without_a_pending_slot_reports_abandoned() {
    let shared = SharedState::new();
    shared.loading.load_generation.store(1, Ordering::Release);
    shared
        .streaming
        .streaming_active
        .store(true, Ordering::Release);
    shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    shared.state.store(PlayerState::Playing);
    let token = shared
        .begin_preload("missing-pending.wav".into(), None)
        .unwrap();
    assert!(shared.arm_manual_promote(token));
    assert!(shared.publish_pending_preload_owner(token));

    let mut scratch = CallbackScratch::new(2);
    let mut chain = DspChain::with_capacity(0, 44_100).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    let mut current_pos = 0;
    let mut frame = [0.0; 8];
    render_audio_output(
        &mut frame,
        crate::player::callback::RenderContext {
            shared: &shared,
            dsp_chain: &mut chain,
            loudness_state: &loudness,
            channels: 2,
            resampler: &mut None,
            scratch: &mut scratch,
            output_path: OutputPath::Direct,
            current_pos: &mut current_pos,
            observed_seek_serial: 0,
            streaming: true,
        },
    );

    assert_eq!(
        shared.preload_claim_snapshot().1,
        crate::player::PreloadClaimPhase::Cancelled
    );
}

#[test]
fn v_gapless_swap_ignores_stale_pending_generation() {
    use crate::player::streaming::pcm_window::{PcmWindow, geometry::PcmWindowGeometry};
    use crate::player::streaming::rt_view::{
        ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
    };

    let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");
    let active_parts =
        PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow).expect("active window");
    let mut active_writer = active_parts.writer;
    let mut active_slot = active_writer
        .try_claim_owned(1, 0, 0)
        .expect("active claim");
    active_slot
        .append_interleaved(&vec![0.5; geometry.slot_samples()])
        .expect("append");
    active_slot.publish().expect("publish");
    let active_rt = Arc::new(StreamingRtView::new());
    active_rt.install_window(Some(active_parts.window));
    active_rt.publish_identity(WindowIdentitySnapshot {
        generation: 1,
        epoch: 1,
        active: true,
    });
    active_rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: geometry.slot_frames() as u64,
        decode_state: StreamingDecodeState::EndOfStream,
    });

    let pending_parts = PcmWindow::create(geometry, 2, 0, DecodedMemoryOwner::ActiveWindow)
        .expect("pending window");
    let mut pending_writer = pending_parts.writer;
    let mut pending_slot = pending_writer
        .try_claim_owned(2, 0, 0)
        .expect("pending claim");
    pending_slot
        .append_interleaved(&vec![0.25; geometry.slot_samples()])
        .expect("append");
    pending_slot.publish().expect("publish");
    let pending_rt = Arc::new(StreamingRtView::new());
    pending_rt.install_window(Some(pending_parts.window));
    pending_rt.publish_identity(WindowIdentitySnapshot {
        generation: 1,
        epoch: 1,
        active: true,
    });
    pending_rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: geometry.slot_frames() as u64,
        decode_state: StreamingDecodeState::Ready,
    });

    let shared = SharedState::new();
    shared.loading.load_generation.store(2, Ordering::Release); // track changed
    let preload_token = shared.begin_preload("next.wav".into(), None).unwrap();
    shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    pending_rt.publish_pending_preload_identity(
        crate::player::streaming::rt_view::PendingPreloadIdentity {
            load_generation: 1,
            preload_generation: preload_token,
            queue_entry_id: None,
        },
    );
    shared.publish_windowed_session_rt(Some(Arc::clone(&active_rt)));
    shared
        .preload
        .windowed_pending_rt
        .store(Some(Arc::clone(&pending_rt)));
    assert!(shared.publish_pending_preload_owner(preload_token));
    shared
        .preload
        .streaming_pending_total_frames
        .store(2_000, Ordering::Release);
    shared
        .preload
        .streaming_pending_channels
        .store(2, Ordering::Release);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(geometry.slot_frames() as u64, Ordering::Release);
    shared.state.store(PlayerState::Playing);

    let mut scratch = CallbackScratch::new(2);
    let mut chain = DspChain::with_capacity(0, 44_100).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    let mut current_pos = geometry.slot_frames();
    let mut output = [1.0; 8];
    let written = render_audio_output(
        &mut output,
        crate::player::callback::RenderContext {
            shared: &shared,
            dsp_chain: &mut chain,
            loudness_state: &loudness,
            channels: 2,
            resampler: &mut None,
            scratch: &mut scratch,
            output_path: OutputPath::Direct,
            current_pos: &mut current_pos,
            observed_seek_serial: 0,
            streaming: true,
        },
    );
    assert_eq!(written, 0); // EOF path: no frames rendered
    assert_eq!(output, [0.0; 8]);
    // Stale pending stays owned until the control thread reaps it.
    assert!(
        !shared
            .preload
            .streaming_swap_requested
            .load(Ordering::Acquire)
    );
    assert!(shared.preload.windowed_pending_rt.load_full().is_some());
    assert_eq!(
        shared
            .preload
            .streaming_pending_abandon_generation
            .load(Ordering::Acquire),
        1
    );
    assert!(!Arc::ptr_eq(
        shared
            .streaming
            .windowed_session_rt
            .load_full()
            .as_ref()
            .unwrap(),
        &pending_rt
    ));
    assert_eq!(shared.state.load(), PlayerState::Stopped);
}

#[test]
fn obsolete_gapless_promotion_preserves_new_active_track() {
    use crate::player::streaming::rt_view::{ProducerSnapshot, StreamingDecodeState};
    let shared = SharedState::new();
    let old = Arc::new(StreamingRtView::new());
    let next = Arc::new(StreamingRtView::new());
    let pending = Arc::new(StreamingRtView::new());
    shared.loading.load_generation.store(1, Ordering::Release);
    shared.begin_preload("pending.wav".into(), None).unwrap();
    pending.publish_pending_preload_identity(
        crate::player::streaming::rt_view::PendingPreloadIdentity {
            load_generation: 1,
            preload_generation: 1,
            queue_entry_id: None,
        },
    );
    pending.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: 1024,
        decode_state: StreamingDecodeState::Ready,
    });
    shared.preload.windowed_pending_rt.store(Some(pending));
    assert!(shared.publish_pending_preload_owner(shared.preload_generation()));
    // Model a control-thread load replacing the active session after the
    // callback took its old RT guard but before it reached the boundary.
    shared.publish_windowed_session_rt(Some(Arc::clone(&next)));
    shared.state.store(PlayerState::Playing);
    shared.total_frames.store(9000, Ordering::Release);
    let mut scratch = CallbackScratch::new(2);
    let transition =
        scratch
            .transition
            .gapless
            .activate(&shared, &mut scratch.source, &old, Promotion::Natural);
    assert_eq!(transition, GaplessTransition::Obsolete);
    assert!(Arc::ptr_eq(
        shared
            .streaming
            .windowed_session_rt
            .load()
            .as_ref()
            .unwrap(),
        &next
    ));
    assert_eq!(shared.state.load(), PlayerState::Playing);
    assert_eq!(shared.total_frames.load(Ordering::Acquire), 9000);
    assert_eq!(shared.events.playback_end_count.load(Ordering::Acquire), 0);
    assert_eq!(
        shared.events.event_flags.load(Ordering::Acquire) & EVENT_TRACK_EOF,
        0
    );
    assert!(
        !shared
            .preload
            .streaming_swap_requested
            .load(Ordering::Acquire)
    );
}

#[test]
fn stale_windowed_preload_failure_does_not_suppress_or_requeue_new_successor() {
    use crate::player::streaming::rt_view::{
        PendingPreloadIdentity, ProducerSnapshot, StreamingDecodeState,
    };

    let shared = SharedState::new();
    shared.loading.load_generation.store(4, Ordering::Release);
    let stale_generation = shared.begin_preload("old.wav".into(), Some(17)).unwrap();
    assert!(crate::player::gapless::GaplessManager::cancel_preload(
        &shared
    ));
    let current_generation = shared.begin_preload("new.wav".into(), Some(18)).unwrap();
    shared.set_pending_queue_entry_id(Some(18));
    let old_pending = Arc::new(StreamingRtView::new());
    old_pending.publish_pending_preload_identity(PendingPreloadIdentity {
        load_generation: 4,
        preload_generation: stale_generation,
        queue_entry_id: Some(17),
    });
    old_pending.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: 0,
        decode_state: StreamingDecodeState::Failed,
    });
    shared
        .preload
        .windowed_pending_rt
        .store(Some(Arc::clone(&old_pending)));

    let mut scratch = CallbackScratch::new(2);
    let transition = scratch.transition.gapless.activate(
        &shared,
        &mut scratch.source,
        &Arc::new(StreamingRtView::new()),
        Promotion::Natural,
    );

    assert_eq!(transition, GaplessTransition::Unavailable);
    assert_eq!(
        scratch.transition.gapless.pending_abandon_generation(),
        stale_generation
    );
    assert!(!shared.preload_failed_for_load(4));
    assert_eq!(shared.failed_preload_entry_for_load(4), None);
    assert!(shared.lock_preload_publication(stale_generation).is_none());
    assert_eq!(shared.preload_generation(), current_generation);
    assert_eq!(
        shared.preload_claim_snapshot().1,
        crate::player::PreloadClaimPhase::Staged
    );
    assert!(Arc::ptr_eq(
        shared.preload.windowed_pending_rt.load().as_ref().unwrap(),
        &old_pending
    ));
}

#[test]
fn gapless_boundary_preserves_a_later_user_seek() {
    let shared = SharedState::new();
    let boundary = shared.begin_gapless_track(0, || shared.request_seek_to_frame(123));
    assert!(!publish_callback_position(&shared, 4, boundary));
    assert_eq!(shared.position_frames(), 123);
    let (user, consumed) = shared.playback_clock.consume_pending_seek();
    assert!(user > boundary && consumed);
    assert_eq!(shared.position_frames(), 123);
}

#[test]
fn windowed_gapless_keeps_tail_and_head_in_same_shaped_callback() {
    let shared = SharedState::new();
    let active_samples = vec![0.5; 4096 * 2];
    install_test_stream(&shared, &active_samples, 2, 44_100);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(4094, Ordering::Release);

    let pending_source = SharedState::new();
    install_test_stream(&pending_source, &[0.25; 16], 2, 44_100);
    let pending = pending_source
        .streaming
        .windowed_session_rt
        .load_full()
        .expect("pending PCM window");
    let preload_generation = shared
        .begin_preload("next.wav".into(), None)
        .expect("begin preload");
    let _publication = shared
        .lock_preload_publication(preload_generation)
        .expect("preload publication");
    pending.publish_pending_preload_identity(
        crate::player::streaming::rt_view::PendingPreloadIdentity {
            load_generation: shared.loading.load_generation.load(Ordering::Acquire),
            preload_generation,
            queue_entry_id: None,
        },
    );
    shared
        .preload
        .streaming_pending_total_frames
        .store(8, Ordering::Release);
    shared
        .preload
        .streaming_pending_channels
        .store(2, Ordering::Release);
    shared.preload.windowed_pending_rt.store(Some(pending));
    assert!(shared.publish_pending_preload_owner(shared.preload_generation()));
    let loudness = Arc::new(AtomicLoudnessState::default());
    let mut chain = DspChain::with_capacity(0, 44100).unwrap();
    let params = Arc::new(AtomicNoiseShaperParams::new());
    params.set_enabled(true);
    params.set_bits(16);
    let mut shaper = FinalNoiseShaper::new(2, 44100, params).unwrap();

    let mut scratch = CallbackScratch::new(2);
    scratch.output.prepare(8, OutputPath::ShaperOnly);
    let mut output = [0.; 8];
    assert_no_alloc::assert_no_alloc(|| {
        audio_callback_lockfree(
            &mut output,
            crate::player::CallbackContext {
                shared: &shared,
                dsp_chain: &mut chain,
                final_noise_shaper: Some(&mut shaper),
                loudness_state: &loudness,
                channels: 2,
                resampler: &mut None,
                scratch: &mut scratch,
            },
        )
    });
    assert!(output[..4].iter().all(|value| (*value - 0.5).abs() < 0.001));
    assert!(
        output[4..]
            .iter()
            .all(|value| (*value - 0.25).abs() < 0.001)
    );
    assert_eq!(shared.position_frames(), 2);
    assert!(!shared.preload.dsp_reset_pending.load(Ordering::Acquire));
}

#[test]
fn pending_open_waits_at_eof_and_source_seek_does_not_end_track() {
    use crate::player::streaming::rt_view::{
        ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
    };
    let shared = SharedState::new();
    let rt = Arc::new(StreamingRtView::new());
    rt.publish_identity(WindowIdentitySnapshot {
        generation: 1,
        epoch: 1,
        active: false,
    });
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: 0,
        decode_state: StreamingDecodeState::EndOfStream,
    });
    shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    shared.publish_windowed_session_rt(Some(rt.clone()));
    shared.state.store(PlayerState::Playing);
    let mut chain = DspChain::with_capacity(0, 44100).unwrap();
    let loudness = Arc::new(AtomicLoudnessState::default());
    let mut scratch = CallbackScratch::new(2);
    let mut output = [1.; 8];
    let mut position = 0;
    render_audio_output(
        &mut output,
        crate::player::callback::RenderContext {
            shared: &shared,
            dsp_chain: &mut chain,
            loudness_state: &loudness,
            channels: 2,
            resampler: &mut None,
            scratch: &mut scratch,
            output_path: OutputPath::Direct,
            current_pos: &mut position,
            observed_seek_serial: 0,
            streaming: true,
        },
    );
    assert_eq!(shared.state.load(), PlayerState::Playing);
    assert_eq!(shared.events.playback_end_count.load(Ordering::Acquire), 0);
    rt.publish_identity(WindowIdentitySnapshot {
        generation: 1,
        epoch: 1,
        active: true,
    });
    shared.begin_preload("next.wav".into(), None).unwrap();
    render_audio_output(
        &mut output,
        crate::player::callback::RenderContext {
            shared: &shared,
            dsp_chain: &mut chain,
            loudness_state: &loudness,
            channels: 2,
            resampler: &mut None,
            scratch: &mut scratch,
            output_path: OutputPath::Direct,
            current_pos: &mut position,
            observed_seek_serial: 0,
            streaming: true,
        },
    );
    assert_eq!(shared.state.load(), PlayerState::Playing);
    assert_eq!(shared.events.playback_end_count.load(Ordering::Acquire), 0);
}
