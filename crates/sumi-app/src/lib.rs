//! Application services, persistence and audio orchestration shared by the native
//! desktop and optional HTTP adapter. Audio/DSP primitives come from Core.

pub mod app_database;
pub mod application;
pub mod audio_settings;
#[doc(hidden)]
pub mod bench_gate;
#[doc(hidden)]
pub mod bench_provenance;
pub mod config;
pub mod cue_sheet;
pub mod diagnostics;
pub mod eq_preamp;
pub mod metadata;
pub mod migration;
pub mod player;
pub mod playlist;
pub mod runtime;
pub mod settings;
pub(crate) mod source_policy;
pub mod track_id;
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
