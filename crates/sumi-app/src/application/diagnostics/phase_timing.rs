use super::{non_zero_u64, AppState};
use serde::Serialize;
use std::sync::atomic::Ordering;

#[derive(Debug, Serialize)]
pub struct PlaybackPhaseDiagnostics {
    pub timestamps_ms: PlaybackPhaseTimestamps,
    pub durations_ms: PlaybackPhaseDurations,
}

#[derive(Debug, Serialize)]
pub struct PlaybackPhaseTimestamps {
    pub load_request_started: Option<u64>,
    pub load_request_returned: Option<u64>,
    pub seek_request_started: Option<u64>,
    pub seek_request_returned: Option<u64>,
    pub seek_generation_applied: Option<u64>,
    pub seek_decoder_open_started: Option<u64>,
    pub seek_decoder_open_finished: Option<u64>,
    pub seek_decoder_seek_started: Option<u64>,
    pub seek_decoder_seek_finished: Option<u64>,
    pub seek_first_chunk: Option<u64>,
    pub seek_ready_sent: Option<u64>,
    pub seek_ready: Option<u64>,
    pub seek_first_position_advanced: Option<u64>,
    pub decode_started: Option<u64>,
    pub decode_finished: Option<u64>,
    pub loudness_started: Option<u64>,
    pub loudness_finished: Option<u64>,
    pub background_loudness_started: Option<u64>,
    pub background_loudness_finished: Option<u64>,
    pub background_loudness_applied: Option<u64>,
    pub load_complete_applied: Option<u64>,
    pub output_prepare_started: Option<u64>,
    pub output_prepare_finished: Option<u64>,
    pub stream_build_started: Option<u64>,
    pub stream_build_finished: Option<u64>,
    pub stream_play_returned: Option<u64>,
    pub output_callback_after_play: Option<u64>,
    pub streaming_ready_play_requested: Option<u64>,
    pub streaming_ready_play_completed: Option<u64>,
    pub streaming_ready_play_start_playback: Option<u64>,
    pub streaming_ready_play_skipped: Option<u64>,
    pub first_callback_after_play: Option<u64>,
    pub first_position_advanced: Option<u64>,
    pub streaming_first_chunk: Option<u64>,
    pub streaming_ready_sent: Option<u64>,
    pub streaming_ready: Option<u64>,
    pub streaming_finished: Option<u64>,
    pub audio_command_stop_received: Option<u64>,
    pub audio_command_stop_completed: Option<u64>,
    pub audio_command_stop_for_load_received: Option<u64>,
    pub audio_command_stop_for_load_completed: Option<u64>,
    pub audio_command_streaming_ready_received: Option<u64>,
    pub audio_command_streaming_ready_completed: Option<u64>,
    pub audio_command_ensure_progress_received: Option<u64>,
    pub audio_command_ensure_progress_completed: Option<u64>,
    pub playback_recovery_requested: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct PlaybackPhaseDurations {
    pub load_request_ms: Option<u64>,
    pub seek_request_ms: Option<u64>,
    pub seek_request_returned_to_generation_applied_ms: Option<u64>,
    pub seek_generation_applied_to_decoder_open_start_ms: Option<u64>,
    pub seek_decoder_open_ms: Option<u64>,
    pub seek_decoder_open_finished_to_decoder_seek_start_ms: Option<u64>,
    pub seek_decoder_seek_ms: Option<u64>,
    pub seek_decoder_seek_finished_to_first_chunk_ms: Option<u64>,
    pub seek_first_chunk_to_ready_sent_ms: Option<u64>,
    pub seek_ready_sent_to_ready_ms: Option<u64>,
    pub seek_ready_to_first_position_advanced_ms: Option<u64>,
    pub seek_request_started_to_first_position_advanced_ms: Option<u64>,
    pub seek_request_returned_to_first_position_advanced_ms: Option<u64>,
    pub seek_generation_applied_to_first_position_advanced_ms: Option<u64>,
    pub seek_request_returned_to_streaming_ready_ms: Option<u64>,
    pub request_returned_to_decode_start_ms: Option<u64>,
    pub decode_ms: Option<u64>,
    pub decode_finished_to_loudness_start_ms: Option<u64>,
    pub loudness_ms: Option<u64>,
    pub background_loudness_ms: Option<u64>,
    pub background_loudness_finish_to_apply_ms: Option<u64>,
    pub loudness_finished_to_load_complete_applied_ms: Option<u64>,
    pub load_complete_applied_to_output_prepare_start_ms: Option<u64>,
    pub output_prepare_ms: Option<u64>,
    pub output_prepare_finished_to_stream_build_start_ms: Option<u64>,
    pub load_complete_applied_to_stream_build_start_ms: Option<u64>,
    pub stream_build_ms: Option<u64>,
    pub stream_play_to_output_callback_ms: Option<u64>,
    pub stream_play_to_first_callback_ms: Option<u64>,
    pub stream_play_to_first_position_advanced_ms: Option<u64>,
    pub request_started_to_first_position_advanced_ms: Option<u64>,
    pub request_returned_to_first_position_advanced_ms: Option<u64>,
    pub decode_finished_to_first_position_advanced_ms: Option<u64>,
    pub request_returned_to_streaming_ready_ms: Option<u64>,
    pub streaming_ready_to_first_position_advanced_ms: Option<u64>,
    pub streaming_ready_to_decode_finished_ms: Option<u64>,
}
fn phase_delta_ms(start: u64, end: u64) -> Option<u64> {
    if start > 0 && end >= start {
        Some(end - start)
    } else {
        None
    }
}
pub(super) fn build_playback_phase_diagnostics(data: &AppState) -> PlaybackPhaseDiagnostics {
    let shared_state = &data.player_shared;

    let load_request_started = shared_state
        .diagnostics
        .load_request_started_ms
        .load(Ordering::Relaxed);
    let load_request_returned = shared_state
        .diagnostics
        .load_request_returned_ms
        .load(Ordering::Relaxed);
    let seek_request_started = shared_state
        .diagnostics
        .seek_request_started_ms
        .load(Ordering::Relaxed);
    let seek_request_returned = shared_state
        .diagnostics
        .seek_request_returned_ms
        .load(Ordering::Relaxed);
    let seek_generation_applied = shared_state
        .diagnostics
        .seek_generation_applied_ms
        .load(Ordering::Relaxed);
    let seek_decoder_open_started = shared_state
        .diagnostics
        .seek_decoder_open_started_ms
        .load(Ordering::Relaxed);
    let seek_decoder_open_finished = shared_state
        .diagnostics
        .seek_decoder_open_finished_ms
        .load(Ordering::Relaxed);
    let seek_decoder_seek_started = shared_state
        .diagnostics
        .seek_decoder_seek_started_ms
        .load(Ordering::Relaxed);
    let seek_decoder_seek_finished = shared_state
        .diagnostics
        .seek_decoder_seek_finished_ms
        .load(Ordering::Relaxed);
    let seek_first_chunk = shared_state
        .diagnostics
        .seek_first_chunk_ms
        .load(Ordering::Relaxed);
    let seek_ready_sent = shared_state
        .diagnostics
        .seek_ready_sent_ms
        .load(Ordering::Relaxed);
    let seek_ready = shared_state
        .diagnostics
        .seek_ready_ms
        .load(Ordering::Relaxed);
    let seek_first_position_advanced = shared_state
        .diagnostics
        .seek_first_position_advanced_ms
        .load(Ordering::Relaxed);
    let decode_started = shared_state
        .diagnostics
        .decode_started_ms
        .load(Ordering::Relaxed);
    let decode_finished = shared_state
        .diagnostics
        .decode_finished_ms
        .load(Ordering::Relaxed);
    let loudness_started = shared_state
        .diagnostics
        .loudness_started_ms
        .load(Ordering::Relaxed);
    let loudness_finished = shared_state
        .diagnostics
        .loudness_finished_ms
        .load(Ordering::Relaxed);
    let background_loudness_started = shared_state
        .diagnostics
        .background_loudness_started_ms
        .load(Ordering::Relaxed);
    let background_loudness_finished = shared_state
        .diagnostics
        .background_loudness_finished_ms
        .load(Ordering::Relaxed);
    let background_loudness_applied = shared_state
        .diagnostics
        .background_loudness_applied_ms
        .load(Ordering::Relaxed);
    let load_complete_applied = shared_state
        .diagnostics
        .load_complete_applied_ms
        .load(Ordering::Relaxed);
    let output_prepare_started = shared_state
        .diagnostics
        .output_prepare_started_ms
        .load(Ordering::Relaxed);
    let output_prepare_finished = shared_state
        .diagnostics
        .output_prepare_finished_ms
        .load(Ordering::Relaxed);
    let stream_build_started = shared_state
        .diagnostics
        .stream_build_started_ms
        .load(Ordering::Relaxed);
    let stream_build_finished = shared_state
        .diagnostics
        .stream_build_finished_ms
        .load(Ordering::Relaxed);
    let stream_play_returned = shared_state
        .diagnostics
        .stream_play_returned_ms
        .load(Ordering::Relaxed);
    let output_callback_after_play = shared_state
        .realtime_metrics
        .output_callback_after_play_ms
        .load(Ordering::Relaxed);
    let streaming_ready_play_requested = shared_state
        .diagnostics
        .streaming_ready_play_requested_ms
        .load(Ordering::Relaxed);
    let streaming_ready_play_completed = shared_state
        .diagnostics
        .streaming_ready_play_completed_ms
        .load(Ordering::Relaxed);
    let streaming_ready_play_start_playback = shared_state
        .diagnostics
        .streaming_ready_play_start_playback_ms
        .load(Ordering::Relaxed);
    let streaming_ready_play_skipped = shared_state
        .diagnostics
        .streaming_ready_play_skipped_ms
        .load(Ordering::Relaxed);
    let first_callback_after_play = shared_state
        .realtime_metrics
        .first_callback_after_play_ms
        .load(Ordering::Relaxed);
    let first_position_advanced = shared_state
        .realtime_metrics
        .first_position_advanced_ms
        .load(Ordering::Relaxed);
    let streaming_first_chunk = shared_state
        .diagnostics
        .streaming_first_chunk_ms
        .load(Ordering::Relaxed);
    let streaming_ready_sent = shared_state
        .diagnostics
        .streaming_ready_sent_ms
        .load(Ordering::Relaxed);
    let streaming_ready = shared_state
        .diagnostics
        .streaming_ready_ms
        .load(Ordering::Relaxed);
    let streaming_finished = shared_state
        .diagnostics
        .streaming_finished_ms
        .load(Ordering::Relaxed);
    let audio_command_stop_received = shared_state
        .diagnostics
        .audio_command_stop_received_ms
        .load(Ordering::Relaxed);
    let audio_command_stop_completed = shared_state
        .diagnostics
        .audio_command_stop_completed_ms
        .load(Ordering::Relaxed);
    let audio_command_stop_for_load_received = shared_state
        .diagnostics
        .audio_command_stop_for_load_received_ms
        .load(Ordering::Relaxed);
    let audio_command_stop_for_load_completed = shared_state
        .diagnostics
        .audio_command_stop_for_load_completed_ms
        .load(Ordering::Relaxed);
    let audio_command_streaming_ready_received = shared_state
        .diagnostics
        .audio_command_streaming_ready_received_ms
        .load(Ordering::Relaxed);
    let audio_command_streaming_ready_completed = shared_state
        .diagnostics
        .audio_command_streaming_ready_completed_ms
        .load(Ordering::Relaxed);
    let audio_command_ensure_progress_received = shared_state
        .diagnostics
        .audio_command_ensure_progress_received_ms
        .load(Ordering::Relaxed);
    let audio_command_ensure_progress_completed = shared_state
        .diagnostics
        .audio_command_ensure_progress_completed_ms
        .load(Ordering::Relaxed);
    let playback_recovery_requested = shared_state
        .diagnostics
        .playback_recovery_requested_ms
        .load(Ordering::Relaxed);

    PlaybackPhaseDiagnostics {
        timestamps_ms: PlaybackPhaseTimestamps {
            load_request_started: non_zero_u64(load_request_started),
            load_request_returned: non_zero_u64(load_request_returned),
            seek_request_started: non_zero_u64(seek_request_started),
            seek_request_returned: non_zero_u64(seek_request_returned),
            seek_generation_applied: non_zero_u64(seek_generation_applied),
            seek_decoder_open_started: non_zero_u64(seek_decoder_open_started),
            seek_decoder_open_finished: non_zero_u64(seek_decoder_open_finished),
            seek_decoder_seek_started: non_zero_u64(seek_decoder_seek_started),
            seek_decoder_seek_finished: non_zero_u64(seek_decoder_seek_finished),
            seek_first_chunk: non_zero_u64(seek_first_chunk),
            seek_ready_sent: non_zero_u64(seek_ready_sent),
            seek_ready: non_zero_u64(seek_ready),
            seek_first_position_advanced: non_zero_u64(seek_first_position_advanced),
            decode_started: non_zero_u64(decode_started),
            decode_finished: non_zero_u64(decode_finished),
            loudness_started: non_zero_u64(loudness_started),
            loudness_finished: non_zero_u64(loudness_finished),
            background_loudness_started: non_zero_u64(background_loudness_started),
            background_loudness_finished: non_zero_u64(background_loudness_finished),
            background_loudness_applied: non_zero_u64(background_loudness_applied),
            load_complete_applied: non_zero_u64(load_complete_applied),
            output_prepare_started: non_zero_u64(output_prepare_started),
            output_prepare_finished: non_zero_u64(output_prepare_finished),
            stream_build_started: non_zero_u64(stream_build_started),
            stream_build_finished: non_zero_u64(stream_build_finished),
            stream_play_returned: non_zero_u64(stream_play_returned),
            output_callback_after_play: non_zero_u64(output_callback_after_play),
            streaming_ready_play_requested: non_zero_u64(streaming_ready_play_requested),
            streaming_ready_play_completed: non_zero_u64(streaming_ready_play_completed),
            streaming_ready_play_start_playback: non_zero_u64(streaming_ready_play_start_playback),
            streaming_ready_play_skipped: non_zero_u64(streaming_ready_play_skipped),
            first_callback_after_play: non_zero_u64(first_callback_after_play),
            first_position_advanced: non_zero_u64(first_position_advanced),
            streaming_first_chunk: non_zero_u64(streaming_first_chunk),
            streaming_ready_sent: non_zero_u64(streaming_ready_sent),
            streaming_ready: non_zero_u64(streaming_ready),
            streaming_finished: non_zero_u64(streaming_finished),
            audio_command_stop_received: non_zero_u64(audio_command_stop_received),
            audio_command_stop_completed: non_zero_u64(audio_command_stop_completed),
            audio_command_stop_for_load_received: non_zero_u64(
                audio_command_stop_for_load_received,
            ),
            audio_command_stop_for_load_completed: non_zero_u64(
                audio_command_stop_for_load_completed,
            ),
            audio_command_streaming_ready_received: non_zero_u64(
                audio_command_streaming_ready_received,
            ),
            audio_command_streaming_ready_completed: non_zero_u64(
                audio_command_streaming_ready_completed,
            ),
            audio_command_ensure_progress_received: non_zero_u64(
                audio_command_ensure_progress_received,
            ),
            audio_command_ensure_progress_completed: non_zero_u64(
                audio_command_ensure_progress_completed,
            ),
            playback_recovery_requested: non_zero_u64(playback_recovery_requested),
        },
        durations_ms: PlaybackPhaseDurations {
            load_request_ms: phase_delta_ms(load_request_started, load_request_returned),
            seek_request_ms: phase_delta_ms(seek_request_started, seek_request_returned),
            seek_request_returned_to_generation_applied_ms: phase_delta_ms(
                seek_request_returned,
                seek_generation_applied,
            ),
            seek_generation_applied_to_decoder_open_start_ms: phase_delta_ms(
                seek_generation_applied,
                seek_decoder_open_started,
            ),
            seek_decoder_open_ms: phase_delta_ms(
                seek_decoder_open_started,
                seek_decoder_open_finished,
            ),
            seek_decoder_open_finished_to_decoder_seek_start_ms: phase_delta_ms(
                seek_decoder_open_finished,
                seek_decoder_seek_started,
            ),
            seek_decoder_seek_ms: phase_delta_ms(
                seek_decoder_seek_started,
                seek_decoder_seek_finished,
            ),
            seek_decoder_seek_finished_to_first_chunk_ms: phase_delta_ms(
                seek_decoder_seek_finished,
                seek_first_chunk,
            ),
            seek_first_chunk_to_ready_sent_ms: phase_delta_ms(seek_first_chunk, seek_ready_sent),
            seek_ready_sent_to_ready_ms: phase_delta_ms(seek_ready_sent, seek_ready),
            seek_ready_to_first_position_advanced_ms: phase_delta_ms(
                seek_ready,
                seek_first_position_advanced,
            ),
            seek_request_started_to_first_position_advanced_ms: phase_delta_ms(
                seek_request_started,
                seek_first_position_advanced,
            ),
            seek_request_returned_to_first_position_advanced_ms: phase_delta_ms(
                seek_request_returned,
                seek_first_position_advanced,
            ),
            seek_generation_applied_to_first_position_advanced_ms: phase_delta_ms(
                seek_generation_applied,
                seek_first_position_advanced,
            ),
            seek_request_returned_to_streaming_ready_ms: phase_delta_ms(
                seek_request_returned,
                streaming_ready,
            ),
            request_returned_to_decode_start_ms: phase_delta_ms(
                load_request_returned,
                decode_started,
            ),
            decode_ms: phase_delta_ms(decode_started, decode_finished),
            decode_finished_to_loudness_start_ms: phase_delta_ms(decode_finished, loudness_started),
            loudness_ms: phase_delta_ms(loudness_started, loudness_finished),
            background_loudness_ms: phase_delta_ms(
                background_loudness_started,
                background_loudness_finished,
            ),
            background_loudness_finish_to_apply_ms: phase_delta_ms(
                background_loudness_finished,
                background_loudness_applied,
            ),
            loudness_finished_to_load_complete_applied_ms: phase_delta_ms(
                loudness_finished,
                load_complete_applied,
            ),
            load_complete_applied_to_output_prepare_start_ms: phase_delta_ms(
                load_complete_applied,
                output_prepare_started,
            ),
            output_prepare_ms: phase_delta_ms(output_prepare_started, output_prepare_finished),
            output_prepare_finished_to_stream_build_start_ms: phase_delta_ms(
                output_prepare_finished,
                stream_build_started,
            ),
            load_complete_applied_to_stream_build_start_ms: phase_delta_ms(
                load_complete_applied,
                stream_build_started,
            ),
            stream_build_ms: phase_delta_ms(stream_build_started, stream_build_finished),
            stream_play_to_output_callback_ms: phase_delta_ms(
                stream_play_returned,
                output_callback_after_play,
            ),
            stream_play_to_first_callback_ms: phase_delta_ms(
                stream_play_returned,
                first_callback_after_play,
            ),
            stream_play_to_first_position_advanced_ms: phase_delta_ms(
                stream_play_returned,
                first_position_advanced,
            ),
            request_started_to_first_position_advanced_ms: phase_delta_ms(
                load_request_started,
                first_position_advanced,
            ),
            request_returned_to_first_position_advanced_ms: phase_delta_ms(
                load_request_returned,
                first_position_advanced,
            ),
            decode_finished_to_first_position_advanced_ms: phase_delta_ms(
                decode_finished,
                first_position_advanced,
            ),
            request_returned_to_streaming_ready_ms: phase_delta_ms(
                load_request_returned,
                streaming_ready,
            ),
            streaming_ready_to_first_position_advanced_ms: phase_delta_ms(
                streaming_ready,
                first_position_advanced,
            ),
            streaming_ready_to_decode_finished_ms: phase_delta_ms(streaming_ready, decode_finished),
        },
    }
}
