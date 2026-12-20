//! Audio Player Module
//!
//! Native audio playback using cpal with lock-free DSP processing.
//! Uses f64 full-stack path for maximum transparency.

mod ab_loop;
mod audio_thread;
#[doc(hidden)]
pub mod bench_support;
pub(crate) mod callback;
mod command_handlers;
mod dsp;
mod effects_api;
mod fade;
#[cfg(test)]
pub(crate) use fade::{FadeControl, FadeEnvelope};
mod fir_eq_api;
mod gapless;
mod loading;
mod output_stream;
mod playback_config;
mod preload;
pub(crate) mod resample_stream;
pub(crate) mod settings_runtime;
mod source_access;
mod spectrum;
mod state;
pub(crate) mod streaming;
mod stretch;
pub use stretch::stream::Controls as PlaybackSpeed;
mod track_loudness;
#[cfg(windows)]
mod wasapi_loop;
mod workers;

pub use ab_loop::{AbLoopAction, AbLoopError, AbLoopMode, AbLoopSnapshot};

/// Whether the current target supports WASAPI-exclusive output.
pub const SUPPORTS_WASAPI_EXCLUSIVE_OUTPUT: bool = cfg!(windows);

// Re-exports
pub use callback::{CallbackContext, CallbackScratch, FinalNoiseShaper, audio_callback_lockfree};
pub use dsp::{DspContextParameters, LockfreeDspContext};
pub use gapless::GaplessManager;
pub(crate) use preload::{
    PendingPromotionReadiness, current_preload_readiness, pending_promotion_readiness,
};
pub use source_access::MediaSourceAccess;
pub use spectrum::{SPECTRUM_BINS, SpectrumBatch, SpectrumFrame};
#[cfg(test)]
pub(crate) use state::PreloadClaimPhase;
#[cfg(not(test))]
use state::PreloadClaimPhase;
pub(crate) use state::{
    GaplessCompletion, GaplessTrackPublicationAttempt, PendingPreloadReadiness,
};

pub(crate) use state::EVENT_PRELOAD_FAILED;
pub(crate) use state::EVENT_TRANSPORT_INVALIDATED;
#[cfg(test)]
pub(crate) use state::RetiredAudioResource;
pub use state::{
    AtomicPlayerState, AudioCommand, AudioDeviceInfo, CachedLoudness, EVENT_LOAD_COMPLETE,
    EVENT_LOAD_ERROR, EVENT_NEEDS_PRELOAD, EVENT_NEEDS_PRELOAD_RESET, EVENT_PLAYBACK_ENDED,
    EVENT_PLAYBACK_HISTORY_UPDATED, EVENT_PLAYBACK_PAUSED, EVENT_PLAYBACK_SEEKED,
    EVENT_PLAYBACK_STARTED, EVENT_PLAYBACK_STOPPED, EVENT_QUEUE_UPDATED, EVENT_TRACK_CHANGED,
    EVENT_TRACK_EOF, OUTCOME_ABANDONED, OUTCOME_ACTIVATED, OUTCOME_IDLE, OutputInfo, PlayerState,
    RepeatMode, SharedState, ShuffleMode,
};

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::{self, JoinHandle};

use cpal::traits::{DeviceTrait, HostTrait};
use crossbeam::channel::{Sender, unbounded};
use parking_lot::Mutex;

use crate::config::EngineSettings;
use crate::loudness_db::LoudnessDatabase;
use crate::processor::{
    AtomicCrossfeedParams,
    AtomicDynamicLoudnessParams,
    AtomicDynamicLoudnessTelemetry, // Lock-free parameters
    AtomicIirEqParams,
    AtomicNoiseShaperParams,
    AtomicPeakLimiterParams,
    AtomicSaturationParams,
    LoudnessNormalizer,
};

// Import internal modules
use audio_thread::{AudioThreadStartup, audio_thread_main};
use spectrum::{SpectrumWindows, spectrum_thread_main};

/// The main audio player - thread-safe wrapper
pub struct AudioPlayer {
    shared_state: Arc<SharedState>,
    cmd_tx: Sender<AudioCommand>,
    audio_thread: Option<JoinHandle<()>>,
    spectrum_thread: Option<JoinHandle<()>>,
    workers: Arc<workers::Workers>,
    producer_admission: streaming::producer::ProducerAdmission,

    // Loudness normalizer for main thread operations
    loudness_normalizer: Arc<Mutex<LoudnessNormalizer>>,

    // ═══════════════════════════════════════════════════════════════
    // Lock-free Parameter Structures
    // These allow main thread to set parameters without blocking audio thread
    // ═══════════════════════════════════════════════════════════════
    /// Lock-free EQ parameters - use this for real-time EQ updates
    pub lockfree_eq_params: Arc<AtomicIirEqParams>,
    pub lockfree_eq_preamp_params: Arc<crate::processor::AtomicEqPreampParams>,
    eq_runtime_configuration: Option<fir_eq_api::EqRuntimeConfiguration>,
    /// Lock-free saturation parameters
    pub lockfree_saturation_params: Arc<AtomicSaturationParams>,
    /// Lock-free crossfeed parameters
    pub lockfree_crossfeed_params: Arc<AtomicCrossfeedParams>,
    /// Lock-free peak limiter parameters
    pub lockfree_limiter_params: Arc<AtomicPeakLimiterParams>,
    /// Lock-free noise shaper parameters
    pub lockfree_noise_shaper_params: Arc<AtomicNoiseShaperParams>,
    /// Lock-free dynamic loudness parameters
    pub lockfree_dynamic_loudness_params: Arc<AtomicDynamicLoudnessParams>,
    /// Real-time dynamic loudness telemetry from audio thread
    dynamic_loudness_telemetry: Arc<AtomicDynamicLoudnessTelemetry>,

