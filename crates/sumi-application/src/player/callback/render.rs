//! Render-loop coordination: read source frames, apply source-rate DSP, then
//! deliver output-rate frames. Source, transport and output own their state.
use super::output::{OutputPath, SourceSpan};
use super::transport::{EndOfTrack, TrackBoundary, publish_callback_position};
use super::{AUDIO_PROCESS_BUFFER_FRAMES, CallbackScratch, MIN_RESAMPLE_SOURCE_FRAMES};
use crate::player::{PlaybackSpeed, resample_stream, state::SharedState};
use crate::processor::{AtomicLoudnessState, DspChain, StreamingProcessor, StreamingResampler};
use std::sync::{Arc, atomic::Ordering};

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
    scratch: &mut CallbackScratch,
    start_frame: u64,
    current_pos: &mut usize,
    observed_seek_serial: &mut u64,
    swapped: &mut bool,
    refresh_windowed_rt: impl FnOnce(),
) {
    *observed_seek_serial = scratch.transition.commit(shared, start_frame);
    *current_pos = start_frame as usize;
    *swapped = true;
    refresh_windowed_rt();
    scratch.transition.announce_successor(shared);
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
    scratch.transition.begin_render(shared, *current_pos);
    let mut windowed_rt = shared
        .streaming
        .windowed_streaming_enabled
        .load(Ordering::Acquire)
        .then(|| shared.streaming.windowed_session_rt.load());
    if let Some(rt) = windowed_rt.as_ref().and_then(|guard| guard.as_ref()) {
        scratch.refresh_generation(shared, resampler, rt.identity().generation);
        if scratch.source.consume_window_seek(shared, rt, current_pos) {
            scratch.transition.reset_overlap(shared);
            if dsp_chain.reset().is_err() {
                shared.mark_dsp_stage_error();
            }
            if let Some(resampler) = resampler.as_mut()
                && resampler.reset().is_err()
            {
                shared.mark_dsp_stage_error();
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
        let can_promote = streaming && !swapped;
        let active = windowed_rt.as_ref().and_then(|rt| rt.as_ref());
        match scratch
            .transition
            .before_read(shared, &mut scratch.source, active, can_promote)
        {
            TrackBoundary::Promoted(start) => {
                commit_gapless_transition(
                    shared,
                    scratch,
                    start,
                    current_pos,
                    &mut observed_seek_serial,
                    &mut swapped,
                    || windowed_rt = Some(shared.streaming.windowed_session_rt.load()),
                );
                if shared.playback_clock.pending_position().is_some() {
                    natural_eof = true;
                    break;
                }
                continue;
            }
            TrackBoundary::Superseded => {
                natural_eof = true;
                break;
            }
            TrackBoundary::Continue => {}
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
        let delivery =
            scratch
                .source
                .read(shared, active, *current_pos, source_frames_needed, channels);
        let frames_read = scratch.source.process_buffer.len() / channels;
        let decoded_end =
            scratch
                .transition
                .decoded_end(shared, &scratch.source, active, frames_read == 0);
        if frames_read == 0 {
            let at_eof = delivery.map_or(
                streaming && decoded_end.is_some_and(|end| *current_pos as u64 >= end),
                |delivery| delivery.span.eof,
            );
            if at_eof {
                let successor = active.filter(|_| can_promote);
                let waiting_for_fade = match scratch.transition.at_eof(
                    shared,
                    &mut scratch.source,
                    successor,
                    *current_pos as u64,
                    output_len / channels,
                ) {
                    EndOfTrack::Promoted(start) => {
                        commit_gapless_transition(
                            shared,
                            scratch,
                            start,
                            current_pos,
                            &mut observed_seek_serial,
                            &mut swapped,
                            || windowed_rt = Some(shared.streaming.windowed_session_rt.load()),
                        );
                        if shared.playback_clock.pending_position().is_some() {
                            natural_eof = true;
                            break;
                        }
                        continue;
                    }
                    EndOfTrack::Superseded => {
                        natural_eof = true;
                        break;
                    }
                    EndOfTrack::WaitForPreload => break,
                    EndOfTrack::Drain { waiting_for_fade } => waiting_for_fade,
                };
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
                // Keep submitting output until the backend acknowledges the fade.
                // Once stopped, neither backend can finish the pending ramp.
                if waiting_for_fade {
                    break;
                }
                scratch.transition.finish_eof(shared, streaming);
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

        let overlap = active.filter(|_| can_promote && delivery.is_none() && position_published);
        scratch.transition.shape_source(
            shared,
            &mut scratch.source.process_buffer,
            rendered_start..rendered_end,
            channels,
            decoded_end,
            overlap,
        );

        let (start_gain, end_gain) = loudness_state.process_gain_ramp(frames_read);
        if start_gain == end_gain {
            for sample in scratch.source.process_buffer.iter_mut() {
                *sample *= end_gain;
            }
        } else {
            let step = (end_gain - start_gain) / frames_read as f64;
            for frame in 0..frames_read {
                let gain = start_gain + step * frame as f64;
                let base = frame * channels;
                for sample in &mut scratch.source.process_buffer[base..base + channels] {
                    *sample *= gain;
                }
            }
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
