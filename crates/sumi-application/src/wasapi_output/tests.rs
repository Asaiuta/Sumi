use super::device::accepted_output_info;
use super::*;
use wasapi::{SampleType, WaveFormat};

#[test]
fn startup_wait_failure_replies_without_publishing_started_state() {
    let shared = WasapiSharedState::new();
    let (startup_reply, result) = bounded(1);
    let started = complete_startup_handshake::<()>(&shared, startup_reply, || {
        assert!(matches!(result.try_recv(), Err(TryRecvError::Empty)));
        assert_eq!(*shared.state.read(), WasapiState::Stopped);
        Err("first event timed out".into())
    });

    assert_eq!(started.unwrap_err(), "first event timed out");
    assert_eq!(
        result.try_recv().unwrap().unwrap_err(),
        "first event timed out"
    );
    assert!(shared.started_output.read().is_none());
    assert!(!shared.is_active.load(Ordering::Acquire));
    assert_eq!(*shared.state.read(), WasapiState::Stopped);
    assert_eq!(shared.output_sample_rate.load(Ordering::Acquire), 44_100);
}

#[test]
fn startup_reply_follows_first_event_and_state_publication() {
    let shared = WasapiSharedState::new();
    let (startup_reply, result) = bounded(1);
    let output = accepted_output_info(
        "Ready endpoint".into(),
        &WaveFormat::new(32, 32, &SampleType::Float, 48_000, 2, None),
    )
    .unwrap();
    let mut first_event_observed = false;

    let session = complete_startup_handshake(&shared, startup_reply, || {
        assert!(matches!(result.try_recv(), Err(TryRecvError::Empty)));
        assert!(!shared.is_active.load(Ordering::Acquire));
        assert_eq!(*shared.state.read(), WasapiState::Stopped);
        first_event_observed = true;
        Ok((42_u8, output))
    })
    .unwrap();

    assert_eq!(session, 42);
    assert!(first_event_observed);
    assert!(result.try_recv().unwrap().is_ok());
    assert!(shared.is_active.load(Ordering::Acquire));
    assert_eq!(*shared.state.read(), WasapiState::Playing);
    assert_eq!(shared.output_sample_rate.load(Ordering::Acquire), 48_000);
    assert_eq!(
        shared
            .started_output
            .read()
            .as_ref()
            .map(|output| output.sample_rate),
        Some(48_000)
    );
}

#[test]
fn output_exit_retires_startup_receipt_even_if_not_consumed() {
    let shared = WasapiSharedState::new();
    assert!(shared.started_output.read().is_none());
    for consumed in [false, true] {
        *shared.started_output.write() = Some(
            accepted_output_info(
                "Retired endpoint".into(),
                &WaveFormat::new(24, 24, &SampleType::Int, 96_000, 2, None),
            )
            .unwrap(),
        );
        shared.is_active.store(true, Ordering::Release);
        *shared.state.write() = WasapiState::Paused;
        if consumed {
            shared.started_output.write().take();
            assert!(shared.is_active.load(Ordering::Acquire));
        }
        shared.finish_output();
        assert!(shared.started_output.read().is_none());
        assert!(!shared.is_active.load(Ordering::Acquire));
        assert_eq!(*shared.state.read(), WasapiState::Stopped);
    }
}

