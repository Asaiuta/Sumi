//! Render-loop coordination: read source frames, apply source-rate DSP, then
//! deliver output-rate frames. Source, transport and output own their state.
use super::output::{OutputPath, SourceSpan};
use super::transport::{publish_callback_position, GaplessTransition};
use super::{CallbackScratch, AUDIO_PROCESS_BUFFER_FRAMES, MIN_RESAMPLE_SOURCE_FRAMES};
use crate::player::{
    resample_stream,
    state::{
        PlayerState, SharedState, EVENT_NEEDS_PRELOAD_RESET, EVENT_TRACK_CHANGED, EVENT_TRACK_EOF,
    },
    PlaybackSpeed,
};
use crate::processor::{AtomicLoudnessState, DspChain, StreamingProcessor, StreamingResampler};
use std::sync::{atomic::Ordering, Arc};

pub(crate) struct RenderContext<'a> {
    pub(crate) shared: &'a SharedState,
    pub(crate) dsp_chain: &'a mut DspChain,
    pub(crate) loudness_state: &'a Arc<AtomicLoudnessState>,
    pub(crate) channels: usize,
    pub(crate) resampler: &'a mut Option<StreamingResampler>,
    pub(crate) scratch: &'a mut CallbackScratch,
    pub(crate) output_path: OutputPath,
    pub(crate) current_pos: &'a mut usize,
    pub(crate) observed_seek_serial: u64,
    pub(crate) streaming: bool,
}

#[inline]
fn commit_gapless_transition(
    shared: &SharedState,
    gapless: &mut super::transport::GaplessState,
    current_pos: &mut usize,
    observed_seek_serial: &mut u64,
    swapped: &mut bool,
    refresh_windowed_rt: impl FnOnce(),
) {
    *observed_seek_serial = shared.begin_gapless_track(|| {});
    *current_pos = 0;
    gapless.reset_wait();
    *swapped = true;
    refresh_windowed_rt();
    shared.events.event_flags.fetch_or(
        EVENT_TRACK_CHANGED | EVENT_NEEDS_PRELOAD_RESET,
        Ordering::Release,
    );
    shared
        .preload
        .streaming_swap_requested
        .store(true, Ordering::Release);
}

