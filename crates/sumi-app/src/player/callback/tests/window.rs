use super::*;

#[test]
fn callback_window_end_stops_when_source_ends_before_duration_estimate() {
    let shared = SharedState::new();
    install_test_stream(&shared, &[0.1, 0.2, 0.3, 0.4], 2, 44_100);
    // The source has two frames while the estimate is larger.
    shared.total_frames.store(10, Ordering::Relaxed);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(2, Ordering::Relaxed);
    shared.sample_rate.store(44_100, Ordering::Relaxed);
    shared.channels.store(2, Ordering::Relaxed);
    shared.state.store(PlayerState::Playing);

    let mut chain = DspChain::new(44_100).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    loudness.set_enabled(false);
    let (tx, _rx) = crossbeam::channel::bounded(16);
    let mut scratch = CallbackScratch::new(2);
    let mut out = vec![1.0f32; 4];

    audio_callback_lockfree(
        &mut out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: None,
            loudness_state: &loudness,
            spectrum_tx: &tx,
            channels: 2,
            resampler: &mut None,
            scratch: &mut scratch,
        },
    );

    assert_eq!(out, vec![0.0; 4]);
    assert_eq!(shared.state.load(), PlayerState::Stopped);
    assert_eq!(shared.events.playback_end_count.load(Ordering::Relaxed), 1);
}

#[test]
fn callback_source_renders_and_retires_displaced_generation() {
    use crate::player::streaming::pcm_window::{geometry::PcmWindowGeometry, PcmWindow};
    use crate::player::streaming::rt_view::{
        ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
    };

    let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");
    let first = PcmWindow::create(geometry, 1, 100, DecodedMemoryOwner::ActiveWindow)
        .expect("first window");
    let mut writer = first.writer;
    let mut slot = writer.try_claim_owned(1, 0, 0).expect("claim slot");
    let samples = vec![0.25; geometry.slot_samples()];
    slot.append_interleaved(&samples).expect("append samples");
    slot.publish().expect("publish slot");

    let rt = Arc::new(StreamingRtView::new());
    rt.install_window(Some(Arc::clone(&first.window)));
    rt.publish_identity(WindowIdentitySnapshot {
        generation: 1,
        epoch: 1,
        active: true,
    });
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 100,
        produced_end_frame: 100 + geometry.slot_frames() as u64,
        decode_state: StreamingDecodeState::Ready,
    });
    let shared = SharedState::new();
    let mut scratch = CallbackScratch::new(2);
    assert_no_alloc::assert_no_alloc(|| {
        assert!(scratch.source.read(&shared, Some(&rt), 100, 4, 2).is_none());
    });
    assert_eq!(scratch.source.process_buffer, [0.25; 8]);

    let second = PcmWindow::create(geometry, 2, 200, DecodedMemoryOwner::ActiveWindow)
        .expect("second window");
    rt.install_window(Some(Arc::clone(&second.window)));
    rt.publish_identity(WindowIdentitySnapshot {
        generation: 2,
        epoch: 2,
        active: true,
    });
    // The previous producer snapshot may still advertise readable frames when
    // the window identity changes. Never return PCM from the displaced window.
    assert_no_alloc::assert_no_alloc(|| {
        assert!(scratch.source.read(&shared, Some(&rt), 200, 4, 2).is_none());
    });
    assert!(scratch.source.process_buffer.is_empty());

    let retired = shared
        .retired
        .retired_resources
        .pop()
        .expect("displaced window is queued");
    assert!(matches!(
        &retired.resource,
        RetiredAudioResource::Window { _window: window } if Arc::ptr_eq(window, &first.window)
    ));
    drop(retired);

    let mut writer = second.writer;
    let mut slot = writer.try_claim_owned(2, 0, 0).expect("claim new slot");
    slot.append_interleaved(&[0.5; 8]).expect("append new PCM");
    slot.publish().expect("publish new slot");
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 200,
        produced_end_frame: 204,
        decode_state: StreamingDecodeState::EndOfStream,
    });
    assert_no_alloc::assert_no_alloc(|| {
        assert!(scratch.source.read(&shared, Some(&rt), 200, 4, 2).is_none());
    });
    assert_eq!(scratch.source.process_buffer, [0.5; 8]);
    assert!(shared.retired.retired_resources.pop().is_none());
}