#[test]
fn wasapi_callback_keeps_window_reader_until_retirement_credit_returns() {
    use crate::player::callback::{audio_callback_lockfree, CallbackScratch};
    use crate::player::streaming::memory::DecodedMemoryOwner;
    use crate::player::streaming::pcm_window::{geometry::PcmWindowGeometry, PcmWindow};
    use crate::player::streaming::rt_view::{
        ProducerSnapshot, StreamingDecodeState, StreamingRtView, WindowIdentitySnapshot,
    };
    use crate::player::RetiredAudioResource;
    use crate::player::{PlayerState, SharedState};
    use crate::processor::{AtomicLoudnessState, DspChain};
    use std::sync::atomic::AtomicU64;
    use std::sync::Arc;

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

    let shared = Arc::new(SharedState::new());
    shared
        .streaming
        .streaming_active
        .store(true, Ordering::Release);
    shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    shared.total_frames.store(204, Ordering::Release);
    shared.sample_rate.store(44_100, Ordering::Release);
    shared.channels.store(2, Ordering::Release);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(100, Ordering::Release);
    assert!(shared.publish_windowed_session_rt(Some(Arc::clone(&rt))));
    shared.state.store(PlayerState::Playing);

    let callback_shared = Arc::clone(&shared);
    let mut scratch = CallbackScratch::new(2);
    let mut chain = DspChain::with_capacity(0, 44_100).expect("DSP chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    let (spectrum_tx, _spectrum_rx) = bounded(4);
    let observed_source = Arc::new(AtomicU64::new(f64::NAN.to_bits()));
    let observed_cache = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let callback_source = Arc::clone(&observed_source);
    let callback_cache = Arc::clone(&observed_cache);
    let mut callback: DspCallback = Box::new(move |output, channels| {
        audio_callback_lockfree(
            output,
            crate::player::CallbackContext {
                shared: &callback_shared,
                dsp_chain: &mut chain,
                final_noise_shaper: None,
                loudness_state: &loudness,
                spectrum_tx: &spectrum_tx,
                channels,
                resampler: &mut None,
                scratch: &mut scratch,
            },
        );
        callback_source.store(
            scratch.source_sample_for_test().to_bits(),
            Ordering::Relaxed,
        );
        callback_cache.store(scratch.has_cached_window_for_test(), Ordering::Relaxed);
        callback_shared.state.load() == PlayerState::Stopped
    });

    let mut output = [0.0; 8];
    assert_no_alloc::assert_no_alloc(|| assert!(!callback(&mut output, 2)));
    assert!((f64::from_bits(observed_source.load(Ordering::Relaxed)) - 0.25).abs() < 1e-3);
    assert!(observed_cache.load(Ordering::Relaxed));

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

    // The actual WASAPI DspCallback wrapper still renders the valid cache
    // when credits are full; it does not detach the reader to make room.
    assert_no_alloc::assert_no_alloc(|| assert!(!callback(&mut output, 2)));
    assert!((f64::from_bits(observed_source.load(Ordering::Relaxed)) - 0.25).abs() < 1e-3);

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
    shared
        .playback_clock
        .callback
        .position_frames
        .store(200, Ordering::Release);
    assert_no_alloc::assert_no_alloc(|| assert!(!callback(&mut output, 2)));
    assert!(
        observed_source.load(Ordering::Relaxed) == f64::NAN.to_bits()
            || f64::from_bits(observed_source.load(Ordering::Relaxed)).is_nan()
    );
    assert!(observed_cache.load(Ordering::Relaxed));

    shared.drain_retired_audio_resources();
    assert_no_alloc::assert_no_alloc(|| assert!(!callback(&mut output, 2)));
    assert!((f64::from_bits(observed_source.load(Ordering::Relaxed)) - 0.75).abs() < 1e-3);
    let retired = shared
        .retired
        .retired_resources
        .pop()
        .expect("old window queued");
    assert!(matches!(
        &retired.resource,
        RetiredAudioResource::Window { _window: window } if Arc::ptr_eq(window, &first.window)
    ));
}

#[test]
fn output_seek_applies_real_window_seek_without_rendering_or_resuming_pause() {
    use crate::player::callback::{audio_callback_lockfree, CallbackScratch};
    use crate::player::streaming::memory::DecodedMemoryOwner;
    use crate::player::streaming::pcm_window::{geometry::PcmWindowGeometry, PcmWindow};
    use crate::player::streaming::rt_view::{
        ProducerSnapshot, StreamingDecodeState, StreamingRtView, WindowIdentitySnapshot,
        WindowSeekKind, WindowSeekResult,
    };
    use crate::player::{PlayerState, SharedState, EVENT_PLAYBACK_SEEKED};
    use crate::processor::{AtomicLoudnessState, DspChain};

    let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");
    let parts =
        PcmWindow::create(geometry, 1, 100, DecodedMemoryOwner::ActiveWindow).expect("window");
    let mut writer = parts.writer;
    let mut slot = writer.try_claim_owned(1, 0, 0).expect("claim slot");
    slot.append_interleaved(&vec![0.5; geometry.slot_samples()])
        .expect("fill slot");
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
    let shared = Arc::new(SharedState::new());
    shared
        .streaming
        .streaming_active
        .store(true, Ordering::Release);
    shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    shared.publish_windowed_session_rt(Some(Arc::clone(&rt)));
    shared.state.store(PlayerState::Paused);
    shared.request_seek_to_frame(100);
    let cb_shared = Arc::clone(&shared);
    let mut scratch = CallbackScratch::new(2);
    let mut chain = DspChain::with_capacity(0, 44_100).expect("DSP chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    let (spectrum_tx, _spectrum_rx) = bounded(4);
    let mut callback: DspCallback = Box::new(move |output, channels| {
        assert!(output.is_empty(), "seek control must never consume PCM");
        audio_callback_lockfree(
            output,
            crate::player::CallbackContext {
                shared: &cb_shared,
                dsp_chain: &mut chain,
                final_noise_shaper: None,
                loudness_state: &loudness,
                spectrum_tx: &spectrum_tx,
                channels,
                resampler: &mut None,
                scratch: &mut scratch,
            },
        );
        cb_shared.state.load() == PlayerState::Stopped
    });
    callback(&mut [], 2);
    let revision = shared.diagnostics.seek_revision.load(Ordering::Acquire);
    rt.request_seek(102, 1, 1, WindowSeekKind::Forward);
    let latest = rt.request_seek(104, 1, 1, WindowSeekKind::Forward);
    assert_eq!(
        shared.diagnostics.seek_revision.load(Ordering::Acquire),
        revision
    );
    let mut actions = Vec::new();
    assert!(!apply_output_seek(
        true,
        |action| {
            actions.push(action);
            Ok(())
        },
        &mut callback,
        2
    )
    .expect("paused seek"));
    assert_eq!(actions, [SeekStreamAction::Reopen, SeekStreamAction::Prime]);
    assert_eq!(shared.state.load(), PlayerState::Paused);
    assert_eq!(shared.position_frames(), 104);
    assert_eq!(
        shared.diagnostics.seek_revision.load(Ordering::Acquire),
        revision + 1
    );
    assert_ne!(
        shared.events.event_flags.load(Ordering::Acquire) & EVENT_PLAYBACK_SEEKED,
        0
    );
    let applied = rt.applied_seek().expect("seek completion");
    assert_eq!(applied.serial, latest);
    assert_eq!(applied.result, WindowSeekResult::Applied);

    apply_output_seek(true, |_| Ok(()), &mut callback, 2).expect("consumed seek");
    rt.request_seek(0, 1, 1, WindowSeekKind::Backward);
    apply_output_seek(true, |_| Ok(()), &mut callback, 2).expect("rejected seek");
    assert_eq!(shared.position_frames(), 104);
    assert_eq!(
        shared.diagnostics.seek_revision.load(Ordering::Acquire),
        revision + 1
    );
    assert_eq!(
        rt.applied_seek().expect("rejection").result,
        WindowSeekResult::OutsideResidentRange
    );

    // Shared Play can precede consumption of the queued backend command.
    shared.state.store(PlayerState::Playing);
    rt.request_seek(106, 1, 1, WindowSeekKind::Forward);
    apply_output_seek(true, |_| Ok(()), &mut callback, 2).expect("raced play");
    assert_eq!(shared.position_frames(), 106);
    assert_eq!(shared.state.load(), PlayerState::Playing);
    actions.clear();
    rt.request_seek(108, 1, 1, WindowSeekKind::Forward);
    apply_output_seek(
        false,
        |action| {
            if action == SeekStreamAction::Start {
                assert_eq!(
                    shared.position_frames(),
                    108,
                    "the callback must apply the new clock before device restart"
                );
            }
            actions.push(action);
            Ok(())
        },
        &mut callback,
        2,
    )
    .expect("playing seek");
    assert_eq!(
        actions,
        [
            SeekStreamAction::Stop,
            SeekStreamAction::Reopen,
            SeekStreamAction::Prime,
            SeekStreamAction::Start
        ]
    );
    assert_eq!(shared.position_frames(), 108);
}

#[test]
fn output_seek_propagates_device_failures_without_later_steps() {
    for failed in [
        SeekStreamAction::Stop,
        SeekStreamAction::Reopen,
        SeekStreamAction::Prime,
        SeekStreamAction::Start,
    ] {
        let called = Arc::new(AtomicU64::new(0));
        let callback_called = Arc::clone(&called);
        let mut callback: DspCallback = Box::new(move |output, _| {
            assert!(output.is_empty());
            callback_called.fetch_add(1, Ordering::Relaxed);
            false
        });
        let mut actions = Vec::new();
        let result = apply_output_seek(
            false,
            |action| {
                actions.push(action);
                if action == failed {
                    Err("device failure".to_string())
                } else {
                    Ok(())
                }
            },
            &mut callback,
            2,
        );
        assert_eq!(result, Err("device failure".to_string()));
        assert_eq!(actions.last(), Some(&failed));
        assert_eq!(
            called.load(Ordering::Relaxed),
            u64::from(matches!(
                failed,
                SeekStreamAction::Prime | SeekStreamAction::Start
            ))
        );
    }
}

#[test]
fn output_seek_does_not_restart_an_ended_callback() {
    let mut callback: DspCallback = Box::new(|output, _| {
        assert!(output.is_empty());
        true
    });
    let mut actions = Vec::new();
    assert!(apply_output_seek(
        false,
        |action| {
            actions.push(action);
            Ok(())
        },
        &mut callback,
        2
    )
    .expect("ended seek"));
    assert_eq!(actions, [SeekStreamAction::Stop, SeekStreamAction::Reopen]);
}