    // Tracks whether the current settings target uses FIR for EQ handoffs.
    fir_eq_enabled: bool,

    config: EngineSettings,
    settings_revision: u64,
    current_load_cancel: Option<workers::SetupCancellation>,
    loudness_db: Option<Arc<LoudnessDatabase>>,
    ab_loop: Mutex<ab_loop::AbLoopState>,
    pub(crate) stop_after_current: bool,
}

use crate::source_policy::looks_like_http_url as is_remote_http_path;

impl AudioPlayer {
    pub fn set_playback_speed(&self, controls: PlaybackSpeed) -> Result<(), String> {
        let shared = &self.shared_state;
        let rate = shared.sample_rate.load(Ordering::Acquire) as u32;
        let channels = shared.channels.load(Ordering::Acquire);
        if !controls.bypass()
            && (![44_100, 48_000, 96_000].contains(&rate) || !(1..=2).contains(&channels))
        {
            return Err("Playback speed supports 44.1, 48 or 96 kHz mono/stereo sources".into());
        }
        if !controls.bypass()
            && let Some(rt) = shared.streaming.windowed_session_rt.load().as_ref()
        {
            stretch::playback::validate_window(rt, rate)?;
        }
        shared.stretch.set(controls)
    }

    pub fn new(config: EngineSettings) -> Result<Self, String> {
        Self::with_loudness_database(config, None)
    }

    pub fn with_loudness_database(
        config: EngineSettings,
        loudness_db: Option<Arc<LoudnessDatabase>>,
    ) -> Result<Self, String> {
        Self::with_runtime(config, loudness_db)
    }

    pub(crate) fn with_runtime(
        config: EngineSettings,
        loudness_db: Option<Arc<LoudnessDatabase>>,
    ) -> Result<Self, String> {
        let initial_config = config.clone();
        log::info!("Initializing AudioPlayer (lock-free mode)...");
        let shared_state = Arc::new(SharedState::new());
        let (cmd_tx, cmd_rx) = unbounded::<AudioCommand>();

        let thread_state = Arc::clone(&shared_state);

        let loudness_normalizer = Arc::new(Mutex::new(
            LoudnessNormalizer::new(2, 44100, config.loudness.clone())
                .map_err(|error| format!("Failed to initialize loudness normalizer: {error}"))?,
        ));
        let loudness_state = loudness_normalizer.lock().atomic_state();

        let spec_state = Arc::clone(&shared_state);
        let spec_analyzer = SpectrumWindows::new(48_000)
            .map_err(|error| format!("Failed to initialize spectrum analyzer: {error}"))?;
        let streaming_reaper = streaming::producer::ProducerReaper::new()
            .map_err(|error| format!("Start streaming producer reaper: {error}"))?;
        let producer_admission = streaming_reaper.admission();
        let spectrum_thread = thread::Builder::new()
            .name("sumi-spectrum".into())
            .spawn(move || {
                spectrum_thread_main(spec_state, spec_analyzer);
            })
            .map_err(|error| format!("Start spectrum worker: {error}"))?;

        // ═══════════════════════════════════════════════════════════════
        // Initialize lock-free parameter structures
        // ═══════════════════════════════════════════════════════════════
        let lockfree_eq_params = Arc::new(AtomicIirEqParams::new());
        let lockfree_eq_preamp_params = Arc::new(crate::processor::AtomicEqPreampParams::new());
        let lockfree_saturation_params = Arc::new(AtomicSaturationParams::new());
        let lockfree_crossfeed_params = Arc::new(AtomicCrossfeedParams::new());
        let lockfree_limiter_params = Arc::new(AtomicPeakLimiterParams::new());
        let lockfree_noise_shaper_params = Arc::new(AtomicNoiseShaperParams::new());
        let lockfree_dynamic_loudness_params = Arc::new(AtomicDynamicLoudnessParams::new());
        let dynamic_loudness_telemetry = Arc::new(AtomicDynamicLoudnessTelemetry::new());

        // ═══════════════════════════════════════════════════════════════
        // Spawn audio thread (lock-free only)
        // ═══════════════════════════════════════════════════════════════
        let lf_eq = Arc::clone(&lockfree_eq_params);
        let lf_eq_preamp = Arc::clone(&lockfree_eq_preamp_params);
        let lf_sat = Arc::clone(&lockfree_saturation_params);
        let lf_cross = Arc::clone(&lockfree_crossfeed_params);
        let lf_limiter = Arc::clone(&lockfree_limiter_params);
        let lf_vol = Arc::clone(&shared_state.volume_params);
        let lf_ns = Arc::clone(&lockfree_noise_shaper_params);
        let lf_dl = Arc::clone(&lockfree_dynamic_loudness_params);
        let lf_dl_telemetry = Arc::clone(&dynamic_loudness_telemetry);
        let lf_loudness_state = Arc::clone(&loudness_state);
        let phase_response = config.phase_response;
        let target_lufs = config.loudness.target_lufs;
        let replaygain_reference_lufs = config.loudness.replaygain_reference_lufs;

        let workers = Arc::new(workers::Workers::default());
        let audio_thread = thread::Builder::new()
            .name("sumi-audio".into())
            .spawn(move || {
                audio_thread_main(AudioThreadStartup {
                    streaming_reaper,
                    cmd_rx,
                    shared_state: thread_state,
                    eq_params: lf_eq,
                    eq_preamp_params: lf_eq_preamp,
                    saturation_params: lf_sat,
                    crossfeed_params: lf_cross,
                    limiter_params: lf_limiter,
                    volume_params: lf_vol,
                    noise_shaper_params: lf_ns,
                    dynamic_loudness_params: lf_dl,
                    dynamic_loudness_telemetry: lf_dl_telemetry,
                    loudness_state: lf_loudness_state,
                    phase_response,
                    target_lufs,
                    replaygain_reference_lufs,
                });
            })
            .map_err(|error| format!("Start audio worker: {error}"));
        let audio_thread = match audio_thread {
            Ok(thread) => thread,
            Err(error) => {
                shared_state.streaming.spectrum.stop();
                let _ = spectrum_thread.join();
                return Err(error);
            }
        };

        let mut player = Self {
            shared_state,
            cmd_tx,
            audio_thread: Some(audio_thread),
            spectrum_thread: Some(spectrum_thread),
            workers,
            producer_admission,
            loudness_normalizer,
            // Lock-free parameters
            lockfree_eq_params,
            lockfree_eq_preamp_params,
            eq_runtime_configuration: None,
            ab_loop: Mutex::new(ab_loop::AbLoopState::default()),
            stop_after_current: false,
            lockfree_saturation_params,
            lockfree_crossfeed_params,
            lockfree_limiter_params,
            lockfree_noise_shaper_params,
            lockfree_dynamic_loudness_params,
            dynamic_loudness_telemetry,
            fir_eq_enabled: false,
            config,
            settings_revision: 0,
            current_load_cancel: None,
            loudness_db,
        };
        player.initialize_settings(&initial_config)?;
        Ok(player)
    }

