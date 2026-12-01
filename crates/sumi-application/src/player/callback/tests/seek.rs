use super::*;

#[test]
fn seek_slot_request_wins_over_concurrent_callback_position_publish() {
    // Deterministic M1 interleaving: the callback read the slot serial at
    // the top of its invocation, a seek request lands mid-render, and the
    // callback then tries to publish an incremented position derived from
    // its stale pre-seek read. The serial re-check must refuse the publish
    // and applies the pending seek target on the callback side.
    let shared = SharedState::new();
    shared
        .playback_clock
        .callback
        .position_frames
        .store(1_000, Ordering::Relaxed);
    let observed_serial = consume_pending_seek_slot(&shared);

    // Seek from another thread, after the callback's top-of-invocation read.
    shared.request_seek_to_frame(44_100);

    // Callback-derived publish computed from the stale pre-seek position.
    let published = publish_callback_position(&shared, 1_000 + 512, observed_serial);

    assert!(
        !published,
        "a publish after a fresh seek request must be refused"
    );
    assert_eq!(
        shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Relaxed),
        44_100,
        "the seek target must never be overwritten by a stale callback position"
    );

    // The next invocation consumes the seek and publishes from the target.
    let next_serial = consume_pending_seek_slot(&shared);
    assert_ne!(next_serial, observed_serial);
    assert_eq!(
        shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Relaxed),
        44_100
    );
    assert!(publish_callback_position(
        &shared,
        44_100 + 512,
        next_serial
    ));
    assert_eq!(
        shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Relaxed),
        44_100 + 512
    );
}

#[test]
fn seek_slot_request_wins_if_it_lands_between_publish_check_and_store() {
    // Even after the pre-store serial check passes, a requester can land in
    // the tiny window before the callback stores its stale position. The
    // post-store check must repair that overwrite immediately.
    let shared = SharedState::new();
    shared
        .playback_clock
        .callback
        .position_frames
        .store(1_000, Ordering::Relaxed);
    let observed_serial = consume_pending_seek_slot(&shared);

    let published =
        publish_callback_position_after_precheck(&shared, 1_000 + 512, observed_serial, || {
            shared.request_seek_to_frame(44_100)
        });

    assert!(
        !published,
        "a publish raced by a fresh seek request must be refused"
    );
    assert_eq!(
        shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Relaxed),
        44_100,
        "the post-store serial check must immediately restore the seek target"
    );
}

#[test]
fn seek_slot_consumption_requests_dsp_reset_and_repairs_position() {
    let shared = SharedState::new();
    shared.request_seek_to_frame(22_050);
    // Simulate a position from an earlier callback. The control request only
    // publishes a target; consumption must move the callback-owned position.
    shared
        .playback_clock
        .callback
        .position_frames
        .store(9_999, Ordering::Relaxed);

    let serial = consume_pending_seek_slot(&shared);

    assert_eq!(
        serial,
        shared
            .playback_clock
            .callback
            .seek_slot_consumed_serial
            .load(Ordering::Acquire)
    );
    assert_eq!(
        shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Relaxed),
        22_050,
        "consumption must replace the old callback position with the seek target"
    );
    assert!(
        shared.preload.dsp_reset_pending.load(Ordering::Acquire),
        "m3: seek consumption must schedule a DSP/resampler state reset"
    );

    // Same serial again is a no-op (no repeated reset or position rewrite).
    shared
        .preload
        .dsp_reset_pending
        .store(false, Ordering::Release);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(23_000, Ordering::Relaxed);
    let repeat_serial = consume_pending_seek_slot(&shared);
    assert_eq!(repeat_serial, serial);
    assert_eq!(
        shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Relaxed),
        23_000
    );
    assert!(!shared.preload.dsp_reset_pending.load(Ordering::Acquire));
}

