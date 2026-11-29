use super::*;
use crate::player::state::{
    RetiredAudioResource, EVENT_PLAYBACK_SEEKED, EVENT_TRACK_EOF, OUTCOME_ABANDONED,
};
use crate::player::streaming::rt_view::{
    AppliedWindowSeek, StreamingRtView, WindowSeekKind, WindowSeekResult,
};

pub(in crate::player::callback) const TEST_CHANNELS: usize = 2;
pub(in crate::player::callback) const TEST_SAMPLE_RATE: u32 = 44_100;
pub(in crate::player::callback) const TEST_FRAMES: usize = 512;

pub(in crate::player::callback) fn build_test_buffer(frames: usize, channels: usize) -> Vec<f64> {
    (0..frames * channels)
        .map(|sample| (sample as f64 % 17.0) / 17.0 - 0.5)
        .collect()
}

pub(in crate::player::callback) fn install_test_stream(
    shared: &SharedState,
    samples: &[f64],
    channels: usize,
    sample_rate: u32,
) {
    crate::player::bench_support::install_pcm_window_for_bench(
        shared,
        samples,
        channels,
        sample_rate,
    );
    shared.state.store(PlayerState::Playing);
}

pub(in crate::player::callback) fn prepare_playing_shared(
    frames: usize,
    channels: usize,
) -> SharedState {
    let shared = SharedState::new();
    let samples = build_test_buffer(frames, channels);
    install_test_stream(&shared, &samples, channels, TEST_SAMPLE_RATE);
    shared
}
use super::{output::*, transport::*};
use crate::player::streaming::memory::DecodedMemoryOwner;
use crate::processor::*;

mod gapless;

mod seek;

mod window;

mod spectrum;