#[test]
fn full_retirement_queue_keeps_valid_reader_and_retries_stale_reader_after_drain() {
    use crate::player::streaming::pcm_window::{geometry::PcmWindowGeometry, PcmWindow};
    use crate::player::streaming::rt_view::{
        ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
    };

    let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");
    let first = PcmWindow::create(geometry, 1, 100, DecodedMemoryOwner::ActiveWindow)
        .expect("first window");
    let mut first_writer = first.writer;
    let mut first_slot = first_writer
        .try_claim_owned(1, 0, 0)
        .expect("claim first slot");
    first_slot
        .append_interleaved(&vec![0.25; geometry.slot_samples()])
        .expect("append first PCM");
    first_slot.publish().expect("publish first PCM");

    let second = PcmWindow::create(geometry, 2, 200, DecodedMemoryOwner::ActiveWindow)
        .expect("second window");
    let mut second_writer = second.writer;
    let mut second_slot = second_writer
        .try_claim_owned(2, 0, 0)
        .expect("claim second slot");
    second_slot
        .append_interleaved(&vec![0.75; geometry.slot_samples()])
        .expect("append second PCM");
    second_slot.publish().expect("publish second PCM");

    let rt = Arc::new(StreamingRtView::new());
    rt.install_window(Some(Arc::clone(&first.window)));
    rt.publish_identity(WindowIdentitySnapshot {
        generation: 1,
        epoch: 1,
        active: true,
    });
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 100,
        produced_end_frame: 100 + geometry.slot_frames() as u64,
        decode_state: StreamingDecodeState::Ready,
    });

    let shared = SharedState::new();
    let mut scratch = CallbackScratch::new(2);
    assert_no_alloc::assert_no_alloc(|| {
        assert!(scratch.source.read(&shared, Some(&rt), 100, 4, 2).is_none());
    });
    assert_eq!(scratch.source.process_buffer, [0.25; 8]);

    let mut filled = 0;
    while let Some(credit) = shared.try_reserve_audio_resource() {
        shared.retire_audio_resource(
            credit,
            RetiredAudioResource::Window {
                _window: Arc::clone(&first.window),
            },
        );
        filled += 1;
    }
    assert!(filled > 0);
    let full_queue_len = shared.retired.retired_resources.len();
    assert_eq!(full_queue_len, filled);

    // Pressure does not invalidate a still-current reader.
    assert_no_alloc::assert_no_alloc(|| {
        assert!(scratch.source.read(&shared, Some(&rt), 100, 4, 2).is_none());
    });
    assert_eq!(scratch.source.process_buffer, [0.25; 8]);

    rt.install_window(Some(Arc::clone(&second.window)));
    rt.publish_identity(WindowIdentitySnapshot {
        generation: 2,
        epoch: 2,
        active: true,
    });
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 200,
        produced_end_frame: 204,
        decode_state: StreamingDecodeState::Ready,
    });

    // A stale cache cannot render old PCM, but remains owned until capacity is
    // available. No queue entry or cache mutation occurs on the failed reserve.
    assert_no_alloc::assert_no_alloc(|| {
        assert!(scratch.source.read(&shared, Some(&rt), 200, 4, 2).is_none());
    });
    assert!(scratch.source.process_buffer.is_empty());
    assert!(scratch.source.has_cached_window());
    assert_eq!(shared.retired.retired_resources.len(), full_queue_len);

    shared.drain_retired_audio_resources();
    assert_eq!(shared.retired.retired_resources.len(), 0);
    assert_no_alloc::assert_no_alloc(|| {
        assert!(scratch.source.read(&shared, Some(&rt), 200, 4, 2).is_none());
    });
    assert_eq!(scratch.source.process_buffer, [0.75; 8]);
    assert!(shared.retired.retired_resources.pop().is_some_and(|entry| {
        matches!(
            &entry.resource,
            RetiredAudioResource::Window { _window: window } if Arc::ptr_eq(window, &first.window)
        )
    }));
}