    #[cfg(test)]
    pub(crate) fn wait_for_commands(&self) {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.cmd_tx
            .send(AudioCommand::Fence(tx))
            .expect("send audio fence");
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("audio owner must finish prior commands");
    }

    pub fn list_devices() -> Vec<AudioDeviceInfo> {
        log::info!("Listing audio devices...");
        let host = cpal::default_host();
        let host_name = host.id().name();
        let mut device_records = Vec::new();
        let default_device = host.default_output_device();
        let default_name = default_device.as_ref().and_then(|d| d.name().ok());

        if let Ok(output_devices) = host.output_devices() {
            for (idx, device) in output_devices.enumerate() {
                if let Ok(name) = device.name() {
                    let config = device.default_output_config().ok();
                    let is_default = Some(&name) == default_name.as_ref();
                    device_records.push((idx, name, is_default, config.map(|c| c.sample_rate().0)));
                }
            }
        }

        let mut name_counts = std::collections::HashMap::new();
        for (_, name, _, _) in &device_records {
            *name_counts.entry(name.clone()).or_insert(0usize) += 1;
        }
        #[cfg(windows)]
        let wasapi_ids = Self::wasapi_output_ids_by_name();

        let all_devices: Vec<_> = device_records
            .into_iter()
            .map(|(id, name, is_default, sample_rate)| {
                let unique_name = name_counts.get(&name) == Some(&1);
                #[cfg(windows)]
                let stable_id = if host_name.eq_ignore_ascii_case("WASAPI") {
                    unique_name
                        .then(|| wasapi_ids.get(&name).filter(|ids| ids.len() == 1))
                        .flatten()
                        .and_then(|ids| ids.first())
                        .cloned()
                } else {
                    unique_name.then(|| format!("{host_name}::{name}"))
                };
                #[cfg(not(windows))]
                let stable_id = unique_name.then(|| format!("{host_name}::{name}"));
                AudioDeviceInfo {
                    id,
                    name,
                    stable_id,
                    is_default,
                    sample_rate,
                }
            })
            .collect();

        if all_devices.is_empty() {
            log::warn!("No audio output devices found!");
        } else {
            log::info!("Found {} audio devices", all_devices.len());
        }

        all_devices
    }

    #[cfg(windows)]
    fn wasapi_output_ids_by_name() -> std::collections::HashMap<String, Vec<String>> {
        let mut devices_by_name = std::collections::HashMap::new();
        if wasapi::initialize_mta().0 < 0 {
            return devices_by_name;
        }
        if let Ok(enumerator) = wasapi::DeviceEnumerator::new()
            && let Ok(devices) = enumerator.get_device_collection(&wasapi::Direction::Render)
            && let Ok(count) = devices.get_nbr_devices()
        {
            for index in 0..count {
                let Ok(device) = devices.get_device_at_index(index) else {
                    continue;
                };
                let (Ok(name), Ok(id)) = (device.get_friendlyname(), device.get_id()) else {
                    continue;
                };
                devices_by_name
                    .entry(name)
                    .or_insert_with(Vec::new)
                    .push(id);
            }
        }
        wasapi::deinitialize();
        devices_by_name
    }

    pub fn select_device(&mut self, device_id: Option<usize>) -> Result<(), String> {
        self.config.device_id = device_id;
        let id_value = device_id.map(|i| i as i64).unwrap_or(-1);
        self.shared_state
            .device_id
            .store(id_value, Ordering::Relaxed);
        self.shared_state
            .settings_runtime
            .output_requested
            .write()
            .device_id = device_id;
        log::info!("Device selected: {:?}", device_id);
        Ok(())
    }

    pub(crate) fn reinitialize_output(&self) -> Result<(), String> {
        if !matches!(
            self.shared_state.state.load(),
            PlayerState::Playing | PlayerState::Paused
        ) || self.shared_state.sample_rate.load(Ordering::Relaxed) == 0
        {
            return Ok(());
        }
        self.cmd_tx
            .send(AudioCommand::ReinitializeOutput)
            .map_err(|error| format!("Failed to queue output reinitialization: {error}"))
    }

