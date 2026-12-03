use super::non_zero_u64;
use crate::player::SharedState;
use serde::Serialize;
use std::sync::atomic::Ordering;

#[derive(Debug, Serialize)]
pub struct PlaybackPhaseDiagnostics {
    pub timestamps_ms: PlaybackPhaseTimestamps,
    pub durations_ms: PlaybackPhaseDurations,
}

#[derive(Debug, Default, Serialize)]
pub struct PlaybackPhaseTimestamps {
    pub load_request_started: Option<u64>,
    pub load_request_returned: Option<u64>,
    pub seek_request_started: Option<u64>,
    pub seek_request_returned: Option<u64>,
    pub seek_generation_applied: Option<u64>,
    pub seek_first_chunk: Option<u64>,
    pub seek_ready_sent: Option<u64>,
    pub seek_ready: Option<u64>,
    pub seek_first_position_advanced: Option<u64>,
    pub loudness_started: Option<u64>,
    pub loudness_finished: Option<u64>,
    pub load_complete_applied: Option<u64>,
    pub output_prepare_started: Option<u64>,
    pub output_prepare_finished: Option<u64>,
    pub stream_build_started: Option<u64>,
    pub stream_build_finished: Option<u64>,
    pub stream_play_returned: Option<u64>,
    pub output_callback_after_play: Option<u64>,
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
}

#[derive(Debug, Serialize)]
pub struct PlaybackPhaseDurations {
    pub load_request_ms: Option<u64>,
    pub seek_request_ms: Option<u64>,
    pub seek_request_returned_to_generation_applied_ms: Option<u64>,
    pub seek_first_chunk_to_ready_sent_ms: Option<u64>,
    pub seek_ready_sent_to_ready_ms: Option<u64>,
    pub seek_ready_to_first_position_advanced_ms: Option<u64>,
    pub seek_request_started_to_first_position_advanced_ms: Option<u64>,
    pub seek_request_returned_to_first_position_advanced_ms: Option<u64>,
    pub seek_generation_applied_to_first_position_advanced_ms: Option<u64>,
    pub seek_request_returned_to_streaming_ready_ms: Option<u64>,
    pub loudness_ms: Option<u64>,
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
    pub request_returned_to_streaming_ready_ms: Option<u64>,
    pub streaming_ready_to_first_position_advanced_ms: Option<u64>,
}

impl PlaybackPhaseTimestamps {
    /// Samples each phase once. Concurrent playback updates may leave phases absent
    /// or out of order; duration projection rejects those incomplete intervals.
    pub(super) fn capture(shared: &SharedState) -> Self {
        let phases = &shared.diagnostics;
        let realtime = &shared.realtime_metrics;
        let timestamp =
            |value: &std::sync::atomic::AtomicU64| non_zero_u64(value.load(Ordering::Relaxed));
        Self {
            load_request_started: timestamp(&phases.load_request_started_ms),
            load_request_returned: timestamp(&phases.load_request_returned_ms),
            seek_request_started: timestamp(&phases.seek_request_started_ms),
            seek_request_returned: timestamp(&phases.seek_request_returned_ms),
            seek_generation_applied: timestamp(&phases.seek_generation_applied_ms),
            seek_first_chunk: timestamp(&phases.seek_first_chunk_ms),
            seek_ready_sent: timestamp(&phases.seek_ready_sent_ms),
            seek_ready: timestamp(&phases.seek_ready_ms),
            seek_first_position_advanced: timestamp(&phases.seek_first_position_advanced_ms),
            loudness_started: timestamp(&phases.loudness_started_ms),
            loudness_finished: timestamp(&phases.loudness_finished_ms),
            load_complete_applied: timestamp(&phases.load_complete_applied_ms),
            output_prepare_started: timestamp(&phases.output_prepare_started_ms),
            output_prepare_finished: timestamp(&phases.output_prepare_finished_ms),
            stream_build_started: timestamp(&phases.stream_build_started_ms),
            stream_build_finished: timestamp(&phases.stream_build_finished_ms),
            stream_play_returned: timestamp(&phases.stream_play_returned_ms),
            output_callback_after_play: timestamp(&realtime.output_callback_after_play_ms),
            first_callback_after_play: timestamp(&realtime.first_callback_after_play_ms),
            first_position_advanced: timestamp(&realtime.first_position_advanced_ms),
            streaming_first_chunk: timestamp(&phases.streaming_first_chunk_ms),
            streaming_ready_sent: timestamp(&phases.streaming_ready_sent_ms),
            streaming_ready: timestamp(&phases.streaming_ready_ms),
            streaming_finished: timestamp(&phases.streaming_finished_ms),
            audio_command_stop_received: timestamp(&phases.audio_command_stop_received_ms),
            audio_command_stop_completed: timestamp(&phases.audio_command_stop_completed_ms),
            audio_command_stop_for_load_received: timestamp(
                &phases.audio_command_stop_for_load_received_ms,
            ),
            audio_command_stop_for_load_completed: timestamp(
                &phases.audio_command_stop_for_load_completed_ms,
            ),
            audio_command_streaming_ready_received: timestamp(
                &phases.audio_command_streaming_ready_received_ms,
            ),
            audio_command_streaming_ready_completed: timestamp(
                &phases.audio_command_streaming_ready_completed_ms,
            ),
        }
    }