#[test]
fn callback_renders_from_seek_slot_target_after_request() {
    let shared = SharedState::new();
    // Every source sample identifies its position, including the channel.
    // Keep the original f64 PCM: expected device samples are rounded once at
    // the output boundary, not recomputed with f32 intermediate arithmetic.
    let samples = (0..TEST_FRAMES * TEST_CHANNELS)
        .map(|sample| sample as f64 / (TEST_FRAMES * TEST_CHANNELS + 1) as f64 - 0.5)
        .collect::<Vec<_>>();
    install_test_stream(&shared, &samples, TEST_CHANNELS, TEST_SAMPLE_RATE);
    let mut chain = DspChain::new(TEST_SAMPLE_RATE).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    loudness.set_enabled(false);
    let (tx, _rx) = crossbeam::channel::bounded(16);
    let mut resampler: Option<StreamingResampler> = None;
    let mut scratch = CallbackScratch::new(TEST_CHANNELS);
    let out_frames = 256;
    let mut out = vec![0.0f32; out_frames * TEST_CHANNELS];

    audio_callback_lockfree(
        &mut out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: None,
            loudness_state: &loudness,
            spectrum_tx: &tx,
            channels: TEST_CHANNELS,
            resampler: &mut resampler,
            scratch: &mut scratch,
        },
    );
    assert_eq!(
        shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Relaxed),
        out_frames as u64
    );

    // Repeated backward/forward seeks also cover the first frame and a block
    // ending exactly at EOF. Assert every output bit, not only the first sample.
    for target_frame in [64u64, 193, 17, 256, 0] {
        shared.request_seek_to_frame(target_frame);
        assert_no_alloc::assert_no_alloc(|| {
            audio_callback_lockfree(
                &mut out,
                crate::player::CallbackContext {
                    shared: &shared,
                    dsp_chain: &mut chain,
                    final_noise_shaper: None,
                    loudness_state: &loudness,
                    spectrum_tx: &tx,
                    channels: TEST_CHANNELS,
                    resampler: &mut resampler,
                    scratch: &mut scratch,
                },
            );
        });

        assert_eq!(
            shared.position_frames(),
            target_frame + out_frames as u64,
            "the callback must resume rendering from the seek target"
        );
        let start = target_frame as usize * TEST_CHANNELS;
        for (index, (actual, source)) in out
            .iter()
            .zip(&samples[start..start + out.len()])
            .enumerate()
        {
            assert_eq!(
                actual.to_bits(),
                (*source as f32).to_bits(),
                "seek {target_frame}, output sample {index} must match source PCM exactly"
            );
        }
        assert!(
            !shared.preload.dsp_reset_pending.load(Ordering::Acquire),
            "the reset scheduled by consumption is applied within the same invocation"
        );
    }
}

#[test]
fn seek_slot_stress_interleaved_requests_converge_to_last_target() {
    // Bounded secondary stress: a writer thread issues slot seeks while a
    // simulated callback follows the consume/publish protocol. The final
    // consume must land on the last requested target — under the old
    // bare-store protocol a request could be silently lost to a stale
    // callback store instead.
    const ITERS: u64 = 5_000;
    const STEP: u64 = 1_000;
    let shared = Arc::new(SharedState::new());
    let writer_shared = Arc::clone(&shared);
    let writer = std::thread::spawn(move || {
        for i in 1..=ITERS {
            writer_shared.request_seek_to_frame(i * STEP);
        }
    });

    let mut done = false;
    while !done {
        done = writer.is_finished();
        let serial = consume_pending_seek_slot(&shared);
        let pos = shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Relaxed);
        // A concurrent seek can supersede this callback position before it is
        // published. The next loop consumes the newer request.
        if !publish_callback_position(&shared, pos + 128, serial) {
            std::hint::spin_loop();
        }
    }
    writer.join().expect("writer thread must not panic");

    consume_pending_seek_slot(&shared);
    let final_target = ITERS * STEP;
    assert_eq!(
        shared
            .playback_clock
            .requested
            .seek_slot_target_frames
            .load(Ordering::Acquire),
        final_target
    );
    assert!(
        shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Relaxed)
            >= final_target,
        "the last seek must never be lost to a stale callback position store"
    );
}

#[test]
fn replacement_session_accepts_reused_seek_serial_on_warm_callback() {
    use crate::player::streaming::pcm_window::{geometry::PcmWindowGeometry, PcmWindow};
    use crate::player::streaming::rt_view::{
        ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
    };

    let shared = SharedState::new();
    shared
        .streaming
        .streaming_active
        .store(true, Ordering::Release);
    shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    let mut scratch = CallbackScratch::new(2);
    let mut chain = DspChain::with_capacity(0, 44_100).unwrap();
    let loudness = Arc::new(AtomicLoudnessState::default());
    let (spectrum_tx, _spectrum_rx) = crossbeam::channel::bounded(4);
    // The same warm output callback survives both file reloads and ordinary
    // track changes. Each producer starts its seek serial at one.
    for (generation, state) in [(1, PlayerState::Playing), (2, PlayerState::Paused)] {
        let geometry = PcmWindowGeometry::for_slot_count(2, 1).unwrap();
        let parts = PcmWindow::create(geometry, 1, 100, DecodedMemoryOwner::ActiveWindow).unwrap();
        let mut writer = parts.writer;
        let mut slot = writer.try_claim_owned(1, 0, 0).unwrap();
        slot.append_interleaved(&vec![0.5; geometry.slot_samples()])
            .unwrap();
        slot.publish().unwrap();
        let rt = Arc::new(StreamingRtView::new());
        rt.install_window(Some(parts.window));
        rt.publish_identity(WindowIdentitySnapshot {
            generation,
            epoch: 1,
            active: true,
        });
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 100,
            produced_end_frame: 100 + geometry.slot_frames() as u64,
            decode_state: StreamingDecodeState::Ready,
        });
        shared.publish_windowed_session_rt(Some(rt.clone()));
        shared.request_seek_to_frame(0);
        shared.state.store(state);
        assert_eq!(
            rt.request_seek(104, generation, 1, WindowSeekKind::Forward),
            1
        );
        audio_callback_lockfree(
            &mut [0.; 8],
            crate::player::CallbackContext {
                shared: &shared,
                dsp_chain: &mut chain,
                final_noise_shaper: None,
                loudness_state: &loudness,
                spectrum_tx: &spectrum_tx,
                channels: 2,
                resampler: &mut None,
                scratch: &mut scratch,
            },
        );
        assert_eq!(rt.applied_seek().unwrap().result, WindowSeekResult::Applied);
        assert!(shared.position_frames() >= 104);
    }
}