    pub fn load(&mut self, path: &str) -> Result<(), String> {
        self.load_with_source_access(path, &MediaSourceAccess::public_only())
    }

    pub(crate) fn load_with_source_access(
        &mut self,
        path: &str,
        access: &MediaSourceAccess,
    ) -> Result<(), String> {
        self.load_with_source_access_inner(path, path, access, None, false, 0.0)
    }

    pub(crate) fn load_with_source_identity_and_range(
        &mut self,
        path: &str,
        identity_path: &str,
        access: &MediaSourceAccess,
        frame_range_ticks: Option<(u64, Option<u64>)>,
        autoplay: bool,
        start_position: f64,
    ) -> Result<(), String> {
        self.load_with_source_access_inner(
            path,
            identity_path,
            access,
            frame_range_ticks,
            autoplay,
            start_position,
        )
    }

    fn load_with_source_access_inner(
        &mut self,
        path: &str,
        identity_path: &str,
        access: &MediaSourceAccess,
        frame_range_ticks: Option<(u64, Option<u64>)>,
        autoplay: bool,
        start_position: f64,
    ) -> Result<(), String> {
        log::info!(
            "Loading track async (credentials={}): {}",
            access.has_credentials(),
            path
        );
        let workers = Arc::clone(&self.workers);
        let shared = Arc::clone(&self.shared_state);
        // One commit: a publication of the outgoing load either completed
        // before this reset or finds the new generation and is dropped. Taken
        // before the worker reservation, the order the audio thread uses.
        let commit = shared.loading.load_publication.lock();
        let producer_slot = self
            .producer_admission
            .try_acquire()
            .map_err(|error| error.to_string())?;
        let reservation = workers.reserve(workers::Kind::Decode)?;
        let setup_cancel = reservation.cancellation();
        let load_cancel = setup_cancel.token();
        let generation = {
            let _commit = commit;
            if !GaplessManager::discard_preload(&shared) {
                return Err("Gapless transition was already claimed; retry the track load".into());
            }
            self.clear_ab_loop_for_load();
            self.stop_for_track_load(true)?;
            self.retire_current_load();

            self.current_load_cancel = Some(setup_cancel.clone());
            let generation = shared.next_load_generation();
            shared.begin_source_open(start_position);
            self.begin_loading_track(identity_path, autoplay);
            generation
        };

        let path_owned = path.to_string();
        let identity_path_owned = identity_path.to_string();
        let access_owned = access.clone();
        let shared_state = Arc::clone(&self.shared_state);
        let cmd_tx = self.cmd_tx.clone();
        let config = self.config.clone();
        let settings_revision = self.settings_revision;
        let loudness_db = self.loudness_db.clone();

        // All playback loads use the bounded windowed decoder.
        let started = reservation.spawn(move || {
            use crate::player::streaming::source::StreamSourceFactory;

            let result = (|| {
                let open_request = crate::player::streaming::source::OpenRequest {
                    generation,
                    intent: crate::player::streaming::source::StreamOpenIntent::InitialPlayback,
                    path: std::path::Path::new(&path_owned),
                    cancel: load_cancel.clone(),
                    source_access: &access_owned,
                    expected_identity: None,
                    fetch_policy: if is_remote_http_path(&path_owned) {
                        crate::player::streaming::source::StreamFetchPolicy::AllowRemote
                    } else {
                        crate::player::streaming::source::StreamFetchPolicy::LocalOnly
                    },
                };
                let opened = if is_remote_http_path(&path_owned) {
                    crate::player::streaming::source::RemoteHttpSourceFactory.open(open_request)
                } else {
                    crate::player::streaming::source::LocalFileSourceFactory.open(open_request)
                }
                .map_err(|error| error.to_string())?;
                let capacity_bytes = usize::try_from(config.streaming_pcm_window_limit_mib)
                    .ok()
                    .and_then(|mib| mib.checked_mul(1024 * 1024))
                    .ok_or_else(|| "streaming PCM window capacity overflow".to_string())?;
                let session = crate::player::streaming::session::PersistentStreamingSession::start_local_with_capacity_and_range(
                    opened,
                    capacity_bytes,
                    crate::player::streaming::session::LocalSessionConfig {
                        target_output_sample_rate: config.target_samplerate,
                        epoch: 1,
                        origin_frame: 0,
                        phase_response: config.phase_response,
                        resample_quality: config.resample_quality,
                        window_owner: crate::player::streaming::memory::DecodedMemoryOwner::ActiveWindow,
                    },
                    frame_range_ticks,
                    producer_slot,
                )
                .map_err(|error| error.to_string())?;
                // Resolve loudness before publication. The windowed decoder
                // keeps memory bounded independently of track duration.
                let cached_loudness = loading::cached_loudness_from_db(
                    loudness_db.as_deref(),
                    &identity_path_owned,
                    &access_owned,
                );
                if !setup_cancel.hand_off() {
                    return Ok(());
                }
                cmd_tx
                    .send(AudioCommand::InstallWindowedSession {
                        generation,
                        settings_revision,
                        autoplay,
                        start_position,
                        cached_loudness,
                        session: Box::new(session),
                    })
                    .map_err(|error| error.to_string())
            })();

            // Early outs only. The audio thread commits or drops the result
            // against the generation when it handles the command.
            let is_current = shared_state.loading.load_generation.load(Ordering::Acquire) == generation;

            match result {
                Ok(()) => {}
                Err(e) => {
                    if load_cancel.is_cancelled() || !is_current {
                        log::info!(
                            "Async load cancelled for '{}' (generation {}): {}",
                            path_owned,
                            generation,
                            e
                        );
                        return;
                    }
                    log::error!("Async load failed for '{}': {}", identity_path_owned, e);
                    #[cfg(test)]
                    shared_state.before_publish(state::PublishPoint::LoadWorkerError);
                    if let Err(error) = cmd_tx.send(AudioCommand::LoadError {
                        generation,
                        message: e,
                    }) {
                        log::error!(
                            "Audio command thread rejected load failure for '{}': {}",
                            identity_path_owned,
                            error
                        );
                    }
                }
            }
        });

        if let Err(error) = started {
            self.cancel_current_load();
            return Err(error);
        }

        self.shared_state.mark_load_request_returned();
        Ok(())
    }