    fn durations(&self) -> PlaybackPhaseDurations {
        PlaybackPhaseDurations {
            load_request_ms: phase_delta_ms(self.load_request_started, self.load_request_returned),
            seek_request_ms: phase_delta_ms(self.seek_request_started, self.seek_request_returned),
            seek_request_returned_to_generation_applied_ms: phase_delta_ms(
                self.seek_request_returned,
                self.seek_generation_applied,
            ),
            seek_first_chunk_to_ready_sent_ms: phase_delta_ms(
                self.seek_first_chunk,
                self.seek_ready_sent,
            ),
            seek_ready_sent_to_ready_ms: phase_delta_ms(self.seek_ready_sent, self.seek_ready),
            seek_ready_to_first_position_advanced_ms: phase_delta_ms(
                self.seek_ready,
                self.seek_first_position_advanced,
            ),
            seek_request_started_to_first_position_advanced_ms: phase_delta_ms(
                self.seek_request_started,
                self.seek_first_position_advanced,
            ),
            seek_request_returned_to_first_position_advanced_ms: phase_delta_ms(
                self.seek_request_returned,
                self.seek_first_position_advanced,
            ),
            seek_generation_applied_to_first_position_advanced_ms: phase_delta_ms(
                self.seek_generation_applied,
                self.seek_first_position_advanced,
            ),
            seek_request_returned_to_streaming_ready_ms: phase_delta_ms(
                self.seek_request_returned,
                self.streaming_ready,
            ),
            loudness_ms: phase_delta_ms(self.loudness_started, self.loudness_finished),
            loudness_finished_to_load_complete_applied_ms: phase_delta_ms(
                self.loudness_finished,
                self.load_complete_applied,
            ),
            load_complete_applied_to_output_prepare_start_ms: phase_delta_ms(
                self.load_complete_applied,
                self.output_prepare_started,
            ),
            output_prepare_ms: phase_delta_ms(
                self.output_prepare_started,
                self.output_prepare_finished,
            ),
            output_prepare_finished_to_stream_build_start_ms: phase_delta_ms(
                self.output_prepare_finished,
                self.stream_build_started,
            ),
            load_complete_applied_to_stream_build_start_ms: phase_delta_ms(
                self.load_complete_applied,
                self.stream_build_started,
            ),
            stream_build_ms: phase_delta_ms(self.stream_build_started, self.stream_build_finished),
            stream_play_to_output_callback_ms: phase_delta_ms(
                self.stream_play_returned,
                self.output_callback_after_play,
            ),
            stream_play_to_first_callback_ms: phase_delta_ms(
                self.stream_play_returned,
                self.first_callback_after_play,
            ),
            stream_play_to_first_position_advanced_ms: phase_delta_ms(
                self.stream_play_returned,
                self.first_position_advanced,
            ),
            request_started_to_first_position_advanced_ms: phase_delta_ms(
                self.load_request_started,
                self.first_position_advanced,
            ),
            request_returned_to_first_position_advanced_ms: phase_delta_ms(
                self.load_request_returned,
                self.first_position_advanced,
            ),
            request_returned_to_streaming_ready_ms: phase_delta_ms(
                self.load_request_returned,
                self.streaming_ready,
            ),
            streaming_ready_to_first_position_advanced_ms: phase_delta_ms(
                self.streaming_ready,
                self.first_position_advanced,
            ),
        }
    }
}

impl From<PlaybackPhaseTimestamps> for PlaybackPhaseDiagnostics {
    fn from(timestamps_ms: PlaybackPhaseTimestamps) -> Self {
        Self {
            durations_ms: timestamps_ms.durations(),
            timestamps_ms,
        }
    }
}

fn phase_delta_ms(start: Option<u64>, end: Option<u64>) -> Option<u64> {
    end?.checked_sub(start?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_follow_the_sampled_load_and_seek_timeline() {
        let phases = PlaybackPhaseDiagnostics::from(PlaybackPhaseTimestamps {
            load_request_started: Some(100),
            load_request_returned: Some(102),
            streaming_ready: Some(110),
            stream_play_returned: Some(115),
            output_callback_after_play: Some(117),
            first_position_advanced: Some(119),
            seek_request_started: Some(200),
            seek_request_returned: Some(201),
            seek_generation_applied: Some(203),
            seek_ready: Some(215),
            seek_first_position_advanced: Some(220),
            ..PlaybackPhaseTimestamps::default()
        });

        assert_eq!(phases.durations_ms.load_request_ms, Some(2));
        assert_eq!(
            phases.durations_ms.stream_play_to_output_callback_ms,
            Some(2)
        );
        assert_eq!(
            phases
                .durations_ms
                .request_started_to_first_position_advanced_ms,
            Some(19)
        );
        assert_eq!(
            phases
                .durations_ms
                .seek_request_returned_to_generation_applied_ms,
            Some(2)
        );
        assert_eq!(
            phases.durations_ms.seek_ready_to_first_position_advanced_ms,
            Some(5)
        );
        assert_eq!(
            phases
                .durations_ms
                .seek_request_started_to_first_position_advanced_ms,
            Some(20)
        );
    }

    #[test]
    fn incomplete_or_reversed_phases_have_no_duration() {
        let phases = PlaybackPhaseDiagnostics::from(PlaybackPhaseTimestamps {
            load_request_started: Some(100),
            load_request_returned: Some(90),
            loudness_started: Some(120),
            loudness_finished: Some(120),
            ..PlaybackPhaseTimestamps::default()
        });

        assert_eq!(phases.durations_ms.load_request_ms, None);
        assert_eq!(phases.durations_ms.output_prepare_ms, None);
        assert_eq!(phases.durations_ms.loudness_ms, Some(0));
    }
}