#[test]
fn streaming_render_selects_window_and_advances_position() {
    use crate::player::streaming::pcm_window::{geometry::PcmWindowGeometry, PcmWindow};
    use crate::player::streaming::rt_view::{
        ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
    };

    let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");
    let parts =
        PcmWindow::create(geometry, 1, 100, DecodedMemoryOwner::ActiveWindow).expect("window");
    let mut writer = parts.writer;
    let mut slot = writer.try_claim_owned(1, 0, 0).expect("claim slot");
    slot.append_interleaved(&vec![0.5; geometry.slot_samples()])
        .expect("append samples");
    slot.publish().expect("publish slot");

    let rt = Arc::new(StreamingRtView::new());
    rt.install_window(Some(parts.window));
    rt.publish_identity(WindowIdentitySnapshot {
        generation: 1,
        epoch: 1,
        active: true,
    });
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 100,
        produced_end_frame: 100 + geometry.slot_frames() as u64,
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
    let mut scratch = CallbackScratch::new(2);
    let mut chain = DspChain::with_capacity(0, 44_100).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    let (spectrum_tx, _spectrum_rx) = crossbeam::channel::bounded(4);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(100, Ordering::Release);
    shared.state.store(PlayerState::Paused);
    let mut paused_output = [1.0; 8];
    audio_callback_lockfree(
        &mut paused_output,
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
    assert_eq!(paused_output, [0.0; 8]);
    assert_eq!(
        shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Acquire),
        100
    );
    // A paused seek must update the authoritative clock without producing
    // audio. Invalid requests retain the last validated cursor.
    for (target, epoch, expected, result) in [
        (104, 1, 104, WindowSeekResult::Applied),
        (u64::MAX, 1, 104, WindowSeekResult::OutsideResidentRange),
        (102, 2, 104, WindowSeekResult::StaleIdentity),
        (101, 1, 101, WindowSeekResult::Applied),
    ] {
        let revision_before = shared.diagnostics.seek_revision.load(Ordering::Acquire);
        shared.events.event_flags.store(0, Ordering::Release);
        let serial = rt.request_seek(target, 1, epoch, WindowSeekKind::Forward);
        assert_eq!(
            shared.diagnostics.seek_revision.load(Ordering::Acquire),
            revision_before
        );
        assert_eq!(shared.events.event_flags.load(Ordering::Acquire), 0);
        paused_output.fill(1.0);
        audio_callback_lockfree(
            &mut paused_output,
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
        assert_eq!(paused_output, [0.0; 8]);
        assert_eq!(shared.position_frames(), expected);
        assert_eq!(shared.state.load(), PlayerState::Paused);
        let applied = rt.applied_seek().expect("paused seek acknowledged");
        assert_eq!(applied.serial, serial);
        assert_eq!(applied.result, result);
        let applied_count = u64::from(result == WindowSeekResult::Applied);
        assert_eq!(
            shared.diagnostics.seek_revision.load(Ordering::Acquire),
            revision_before + applied_count,
        );
        assert_eq!(
            shared.events.event_flags.swap(0, Ordering::AcqRel) & EVENT_PLAYBACK_SEEKED != 0,
            result == WindowSeekResult::Applied,
        );
        // Consuming the same request again must not publish another seek.
        let mut current_pos = expected as usize;
        assert!(!scratch
            .source
            .consume_window_seek(&shared, &rt, &mut current_pos,));
        assert_eq!(
            shared.diagnostics.seek_revision.load(Ordering::Acquire),
            revision_before + applied_count,
        );
        assert_eq!(shared.events.event_flags.load(Ordering::Acquire), 0);
    }
    shared.state.store(PlayerState::Playing);
    let seek_serial = rt.request_seek(102, 1, 1, WindowSeekKind::Forward);
    let mut output = [0.0; 8];
    let mut current_pos = 100;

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

    assert_eq!(written, 8);
    assert!(output.iter().all(|sample| (*sample - 0.5).abs() < 0.000_1));
    assert_eq!(current_pos, 106);
    assert_eq!(
        shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Acquire),
        106
    );
    assert_eq!(
        rt.applied_seek(),
        Some(AppliedWindowSeek {
            serial: seek_serial,
            result: WindowSeekResult::Applied,
            audible_frame: 102,
            observed_generation: 1,
            observed_epoch: 1,
        })
    );

    let backward_serial = rt.request_seek(101, 1, 1, WindowSeekKind::Backward);
    let mut backward_output = [0.0; 8];
    let backward_written = render_audio_output(
        &mut backward_output,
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
    assert_eq!(backward_written, 8);
    assert_eq!(current_pos, 105);
    assert_eq!(
        rt.applied_seek(),
        Some(AppliedWindowSeek {
            serial: backward_serial,
            result: WindowSeekResult::Applied,
            audible_frame: 101,
            observed_generation: 1,
            observed_epoch: 1,
        })
    );

    let superseded_serial = rt.request_seek(104, 1, 1, WindowSeekKind::Backward);
    let latest_serial = rt.request_seek(103, 1, 1, WindowSeekKind::Backward);
    assert!(latest_serial > superseded_serial);
    let mut latest_output = [0.0; 8];
    assert_eq!(
        render_audio_output(
            &mut latest_output,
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
        ),
        8
    );
    assert_eq!(current_pos, 107);
    assert_eq!(
        rt.applied_seek(),
        Some(AppliedWindowSeek {
            serial: latest_serial,
            result: WindowSeekResult::Applied,
            audible_frame: 103,
            observed_generation: 1,
            observed_epoch: 1,
        })
    );

    let stale_serial = rt.request_seek(102, 99, 1, WindowSeekKind::Backward);
    assert!(!scratch
        .source
        .consume_window_seek(&shared, &rt, &mut current_pos,));
    assert_eq!(current_pos, 107);
    assert_eq!(
        rt.applied_seek(),
        Some(AppliedWindowSeek {
            serial: stale_serial,
            result: WindowSeekResult::StaleIdentity,
            audible_frame: 107,
            observed_generation: 1,
            observed_epoch: 1,
        })
    );

    let epoch_stale_serial = rt.request_seek(102, 1, 99, WindowSeekKind::Backward);
    assert!(!scratch
        .source
        .consume_window_seek(&shared, &rt, &mut current_pos,));
    assert_eq!(current_pos, 107);
    assert_eq!(
        rt.applied_seek(),
        Some(AppliedWindowSeek {
            serial: epoch_stale_serial,
            result: WindowSeekResult::StaleIdentity,
            audible_frame: 107,
            observed_generation: 1,
            observed_epoch: 1,
        })
    );

    let before_retained_serial = rt.request_seek(99, 1, 1, WindowSeekKind::Backward);
    assert!(!scratch
        .source
        .consume_window_seek(&shared, &rt, &mut current_pos,));
    assert_eq!(current_pos, 107);
    assert_eq!(
        rt.applied_seek(),
        Some(AppliedWindowSeek {
            serial: before_retained_serial,
            result: WindowSeekResult::OutsideResidentRange,
            audible_frame: 107,
            observed_generation: 1,
            observed_epoch: 1,
        })
    );

    let at_produced_end_serial = rt.request_seek(
        100 + geometry.slot_frames() as u64,
        1,
        1,
        WindowSeekKind::Forward,
    );
    assert!(!scratch
        .source
        .consume_window_seek(&shared, &rt, &mut current_pos,));
    assert_eq!(current_pos, 107);
    assert_eq!(
        rt.applied_seek(),
        Some(AppliedWindowSeek {
            serial: at_produced_end_serial,
            result: WindowSeekResult::OutsideResidentRange,
            audible_frame: 107,
            observed_generation: 1,
            observed_epoch: 1,
        })
    );

    let superseded_during_apply_serial = rt.request_seek(102, 1, 1, WindowSeekKind::Backward);
    let mut newer_serial = 0;
    assert!(!scratch.source.consume_window_seek_with_before_publish(
        &shared,
        &rt,
        &mut current_pos,
        || {
            newer_serial = rt.request_seek(103, 1, 1, WindowSeekKind::Backward);
        },
    ));
    assert!(newer_serial > superseded_during_apply_serial);
    assert_eq!(current_pos, 107);
    assert_eq!(
        rt.applied_seek(),
        Some(AppliedWindowSeek {
            serial: superseded_during_apply_serial,
            result: WindowSeekResult::Superseded,
            audible_frame: 107,
            observed_generation: 1,
            observed_epoch: 1,
        })
    );
    assert!(scratch
        .source
        .consume_window_seek(&shared, &rt, &mut current_pos,));
    assert_eq!(current_pos, 103);
    assert_eq!(
        rt.applied_seek(),
        Some(AppliedWindowSeek {
            serial: newer_serial,
            result: WindowSeekResult::Applied,
            audible_frame: 103,
            observed_generation: 1,
            observed_epoch: 1,
        })
    );
    current_pos = 107;
    shared
        .playback_clock
        .callback
        .position_frames
        .store(107, Ordering::Release);

    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 100,
        produced_end_frame: 107,
        decode_state: StreamingDecodeState::EndOfStream,
    });
    shared.state.store(PlayerState::Playing);
    let mut eof_output = [1.0; 8];
    let eof_written = render_audio_output(
        &mut eof_output,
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
    assert_eq!(eof_written, 0);
    assert_eq!(eof_output, [0.0; 8]);
    assert_eq!(shared.state.load(), PlayerState::Stopped);
    assert_eq!(shared.events.playback_end_count.load(Ordering::Acquire), 1);
    assert_ne!(
        shared.events.event_flags.load(Ordering::Acquire) & EVENT_TRACK_EOF,
        0
    );
    assert!(shared.streaming.streaming_active.load(Ordering::Acquire));
}