    fn cancel_current_load(&mut self) {
        let shared = Arc::clone(&self.shared_state);
        let _commit = shared.loading.load_publication.lock();
        self.retire_current_load();
    }

    /// Caller holds `load_publication`.
    fn retire_current_load(&mut self) {
        self.shared_state.clear_source_recovery();
        let was_loading = self
            .shared_state
            .loading
            .is_loading
            .swap(false, Ordering::AcqRel);
        if let Some(cancel) = self.current_load_cancel.take() {
            cancel.cancel();
        }
        self.shared_state.reset_streaming_state();
        if was_loading {
            self.shared_state
                .loading
                .load_generation
                .fetch_add(1, Ordering::AcqRel);
            self.shared_state
                .loading
                .load_progress
                .store(0, Ordering::Relaxed);
        }
    }

    fn begin_loading_track(&self, path: &str, autoplay: bool) {
        self.shared_state.reset_load_phase_timestamps();
        self.shared_state.set_current_queue_entry_id(None);
        // Slot-published reset (not a bare store): supersedes any unconsumed
        // seek request from the previous track so it cannot be applied to the
        // newly loading one.
        self.shared_state.request_seek_to_frame(0);
        self.shared_state.total_frames.store(0, Ordering::Relaxed);
        self.shared_state.state.store(if autoplay {
            PlayerState::Playing
        } else {
            PlayerState::Stopped
        });
        self.shared_state
            .loading
            .is_loading
            .store(true, Ordering::Release);
        self.shared_state
            .loading
            .load_progress
            .store(0, Ordering::Relaxed);
        *self.shared_state.loading.load_error.write() = None;
        *self.shared_state.identity.write() = state::track::TrackIdentity {
            file_path: Some(path.to_owned()),
            current_path: Some(path.to_owned()),
            ..Default::default()
        };
    }

    /// Check if a file is currently being loaded
    pub fn is_loading(&self) -> bool {
        self.shared_state.loading.is_loading.load(Ordering::Relaxed)
    }

    /// Get loading progress (0-100)
    pub fn load_progress(&self) -> u64 {
        self.shared_state
            .loading
            .load_progress
            .load(Ordering::Relaxed)
    }

    /// Get load error if any
    pub fn load_error(&self) -> Option<String> {
        self.shared_state.loading.load_error.read().clone()
    }

    fn can_resume_inline_on_warm_shared_stream(&self) -> bool {
        !self.shared_state.exclusive_mode.load(Ordering::Relaxed)
            && self
                .shared_state
                .output_runtime
                .active_stream_running
                .load(Ordering::Acquire)
            && self.shared_state.active_output_stream_matches_current()
            && !self.shared_state.settings_runtime.requires_output_rebuild()
    }

    pub fn play(&mut self) -> Result<(), String> {
        let previous = self.shared_state.state.load();
        if previous == PlayerState::Paused
            && !self.shared_state.exclusive_mode.load(Ordering::Relaxed)
        {
            self.shared_state.mark_stream_play_returned();
            command_handlers::mark_playback_started(&self.shared_state);
            if self.can_resume_inline_on_warm_shared_stream() {
                return Ok(());
            }
        }
        self.cmd_tx
            .send(AudioCommand::Play)
            .map_err(|error| format!("Failed to send play command: {error}"))
    }

    fn fade_out_before_transport(&self) {
        if self.shared_state.state.load() != PlayerState::Playing {
            return;
        }
        if let Some(request) = self.shared_state.fade.request_fade_out()
            && !self.shared_state.fade.wait_blocking(request)
        {
            log::warn!("Playback fade-out timed out; continuing transport command");
        }
    }

    pub fn pause(&mut self) -> Result<(), String> {
        self.fade_out_before_transport();
        self.pause_immediately()
    }

    pub(crate) fn pause_immediately(&mut self) -> Result<(), String> {
        self.shared_state.state.store(PlayerState::Paused);
        self.shared_state
            .events
            .event_flags
            .fetch_or(EVENT_PLAYBACK_PAUSED, Ordering::Release);
        if self.shared_state.exclusive_mode.load(Ordering::Relaxed) {
            self.cmd_tx
                .send(AudioCommand::Pause)
                .map_err(|error| format!("Failed to send pause command: {error}"))?;
        }
        Ok(())
    }

    pub(crate) fn pause_for_output_switch(&mut self, enabled: bool) -> Result<(), String> {
        if enabled && self.get_state() == PlayerState::Playing {
            self.pause_immediately()?;
        }
        Ok(())
    }