#[test]
fn paused_window_seek_retries_reader_contention_and_applies_only_the_latest_request() {
    use crate::player::streaming::pcm_window::{geometry::PcmWindowGeometry, PcmWindow};
    use crate::player::streaming::rt_view::{
        ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
    };

    let geometry = PcmWindowGeometry::for_slot_count(2, 1).unwrap();
    let parts = PcmWindow::create(geometry, 1, 100, DecodedMemoryOwner::ActiveWindow).unwrap();
    let mut writer = parts.writer;
    let mut slot = writer.try_claim_owned(1, 0, 0).unwrap();
    slot.append_interleaved(&[0.5; 32]).unwrap();
    slot.publish().unwrap();
    let mut worker_reader = parts.reader;
    let rt = Arc::new(StreamingRtView::new());
    rt.install_window(Some(parts.window));
    rt.publish_identity(WindowIdentitySnapshot {
        generation: 1,
        epoch: 1,
        active: true,
    });
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 100,
        produced_end_frame: 116,
        decode_state: StreamingDecodeState::Ready,
    });
    let shared = SharedState::new();
    shared
        .streaming
        .streaming_active
        .store(true, Ordering::Release);
    shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    shared.publish_windowed_session_rt(Some(Arc::clone(&rt)));
    shared
        .playback_clock
        .callback
        .position_frames
        .store(100, Ordering::Release);
    shared.state.store(PlayerState::Paused);
    let mut scratch = CallbackScratch::new(2);
    let mut chain = DspChain::with_capacity(0, 44_100).unwrap();
    let loudness = Arc::new(AtomicLoudnessState::default());
    let (spectrum_tx, _spectrum_rx) = crossbeam::channel::bounded(4);
    let mut resampler = None;
    let mut output = [1.0; 8];

    let held = worker_reader.try_claim_frame(1, 102).unwrap();
    let first = rt.request_seek(104, 1, 1, WindowSeekKind::Forward);
    for _ in 0..2 {
        assert_no_alloc::assert_no_alloc(|| {
            audio_callback_lockfree(
                &mut output,
                crate::player::CallbackContext {
                    shared: &shared,
                    dsp_chain: &mut chain,
                    final_noise_shaper: None,
                    loudness_state: &loudness,
                    spectrum_tx: &spectrum_tx,
                    channels: 2,
                    resampler: &mut resampler,
                    scratch: &mut scratch,
                },
            );
        });
        assert_eq!(output, [0.0; 8]);
        assert_eq!(shared.position_frames(), 100);
        assert_eq!(
            rt.applied_seek(),
            None,
            "a short read claim must leave the seek pending"
        );
        assert_eq!(scratch.source.seek_serial(), 0);
        assert_eq!(shared.diagnostics.seek_revision.load(Ordering::Acquire), 0);
        assert_eq!(rt.seek_telemetry().misses, 0);
    }
    let latest = rt.request_seek(108, 1, 1, WindowSeekKind::Forward);
    assert!(latest > first);
    held.release();
    audio_callback_lockfree(
        &mut output,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: None,
            loudness_state: &loudness,
            spectrum_tx: &spectrum_tx,
            channels: 2,
            resampler: &mut resampler,
            scratch: &mut scratch,
        },
    );
    assert_eq!(output, [0.0; 8]);
    assert_eq!(shared.position_frames(), 108);
    let applied = rt.applied_seek().unwrap();
    assert_eq!(
        (applied.serial, applied.result),
        (latest, WindowSeekResult::Applied)
    );
    assert_eq!(shared.diagnostics.seek_revision.load(Ordering::Acquire), 1);
    assert_eq!(rt.seek_telemetry().applied, 1);
    assert_eq!(shared.state.load(), PlayerState::Paused);

    rt.request_seek(110, 1, 1, WindowSeekKind::Forward);
    let mut position = 108;
    assert!(!scratch.source.consume_window_seek_with_before_publish(
        &shared,
        &rt,
        &mut position,
        || rt.publish_identity(WindowIdentitySnapshot {
            generation: 2,
            epoch: 1,
            active: true
        }),
    ));
    assert_eq!(position, 108);
    assert_eq!(
        rt.applied_seek().unwrap().result,
        WindowSeekResult::StaleIdentity
    );
    assert_eq!(shared.diagnostics.seek_revision.load(Ordering::Acquire), 1);
}