pub(super) fn render_audio_output(data: &mut [f32], context: RenderContext<'_>) -> usize {
    let RenderContext {
        shared,
        dsp_chain,
        loudness_state,
        channels,
        resampler,
        scratch,
        output_path,
        current_pos,
        observed_seek_serial,
        streaming,
    } = context;
    let mut observed_seek_serial = observed_seek_serial;
    let output_len = data.len();
    let mut samples_written = 0;
    let mut natural_eof = false;
    let mut swapped = false;
    let mut windowed_rt = shared
        .streaming
        .windowed_streaming_enabled
        .load(Ordering::Acquire)
        .then(|| shared.streaming.windowed_session_rt.load());
    if let Some(rt) = windowed_rt.as_ref().and_then(|guard| guard.as_ref()) {
        scratch.refresh_generation(shared, resampler, rt.identity().generation);
        if scratch.source.consume_window_seek(shared, rt, current_pos) {
            if dsp_chain.reset().is_err() {
                shared.mark_dsp_stage_error();
            }
            if let Some(resampler) = resampler.as_mut() {
                if resampler.reset().is_err() {
                    shared.mark_dsp_stage_error();
                }
            }
            scratch.output.reset();
        }
    }

    scratch.output.prepare(output_len, output_path);
    if output_path.uses_resampler() && scratch.output.has_leftover() {
        samples_written = scratch
            .output
            .emit_leftover(data, output_path, 0, shared, channels);
    }

    while samples_written < output_len {
        // A manual next asks for the ready windowed preload to become the current
        // track without waiting for EOF. This reuses exactly the swap the
        // natural boundary performs below, including the window-reader
        // retirement and the track-boundary position reset; a second swap
        // protocol here would be a second chance to get those two wrong.
        if streaming
            && !swapped
            && shared.preload_claim_snapshot().1 == crate::player::PreloadClaimPhase::Armed
        {
            let transition = scratch.gapless.manual_promote(
                shared,
                &mut scratch.source,
                windowed_rt.as_ref().and_then(|rt| rt.as_ref()),
            );
            if transition == GaplessTransition::Activated {
                commit_gapless_transition(
                    shared,
                    &mut scratch.gapless,
                    current_pos,
                    &mut observed_seek_serial,
                    &mut swapped,
                    || windowed_rt = Some(shared.streaming.windowed_session_rt.load()),
                );
                continue;
            }
            if transition == GaplessTransition::Obsolete {
                scratch.gapless.abandon(shared);
                natural_eof = true;
                break;
            }
        }

        let frames_needed_out = (output_len - samples_written) / channels;
        if frames_needed_out == 0 {
            break;
        }

        let source_frames_needed = if let Some(rs) = resampler.as_ref() {
            resample_stream::input_frames_for_output_frames(rs, frames_needed_out)
                .clamp(MIN_RESAMPLE_SOURCE_FRAMES, AUDIO_PROCESS_BUFFER_FRAMES)
        } else {
            frames_needed_out
        };
        let delivery = scratch.source.read(
            shared,
            windowed_rt.as_ref().and_then(|rt| rt.as_ref()),
            *current_pos,
            source_frames_needed,
            channels,
        );
        let frames_read = scratch.source.process_buffer.len() / channels;
        if frames_read == 0 {
            let at_eof = delivery.map_or(
                streaming
                    && scratch.source.at_eof(
                        windowed_rt.as_ref().and_then(|rt| rt.as_ref()),
                        *current_pos,
                    ),
                |delivery| delivery.span.eof,
            );
            if at_eof {
                let transition = if swapped {
                    GaplessTransition::Unavailable
                } else if streaming {
                    windowed_rt.as_ref().and_then(|rt| rt.as_ref()).map_or(
                        GaplessTransition::Unavailable,
                        |rt| {
                            scratch
                                .gapless
                                .activate(shared, &mut scratch.source, rt, None)
                        },
                    )
                } else {
                    GaplessTransition::Unavailable
                };
                if transition == GaplessTransition::Activated {
                    commit_gapless_transition(
                        shared,
                        &mut scratch.gapless,
                        current_pos,
                        &mut observed_seek_serial,
                        &mut swapped,
                        || {
                            if streaming {
                                windowed_rt = Some(shared.streaming.windowed_session_rt.load());
                            }
                        },
                    );
                    continue;
                }
                if transition == GaplessTransition::Obsolete {
                    // A new load owns transport state. Retire the stale pending owner.
                    if streaming {
                        scratch.gapless.abandon(shared);
                    }
                    natural_eof = true;
                    break;
                }
                if transition == GaplessTransition::Waiting
                    && scratch.gapless.wait(shared, output_len / channels)
                {
                    break;
                }
                natural_eof = true;
                if let Some(rs) = resampler.as_mut() {
                    let drained = scratch.output.drain(
                        rs,
                        data,
                        output_path,
                        samples_written,
                        shared,
                        channels,
                    );
                    samples_written += drained.samples;
                    if !drained.finished {
                        break;
                    }
                }
                scratch.gapless.reset_wait();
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
                    scratch.gapless.abandon(shared);
                }
            } else if !shared.loading.is_loading.load(Ordering::Acquire) {
                let silence_frames = ((output_len - samples_written) / channels) as u64;
                shared
                    .realtime_metrics
                    .audio_underrun_count
                    .fetch_add(1, Ordering::Relaxed);
                shared
                    .realtime_metrics
                    .audio_underrun_silence_frames
                    .fetch_add(silence_frames, Ordering::Relaxed);
            }
            break;
        }

        let rendered_start =
            delivery.map_or(*current_pos as f64, |delivery| delivery.span.source_start);
        let rendered_end = delivery.map_or((*current_pos + frames_read) as f64, |delivery| {
            delivery.span.source_end
        });
        let rendered_start_frame = rendered_start.round() as u64;
        *current_pos = rendered_end.round() as usize;
        if let Some(delivery) = delivery.filter(|_| resampler.is_none()) {
            shared.stretch.publish(delivery.controls, delivery.speed);
        }
        if let Some(rt) = windowed_rt.as_ref().and_then(|guard| guard.as_ref()) {
            rt.publish_render_cursor(*current_pos as u64);
        }
        let position_published =
            publish_callback_position(shared, *current_pos as u64, observed_seek_serial);

        let linear_gain = loudness_state.process_gain(frames_read);
        for sample in scratch.source.process_buffer.iter_mut() {
            *sample *= linear_gain;
        }
        if dsp_chain
            .process(&mut scratch.source.process_buffer, channels)
            .is_err()
        {
            shared.mark_dsp_stage_error();
        }

        if let Some(rs) = resampler.as_mut() {
            let desired = shared.stretch.desired();
            let (controls, rate) = delivery.map_or(
                (
                    if desired.bypass() {
                        desired
                    } else {
                        PlaybackSpeed::default()
                    },
                    1.,
                ),
                |delivery| (delivery.controls, delivery.speed),
            );
            if !scratch.output.resample(
                rs,
                &scratch.source.process_buffer,
                channels,
                SourceSpan {
                    start: rendered_start,
                    end: rendered_end,
                    controls,
                    rate,
                    seek: observed_seek_serial,
                },
            ) {
                shared.mark_dsp_stage_error();
                break;
            }
            samples_written +=
                scratch
                    .output
                    .emit_leftover(data, output_path, samples_written, shared, channels);
        } else {
            let take = scratch.output.write(
                data,
                output_path,
                samples_written,
                &scratch.source.process_buffer,
            );
            let rendered_output_frames = take / channels;
            if position_published && rendered_output_frames > 0 {
                shared.mark_render_clock_span(rendered_start_frame, rendered_end.round() as u64);
            }
            samples_written += take;
        }
    }

    if samples_written < output_len {
        let silence_frames = ((output_len - samples_written) / channels) as u64;
        if !natural_eof && !shared.loading.is_loading.load(Ordering::Acquire) {
            shared.mark_streaming_output_shortfall(silence_frames);
        }
        scratch.output.silence(data, output_path, samples_written);
    }

    samples_written
}