    pub fn stop(&mut self) {
        self.fade_out_before_transport();
        if let Err(error) =
            self.apply_ab_loop(self.ab_loop_snapshot().generation, AbLoopAction::Clear)
        {
            log::warn!("Could not clear AB loop while stopping playback: {error}");
        }
        self.clear_ab_loop_for_load();
        self.cancel_current_load();
        self.shared_state.reset_streaming_state();
        // Slot-published reset: also invalidates any unconsumed seek request.
        self.shared_state.request_seek_to_frame(0);
        self.shared_state.state.store(PlayerState::Stopped);
        self.shared_state
            .events
            .event_flags
            .fetch_or(EVENT_PLAYBACK_STOPPED, Ordering::Release);
        if let Err(error) = self.cmd_tx.send(AudioCommand::Stop) {
            log::warn!("Audio command thread rejected stop command: {error}");
        }
    }

    /// Retire an account-owned source so it cannot be displayed or resumed.
    /// The caller has finalized listening history before releasing this identity.
    pub(crate) fn clear_stopped_track(&mut self) {
        self.cancel_preload();
        let shared = self.shared_state.clone();
        let _publication = shared.loading.load_publication.lock();
        shared.next_load_generation();
        self.retire_current_load();
        shared.set_current_queue_entry_id(None);
        shared.total_frames.store(0, Ordering::Relaxed);
        shared.reset_streaming_state();
        *shared.identity.write() = Default::default();
        *shared.loading.load_error.write() = None;
        // The audio owner removes its callback-visible slot after reserving
        // retirement capacity; never detach it from this control-side lock path.
        if let Err(error) = self.stop_for_track_load(false) {
            log::warn!("Could not queue stopped-track retirement: {error}");
        }
    }

    fn stop_for_track_load(&self, fade_out: bool) -> Result<(), String> {
        if fade_out {
            self.fade_out_before_transport();
        }
        self.shared_state.reset_streaming_state();
        // Slot-published reset: also invalidates any unconsumed seek request.
        self.shared_state.request_seek_to_frame(0);
        self.shared_state.state.store(PlayerState::Stopped);
        self.cmd_tx
            .send(AudioCommand::StopForLoad)
            .map_err(|error| format!("Failed to send stop-for-load command: {error}"))
    }

    /// A tag edit needs the stopped decoder retired before replacing its file.
    /// Reuse the normal load retirement path; the caller restores playback.
    pub(crate) fn release_stopped_file(&mut self) -> Result<(), String> {
        self.cancel_preload();
        self.stop_for_track_load(false)
    }

    pub fn seek(&mut self, time_secs: f64) -> Result<(), String> {
        if !time_secs.is_finite() || time_secs < 0.0 {
            return Err("Seek position must be finite and nonnegative".into());
        }
        log::info!(
            "windowed src-seek: player.seek entry t={time_secs} windowed={}",
            self.shared_state
                .streaming
                .windowed_streaming_enabled
                .load(Ordering::Acquire)
        );
        self.shared_state.reset_seek_phase_timestamps();
        // Windowed seeks are handled by the audio thread against the resident window
        // session. Keep routing through that path while the engine is windowed even
        // after a stop (the session is retained), so a stopped seek updates
        // the position exactly like the legacy path does.
        if self
            .shared_state
            .streaming
            .windowed_streaming_enabled
            .load(Ordering::Acquire)
        {
            self.cmd_tx
                .send(AudioCommand::Seek(time_secs))
                .map_err(|error| format!("Failed to send windowed seek command: {error}"))?;
            // Admission is asynchronous. The callback publishes the seek
            // revision/event only after applying the authoritative position.
            self.shared_state.mark_seek_request_returned();
            return Ok(());
        }
        let sr = self.shared_state.sample_rate.load(Ordering::Relaxed) as f64;
        let total = self.shared_state.total_frames.load(Ordering::Relaxed);
        let new_pos = ((time_secs.max(0.0) * sr) as u64).min(total);
        // M1 fix: publish through the seek slot instead of a bare
        // `position_frames` store the callback could clobber.
        self.shared_state.request_seek_to_frame(new_pos);
        self.shared_state
            .diagnostics
            .seek_revision
            .fetch_add(1, Ordering::AcqRel);
        self.shared_state
            .events
            .event_flags
            .fetch_or(EVENT_PLAYBACK_SEEKED, Ordering::Release);
        self.cmd_tx
            .send(AudioCommand::Seek(time_secs))
            .map_err(|e| format!("Failed to send seek command: {}", e))?;
        self.shared_state.mark_seek_request_returned();
        Ok(())
    }

    pub fn set_volume(&mut self, vol: f64) {
        let clamped_vol = vol.clamp(0.0, 1.0);
        if clamped_vol.is_nan() {
            return;
        }
        self.config.volume = clamped_vol as f32;
        self.shared_state.volume_params.set_volume(clamped_vol);
        self.lockfree_dynamic_loudness_params
            .set_volume(clamped_vol);
    }

    pub fn get_state(&self) -> PlayerState {
        self.shared_state.state.load()
    }

    pub fn set_repeat_mode(&self, mode: RepeatMode) {
        self.shared_state.set_repeat_mode(mode);
    }

    pub fn set_shuffle_mode(&self, mode: ShuffleMode) {
        self.shared_state.set_shuffle_mode(mode);
    }

    pub fn shared_state(&self) -> Arc<SharedState> {
        Arc::clone(&self.shared_state)
    }

