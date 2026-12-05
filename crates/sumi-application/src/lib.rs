//! Shared application services, persistence and audio playback runtime for the
//! native desktop and optional API server. Audio/DSP primitives come from Core.

pub mod app_database;
pub mod application;
pub(crate) mod atomic_file;
pub mod audio_settings;
pub mod config;
pub mod credential_protection;
pub mod cue_sheet;
pub mod diagnostics;
pub mod download;
pub mod eq_preamp;
pub mod library_catalog;
pub mod metadata;
pub mod player;
pub mod playlist;
pub mod runtime;
pub mod settings;
pub(crate) mod source_policy;
pub mod stream_quality;
pub mod track_id;
pub mod track_metadata;
#[cfg(windows)]
pub mod wasapi_output;
pub mod webdav;

pub use audio_engine_core::{
    analysis, audio_block, decoder, dsp, loudness_db, pipeline, processor,
};

// Re-exports for convenience
pub use analysis::{LoudnessMeter, SpectrumAnalyzer, TruePeakDetector};
pub use audio_automix::{
    analyze_automix, AutomixAnalysis, AutomixAnalysisMode, AutomixAnalysisOptions,
};
pub use config::{LoudnessConfig, NormalizationMode};
pub use decoder::StreamingDecoder;
pub use loudness_db::{DatabaseStats, LoudnessDatabase, TrackLoudness, CURRENT_SCAN_VERSION};
pub use player::{AudioDeviceInfo, AudioPlayer, PlayerState, SharedState};
pub use processor::{
    AtomicLoudnessState, FFTConvolver, IirEqualizer, LoudnessInfo, LoudnessNormalizer, NoiseShaper,
    PeakLimiter, Resampler, StreamingResampler,
};
pub use track_id::TrackId;

// Only the unit-test executable installs the allocation guard. It is active
// inside explicit callback scopes and never changes production allocation.
#[cfg(all(test, debug_assertions))]
#[global_allocator]
static CALLBACK_TEST_ALLOCATOR: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

mod http_policy;