    pub(crate) fn publish_settings_revision(
        &mut self,
        revision: u64,
        next_track: bool,
        output: bool,
    ) {
        self.settings_revision = revision;
        if next_track {
            self.shared_state
                .settings_runtime
                .next_track_requested
                .store(revision, Ordering::Release);
        }
        if output {
            *self.shared_state.settings_runtime.output_requested.write() =
                settings_runtime::OutputSettingsRequest {
                    revision,
                    device_id: self.config.device_id,
                    exclusive_mode: self.config.exclusive_mode,
                };
        }
        if next_track || output {
            self.cancel_preload();
        }
    }

    pub(crate) fn can_preload_next_track(&self) -> bool {
        self.config.use_next_prefetch
            && !self
                .shared_state
                .preload
                .queue_preload_disabled
                .load(Ordering::Acquire)
            && !self.shared_state.settings_runtime.requires_fresh_load()
            && !self.ab_loop_snapshot().enabled
            && !self.stop_after_current
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        if let Err(error) = self.shutdown() {
            log::error!("Player shutdown failed: {error}");
        }
    }
}

impl AudioPlayer {
    /// Stop admission/output and signal workers without waiting for their exit.
    pub(crate) fn request_shutdown(&mut self) {
        self.workers.close();
        self.stop();
        GaplessManager::discard_preload(&self.shared_state);
        if let Err(error) = self.cmd_tx.send(AudioCommand::Shutdown) {
            log::warn!("Audio command thread rejected shutdown command: {error}");
        }
    }

    /// Join every owned worker off the UI and executor threads.
    pub(crate) fn shutdown(&mut self) -> Result<(), String> {
        self.request_shutdown();
        let mut failure = None;
        if let Some(handle) = self.audio_thread.take()
            && handle.join().is_err()
        {
            failure = Some("Audio command thread panicked".to_string());
        }
        if let Err(error) = self.workers.join() {
            failure.get_or_insert(error);
        }
        self.shared_state.streaming.spectrum.stop();
        if let Some(handle) = self.spectrum_thread.take()
            && handle.join().is_err()
        {
            failure.get_or_insert_with(|| "Spectrum thread panicked".into());
        }
        failure.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_streaming_policy_player() -> AudioPlayer {
        AudioPlayer::new(EngineSettings::default())
            .expect("player construction with default settings")
    }

    #[test]
    fn output_setters_keep_runtime_request_parameters_current() {
        let mut player = build_streaming_policy_player();
        player.select_device(Some(3)).unwrap();
        player.set_exclusive_mode(true);
        let request = *player.shared_state.settings_runtime.output_requested.read();
        assert_eq!(request.device_id, Some(3));
        assert_eq!(request.exclusive_mode, SUPPORTS_WASAPI_EXCLUSIVE_OUTPUT);
        assert_eq!(request.revision, 0);
    }

    #[test]
    fn loaded_exclusive_mode_is_gated_by_platform() {
        let settings = EngineSettings {
            exclusive_mode: true,
            ..EngineSettings::default()
        };
        let player = AudioPlayer::new(settings).expect("player initialization");
        let expected = SUPPORTS_WASAPI_EXCLUSIVE_OUTPUT;
        let request = *player.shared_state.settings_runtime.output_requested.read();

        assert_eq!(player.settings().exclusive_mode, expected);
        assert_eq!(request.exclusive_mode, expected);
        assert_eq!(
            player.shared_state.exclusive_mode.load(Ordering::Relaxed),
            expected
        );
    }

    #[test]
    fn explicit_load_surfaces_conflict_when_callback_owns_gapless_claim() {
        let mut player = build_streaming_policy_player();
        let shared = player.shared_state();
        shared.state.store(PlayerState::Playing);
        let generation = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        assert!(shared.publish_pending_preload_owner(generation));
        assert_eq!(shared.claim_preload_for_activation(generation), Some(false));

        let error = player.load("replacement.wav").unwrap_err();

        assert!(error.contains("Gapless transition was already claimed"));
        assert_eq!(shared.preload_generation(), generation);
        assert_eq!(
            shared.preload_claim_snapshot().1,
            PreloadClaimPhase::ClaimedNatural
        );
        assert_eq!(shared.state.load(), PlayerState::Playing);
    }

    #[test]
    fn cancelling_current_load_clears_streaming_state_and_signals_decode_thread() {
        let mut player = build_streaming_policy_player();
        let shared = player.shared_state();
        let setup = workers::SetupCancellation::new();
        let cancel = setup.token();
        player.current_load_cancel = Some(setup);

        shared.loading.is_loading.store(true, Ordering::Release);
        shared.loading.load_generation.store(7, Ordering::Release);
        shared
            .streaming
            .streaming_active
            .store(true, Ordering::Release);

        player.cancel_current_load();

        assert!(cancel.is_cancelled());
        assert!(!shared.streaming.streaming_active.load(Ordering::Acquire));
        assert_eq!(shared.loading.load_generation.load(Ordering::Acquire), 8);
        assert_eq!(shared.loading.load_progress.load(Ordering::Relaxed), 0);
    }

    fn build_resume_player() -> (AudioPlayer, Arc<SharedState>) {
        let player = AudioPlayer::new(EngineSettings::default()).expect("player");
        let shared = player.shared_state();
        shared.sample_rate.store(44_100, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.device_id.store(-1, Ordering::Relaxed);
        shared.exclusive_mode.store(false, Ordering::Relaxed);
        shared
            .prefer_default_output_config
            .store(false, Ordering::Relaxed);
        shared.loading.load_generation.store(7, Ordering::Release);
        shared.mark_active_output_stream(44_100, 44_100, 2, 2);
        (player, shared)
    }

    #[test]
    fn warm_shared_resume_can_inline_only_when_running_and_key_matches() {
        let (player, shared) = build_resume_player();

        assert!(player.can_resume_inline_on_warm_shared_stream());

        shared.mark_active_output_stream_paused();
        assert!(!player.can_resume_inline_on_warm_shared_stream());

        shared.mark_active_output_stream_running();
        shared.channels.store(1, Ordering::Relaxed);
        assert!(!player.can_resume_inline_on_warm_shared_stream());

        shared.channels.store(2, Ordering::Relaxed);
        shared.exclusive_mode.store(true, Ordering::Relaxed);
        assert!(!player.can_resume_inline_on_warm_shared_stream());
    }

    #[test]
    fn play_from_paused_warm_shared_stream_resumes_inline() {
        let (mut player, shared) = build_resume_player();
        shared.state.store(PlayerState::Paused);
        shared.events.event_flags.store(0, Ordering::Release);

        player.play().expect("warm shared resume should succeed");

        assert_eq!(shared.state.load(), PlayerState::Playing);
        assert_ne!(
            shared.events.event_flags.load(Ordering::Acquire) & EVENT_PLAYBACK_STARTED,
            0
        );
        assert!(
            shared
                .diagnostics
                .stream_play_returned_ms
                .load(Ordering::Acquire)
                > 0
        );
        assert_eq!(
            shared
                .diagnostics
                .stream_play_generation
                .load(Ordering::Acquire),
            shared.loading.load_generation.load(Ordering::Acquire)
        );
    }

    #[test]
    fn shared_pause_keeps_warm_output_stream_running() {
        let (mut player, shared) = build_resume_player();
        shared.state.store(PlayerState::Playing);
        shared.events.event_flags.store(0, Ordering::Release);
        assert!(
            shared
                .output_runtime
                .active_stream_running
                .load(Ordering::Acquire)
        );

        player.pause().expect("pause should succeed");

        assert_eq!(shared.state.load(), PlayerState::Paused);
        assert_ne!(
            shared.events.event_flags.load(Ordering::Acquire) & EVENT_PLAYBACK_PAUSED,
            0
        );
        assert!(
            shared
                .output_runtime
                .active_stream_running
                .load(Ordering::Acquire),
            "shared-mode pause keeps the CPAL stream warm and lets the callback output silence"
        );
    }

    #[test]
    fn seek_without_a_window_publishes_through_the_callback_slot() {
        let mut player = AudioPlayer::new(EngineSettings::default()).expect("player");
        let shared = player.shared_state();
        shared.sample_rate.store(44_100, Ordering::Relaxed);
        shared.total_frames.store(44_100 * 60, Ordering::Relaxed);

        let serial_before = shared
            .playback_clock
            .requested
            .seek_slot_serial
            .load(Ordering::Acquire);
        player.seek(2.0).expect("plain seek should succeed");

        assert!(
            shared
                .playback_clock
                .requested
                .seek_slot_serial
                .load(Ordering::Acquire)
                > serial_before,
            "the plain seek path must publish through the seek slot"
        );
        assert_eq!(
            shared
                .playback_clock
                .requested
                .seek_slot_target_frames
                .load(Ordering::Acquire),
            88_200
        );
        assert_eq!(shared.position_frames(), 0);
        assert!(shared.playback_clock.consume_pending_seek().1);
        assert_eq!(shared.position_frames(), 88_200);
        assert_ne!(
            shared.events.event_flags.load(Ordering::Relaxed) & EVENT_PLAYBACK_SEEKED,
            0
        );
    }

    #[test]
    fn rapid_loads_stops_and_cancels_do_not_deadlock() {
        let (done, finished) = std::sync::mpsc::channel();
        let driver = std::thread::spawn(move || {
            let mut player = AudioPlayer::new(EngineSettings::default()).expect("player");
            let missing = std::env::temp_dir()
                .join(format!("sumi-missing-stress-{}.wav", rand::random::<u64>()));
            let missing = missing.to_string_lossy();
            let mut admitted = 0;
            for round in 0..200 {
                // Worker saturation is expected; admission capacity is tested separately.
                admitted += usize::from(player.load(&missing).is_ok());
                match round % 4 {
                    0 => player.stop(),
                    1 => {
                        player.cancel_preload();
                    }
                    // Let the audio thread commit a result against the next load.
                    2 => std::thread::sleep(std::time::Duration::from_millis(1)),
                    _ => {}
                }
            }
            player.shutdown().expect("shutdown");
            let _ = done.send(admitted);
        });
        let admitted = match finished.recv_timeout(std::time::Duration::from_secs(60)) {
            Ok(admitted) => admitted,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("load, stop, cancel and shutdown deadlocked");
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                driver
                    .join()
                    .expect("load/stop driver panicked before reporting");
                panic!("load/stop driver exited without reporting");
            }
        };
        driver.join().unwrap();
        assert!(admitted > 0, "no load was admitted");
    }

    #[test]
    fn failed_load_is_counted_once() {
        let mut player = build_streaming_policy_player();
        let shared = player.shared_state();
        let missing = std::env::temp_dir().join(format!(
            "sumi-missing-load-{}-{}.wav",
            std::process::id(),
            rand::random::<u64>()
        ));

        player
            .load(&missing.to_string_lossy())
            .expect("load admission");
        // The command handler raises this flag last, after its own count.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while shared.events.event_flags.load(Ordering::Acquire) & EVENT_LOAD_ERROR == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "the failed load was never reported"
            );
            std::thread::yield_now();
        }

        assert!(shared.loading.load_error.read().is_some());
        assert_eq!(
            shared.diagnostics.load_error_count.load(Ordering::Relaxed),
            1,
            "one failed load must be counted once"
        );
    }
}
