//! WASAPI Exclusive Mode Audio Output
//!
//! This module provides true WASAPI exclusive mode playback on Windows.
//! When exclusive mode is enabled, the application gets direct, unmixed access
//! to the audio hardware, bypassing the Windows audio mixer.

#[cfg(windows)]
pub mod wasapi_exclusive {
    use crossbeam::channel::{bounded, Receiver, Sender};
    use parking_lot::RwLock;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::thread::{self, JoinHandle};

    use crate::config::{PhaseResponse, ResampleQuality};
    use crate::player::OutputInfo;
    use crate::processor::{AtomicNoiseShaperParams, StreamingProcessor};
    use wasapi::{
        calculate_period_100ns, initialize_mta, DeviceEnumerator, Direction, SampleType,
        StreamMode, WaveFormat,
    };

    /// Commands for the WASAPI playback thread
    pub enum WasapiCommand {
        Play,
        Pause,
        Stop,
        Shutdown,
        // The callback owns the seek cursor; this command resets queued output.
        Seek(u64),
    }

    /// State of WASAPI playback
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum WasapiState {
        Stopped,
        Playing,
        Paused,
    }

    /// Shared state between WASAPI thread and main audio player
    pub struct WasapiSharedState {
        pub state: RwLock<WasapiState>,
        pub position_frames: AtomicU64,
        pub sample_rate: AtomicU64,
        pub output_sample_rate: AtomicU64,
        pub channels: AtomicU64,
        pub total_frames: AtomicU64,
        pub is_active: AtomicBool,
        // Written before the render loop; moved once by the audio control thread.
        pub(crate) started_output: RwLock<Option<OutputInfo>>,
    }

    impl WasapiSharedState {
        pub fn new() -> Self {
            Self {
                state: RwLock::new(WasapiState::Stopped),
                position_frames: AtomicU64::new(0),
                sample_rate: AtomicU64::new(44100),
                output_sample_rate: AtomicU64::new(44100),
                channels: AtomicU64::new(2),
                total_frames: AtomicU64::new(0),
                is_active: AtomicBool::new(false),
                started_output: RwLock::new(None),
            }
        }
    }

    impl WasapiSharedState {
        fn finish_output(&self) {
            self.started_output.write().take();
            self.is_active.store(false, Ordering::Release);
            *self.state.write() = WasapiState::Stopped;
        }
    }

    fn accepted_output_info(
        device_name: String,
        format: &WaveFormat,
    ) -> Result<OutputInfo, String> {
        let sample_type = format
            .get_subformat()
            .map_err(|e| format!("Unsupported WASAPI sample format: {e:?}"))?;
        let bits_per_sample = format.get_bitspersample();
        Ok(OutputInfo {
            device_name,
            sample_rate: format.get_samplespersec(),
            channels: format.get_nchannels(),
            sample_format: format!(
                "{bits_per_sample} 位{}",
                if sample_type == SampleType::Float {
                    "浮点"
                } else {
                    "整数"
                }
            ),
            bits_per_sample,
            exclusive_mode: true,
        })
    }

    impl Default for WasapiSharedState {
        fn default() -> Self {
            Self::new()
        }
    }

    pub type DspCallback = Box<dyn FnMut(&mut [f32], usize) -> bool + Send>;

    #[inline]
    fn copy_f32_slice_to_le_bytes(src: &[f32], dst: &mut [u8]) {
        let byte_len = std::mem::size_of_val(src);
        debug_assert!(dst.len() >= byte_len);

        if cfg!(target_endian = "little") {
            // SAFETY: f32 is a plain 4-byte scalar, src is valid for byte_len
            // bytes, and Windows/WASAPI targets are little-endian. The resulting
            // byte slice is read-only and copied before src is mutated again.
            let src_bytes =
                unsafe { std::slice::from_raw_parts(src.as_ptr().cast::<u8>(), byte_len) };
            dst[..byte_len].copy_from_slice(src_bytes);
        } else {
            for (sample, out) in src
                .iter()
                .zip(dst[..byte_len].as_chunks_mut::<4>().0.iter_mut())
            {
                out.copy_from_slice(&sample.to_le_bytes());
            }
        }
    }

    fn write_f32_samples_to_wasapi_bytes(
        src: &[f32],
        dst: &mut [u8],
        bits_per_sample: u16,
        is_float: bool,
    ) {
        if is_float && bits_per_sample == 32 {
            copy_f32_slice_to_le_bytes(src, dst);
        } else if bits_per_sample == 32 {
            for (i, sample) in src.iter().enumerate() {
                let sample_i32 = (*sample as f64 * 2147483648.0)
                    .round()
                    .clamp(-2147483648.0, 2147483647.0) as i32;
                let bytes = sample_i32.to_le_bytes();
                let offset = i * 4;
                if offset + 4 <= dst.len() {
                    dst[offset..offset + 4].copy_from_slice(&bytes);
                }
            }
        } else if bits_per_sample == 24 {
            for (i, sample) in src.iter().enumerate() {
                let sample_i32 = (*sample as f64 * 8388608.0)
                    .round()
                    .clamp(-8388608.0, 8388607.0) as i32;
                let bytes = sample_i32.to_le_bytes();
                let offset = i * 3;
                if offset + 3 <= dst.len() {
                    dst[offset..offset + 3].copy_from_slice(&bytes[0..3]);
                }
            }
        } else if bits_per_sample == 16 {
            for (i, sample) in src.iter().enumerate() {
                let sample_i16 = (*sample as f64 * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
                let bytes = sample_i16.to_le_bytes();
                let offset = i * 2;
                if offset + 2 <= dst.len() {
                    dst[offset..offset + 2].copy_from_slice(&bytes);
                }
            }
        }
    }

    const COMMON_WASAPI_SAMPLE_RATES: [usize; 6] = [192000, 176400, 96000, 88200, 48000, 44100];
    const MAX_WASAPI_SAMPLE_RATE_CANDIDATES: usize = COMMON_WASAPI_SAMPLE_RATES.len() + 1;

    fn build_candidate_sample_rates(
        requested_sample_rate: usize,
    ) -> ([usize; MAX_WASAPI_SAMPLE_RATE_CANDIDATES], usize) {
        let mut rates = [0usize; MAX_WASAPI_SAMPLE_RATE_CANDIDATES];
        let mut len = 0usize;

        rates[len] = requested_sample_rate;
        len += 1;

        for rate in COMMON_WASAPI_SAMPLE_RATES {
            if !rates[..len].contains(&rate) {
                rates[len] = rate;
                len += 1;
            }
        }

        (rates, len)
    }

    pub struct WasapiExclusivePlayer {
        shared_state: Arc<WasapiSharedState>,
        cmd_tx: Sender<WasapiCommand>,
        thread_handle: Option<JoinHandle<()>>,
    }

    impl WasapiExclusivePlayer {
        /// Create a new WASAPI exclusive mode player
        pub fn new(
            device_id: Option<usize>,
            sample_rate: u32,
            channels: usize,
            resample_quality: ResampleQuality,
            phase_response: PhaseResponse,
            noise_shaper_params: Arc<AtomicNoiseShaperParams>,
            dsp_callback: DspCallback,
        ) -> Result<Self, String> {
            let shared_state = Arc::new(WasapiSharedState::new());
            shared_state
                .sample_rate
                .store(sample_rate as u64, Ordering::Relaxed);
            shared_state
                .channels
                .store(channels as u64, Ordering::Relaxed);

            let (cmd_tx, cmd_rx) = bounded(16);

            let state_clone = Arc::clone(&shared_state);
            let dev_id = device_id;

            let thread_handle = thread::Builder::new()
                .name("wasapi-exclusive".to_string())
                .spawn(move || {
                    wasapi_thread_main(
                        cmd_rx,
                        state_clone,
                        dev_id,
                        resample_quality,
                        phase_response,
                        noise_shaper_params,
                        dsp_callback,
                    );
                })
                .map_err(|e| format!("Failed to spawn WASAPI thread: {}", e))?;

            Ok(Self {
                shared_state,
                cmd_tx,
                thread_handle: Some(thread_handle),
            })
        }

        /// Get shared state reference
        pub fn shared_state(&self) -> Arc<WasapiSharedState> {
            Arc::clone(&self.shared_state)
        }

        /// Start playback
        pub fn play(&self) -> Result<(), String> {
            self.cmd_tx
                .send(WasapiCommand::Play)
                .map_err(|e| format!("Failed to send play command: {}", e))
        }

        /// Pause playback
        pub fn pause(&self) -> Result<(), String> {
            self.cmd_tx
                .send(WasapiCommand::Pause)
                .map_err(|e| format!("Failed to send pause command: {}", e))
        }

        /// Stop playback
        pub fn stop(&self) -> Result<(), String> {
            self.cmd_tx
                .send(WasapiCommand::Stop)
                .map_err(|e| format!("Failed to send stop command: {}", e))
        }

        /// Reset output after a seek admitted through the shared callback state.
        pub fn seek(&self, frame: u64) -> Result<(), String> {
            self.cmd_tx
                .send(WasapiCommand::Seek(frame))
                .map_err(|e| format!("Failed to send seek command: {e}"))
        }

        /// Get current playback state
        pub fn get_state(&self) -> WasapiState {
            *self.shared_state.state.read()
        }
    }

    impl Drop for WasapiExclusivePlayer {
        fn drop(&mut self) {
            let _ = self.cmd_tx.send(WasapiCommand::Shutdown);
            if let Some(handle) = self.thread_handle.take() {
                let _ = handle.join();
            }
        }
    }

    /// Main WASAPI playback thread
    fn wasapi_thread_main(
        cmd_rx: Receiver<WasapiCommand>,
        shared_state: Arc<WasapiSharedState>,
        device_id: Option<usize>,
        resample_quality: ResampleQuality,
        phase_response: PhaseResponse,
        noise_shaper_params: Arc<AtomicNoiseShaperParams>,
        mut dsp_callback: DspCallback,
    ) {
        log::info!("WASAPI exclusive thread started");
        crate::runtime::audio_thread_init();

        // Initialize COM for this thread - returns HRESULT in wasapi 0.22
        let hr = initialize_mta();
        if hr.is_err() {
            log::error!("Failed to initialize MTA: {:?}", hr);
            return;
        }

        loop {
            match cmd_rx.recv() {
                Ok(WasapiCommand::Play) => {
                    log::info!("WASAPI: Received Play command");

                    // Get audio parameters
                    let sample_rate = shared_state.sample_rate.load(Ordering::Relaxed) as usize;
                    let channels = shared_state.channels.load(Ordering::Relaxed) as usize;

                    if channels == 0 {
                        log::error!("WASAPI: Invalid channel count");
                        continue;
                    }

                    // Start exclusive playback
                    let result = start_exclusive_playback(
                        &shared_state,
                        &cmd_rx,
                        ExclusiveOutputSettings {
                            sample_rate,
                            channels,
                            device_id,
                            resample_quality,
                            phase_response,
                        },
                        Arc::clone(&noise_shaper_params),
                        &mut dsp_callback,
                    );
                    // Includes setup failures, render errors and Shutdown. Native
                    // resources have left scope before the control thread sees inactive.
                    shared_state.finish_output();
                    match result {
                        Ok(true) => break,
                        Ok(false) => log::info!("WASAPI: Exclusive playback completed"),
                        Err(e) => log::error!("WASAPI: Playback error: {}", e),
                    }
                }
                Ok(WasapiCommand::Pause) => {
                    // Pause is handled inside the playback loop
                    log::debug!("WASAPI: Pause command received outside playback loop");
                }
                Ok(WasapiCommand::Stop) => {
                    log::info!("WASAPI: Stop command");
                    shared_state.position_frames.store(0, Ordering::Relaxed);
                    *shared_state.state.write() = WasapiState::Stopped;
                }
                Ok(WasapiCommand::Seek(frame)) => {
                    // No device queue exists here; the next callback consumes the seek.
                    log::debug!("WASAPI: Pending seek to frame {frame} while inactive");
                }
                Ok(WasapiCommand::Shutdown) | Err(_) => {
                    log::info!("WASAPI: Shutting down thread");
                    break;
                }
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum SeekStreamAction {
        Stop,
        Reopen,
        Prime,
        Start,
    }

    fn apply_output_seek(
        paused: bool,
        mut control: impl FnMut(SeekStreamAction) -> Result<(), String>,
        dsp_callback: &mut DspCallback,
        channels: usize,
    ) -> Result<bool, String> {
        if !paused {
            control(SeekStreamAction::Stop)?;
        }
        control(SeekStreamAction::Reopen)?;
        // Zero frames apply the existing seek protocol without consuming PCM,
        // including if a concurrent Play has already changed the shared state.
        let ended = dsp_callback(&mut [], channels);
        if !ended {
            control(SeekStreamAction::Prime)?;
            if !paused {
                control(SeekStreamAction::Start)?;
            }
        }
        Ok(ended)
    }

    /// Own the endpoint interfaces in release order. Reopening after a seek is
    /// control work on the output thread, never part of the DSP callback.
    struct ExclusiveEndpoint {
        render: wasapi::AudioRenderClient,
        client: wasapi::AudioClient,
        event: wasapi::Handle,
        frames: usize,
    }

    impl ExclusiveEndpoint {
        fn open(
            device: &wasapi::Device,
            mut client: wasapi::AudioClient,
            format: &WaveFormat,
            period: i64,
        ) -> Result<Self, String> {
            let mode = StreamMode::EventsExclusive { period_hns: period };
            if let Err(error) = client.initialize_client(format, &Direction::Render, &mode) {
                if !format!("{error:?}").contains("BUFFER_SIZE_NOT_ALIGNED") {
                    return Err(format!("Failed to initialize: {error:?}"));
                }
                let frames = client
                    .get_buffer_size()
                    .map_err(|e| format!("WASAPI aligned buffer size: {e}"))?;
                drop(client);
                client = device
                    .get_iaudioclient()
                    .map_err(|e| format!("WASAPI aligned client: {e}"))?;
                let mode = StreamMode::EventsExclusive {
                    period_hns: calculate_period_100ns(
                        i64::from(frames),
                        i64::from(format.get_samplespersec()),
                    ),
                };
                client
                    .initialize_client(format, &Direction::Render, &mode)
                    .map_err(|e| format!("Failed to initialize after alignment: {e}"))?;
            }
            let event = client
                .set_get_eventhandle()
                .map_err(|e| format!("WASAPI event handle: {e}"))?;
            let render = client
                .get_audiorenderclient()
                .map_err(|e| format!("WASAPI render client: {e}"))?;
            let frames = client
                .get_buffer_size()
                .map_err(|e| format!("WASAPI buffer size: {e}"))? as usize;
            Ok(Self {
                render,
                client,
                event,
                frames,
            })
        }

        fn prime_and_start(&self, silence: &[u8]) -> Result<(), String> {
            self.render
                .write_to_device(self.frames, silence, None)
                .map_err(|e| format!("WASAPI initial prime: {e}"))?;
            let _ = self.event.wait_for_event(0);
            self.client
                .start_stream()
                .map_err(|e| format!("WASAPI start: {e}"))
        }
    }

    /// Start exclusive mode playback
    struct ExclusiveOutputSettings {
        sample_rate: usize,
        channels: usize,
        device_id: Option<usize>,
        resample_quality: ResampleQuality,
        phase_response: PhaseResponse,
    }

    fn start_exclusive_playback(
        shared_state: &Arc<WasapiSharedState>,
        cmd_rx: &Receiver<WasapiCommand>,
        settings: ExclusiveOutputSettings,
        noise_shaper_params: Arc<AtomicNoiseShaperParams>,
        dsp_callback: &mut DspCallback,
    ) -> Result<bool, String> {
        let ExclusiveOutputSettings {
            sample_rate,
            channels,
            device_id,
            resample_quality,
            phase_response,
        } = settings;
        let enumerator = DeviceEnumerator::new()
            .map_err(|e| format!("Failed to create device enumerator: {:?}", e))?;

        // Select device by ID if specified, otherwise use default
        let device = match device_id {
            Some(id) => {
                // Get device collection and select by index
                let collection = enumerator
                    .get_device_collection(&Direction::Render)
                    .map_err(|e| format!("Failed to get device collection: {:?}", e))?;

                let count = collection
                    .get_nbr_devices()
                    .map_err(|e| format!("Failed to get device count: {:?}", e))?;

                if id >= count as usize {
                    return Err(format!(
                        "Device ID {} not found (only {} devices available)",
                        id, count
                    ));
                }

                collection
                    .get_device_at_index(id as u32)
                    .map_err(|e| format!("Failed to get device at index {}: {:?}", id, e))?
            }
            None => {
                // Use default device
                enumerator
                    .get_default_device(&Direction::Render)
                    .map_err(|e| format!("Failed to get default device: {:?}", e))?
            }
        };

        let device_name = device
            .get_friendlyname()
            .unwrap_or_else(|_| "Unknown".to_string());
        log::info!("WASAPI: Opening device '{}' in exclusive mode", device_name);

        let mut audio_client = device
            .get_iaudioclient()
            .map_err(|e| format!("Failed to get audio client: {:?}", e))?;

        // Sample rates to try, in order of preference (highest quality first).
        // Start with the requested rate, then fall back to common high-quality rates.
        let (candidate_sample_rates, candidate_sample_rate_count) =
            build_candidate_sample_rates(sample_rate);

        // Try to find a supported format across all sample rates
        let mut desired_format: Option<WaveFormat> = None;
        let mut actual_sample_rate = sample_rate;

        'outer: for &try_rate in &candidate_sample_rates[..candidate_sample_rate_count] {
            // Need to get a fresh audio client for each rate attempt
            if try_rate != sample_rate {
                audio_client = device
                    .get_iaudioclient()
                    .map_err(|e| format!("Failed to get audio client: {:?}", e))?;
            }

            // Try different formats - 32-bit float preferred, then 24-bit, then 16-bit
            let formats_to_try = [
                WaveFormat::new(32, 32, &SampleType::Float, try_rate, channels, None),
                WaveFormat::new(24, 24, &SampleType::Int, try_rate, channels, None),
                WaveFormat::new(16, 16, &SampleType::Int, try_rate, channels, None),
            ];

            for format in &formats_to_try {
                match audio_client.is_supported_exclusive_with_quirks(format) {
                    Ok(fmt) => {
                        log::info!("WASAPI: Format supported at {} Hz: {:?}", try_rate, fmt);
                        desired_format = Some(fmt);
                        actual_sample_rate = try_rate;
                        break 'outer;
                    }
                    Err(e) => {
                        log::debug!("WASAPI: Format not supported at {} Hz: {:?}", try_rate, e);
                    }
                }
            }
        }

        let desired_format = desired_format
            .ok_or_else(|| "No supported exclusive format found at any sample rate".to_string())?;

        // Initialize resampler if actual format is different from source
        let mut resampler = if actual_sample_rate != sample_rate {
            use crate::processor::StreamingResampler;
            log::info!(
                "WASAPI: Intrinsic streaming resampling {} -> {} Hz",
                sample_rate,
                actual_sample_rate
            );
            match StreamingResampler::with_quality(
                channels,
                sample_rate as u32,
                actual_sample_rate as u32,
                phase_response,
                resample_quality,
            ) {
                Ok(r) => Some(r),
                Err(e) => {
                    log::error!("WASAPI: Failed to create StreamingResampler: {:?}", e);
                    return Err(format!("WASAPI resampler creation failed: {e}"));
                }
            }
        } else {
            None
        };

        let blockalign = desired_format.get_blockalign();
        let bits_per_sample = desired_format.get_bitspersample();
        let output = accepted_output_info(device_name, &desired_format)?;
        let is_float = desired_format
            .get_subformat()
            .map_err(|e| format!("Unsupported WASAPI sample format: {e:?}"))?
            == SampleType::Float;

        // Store actual output bit depth for NoiseShaper (Defect 37 fix)
        // Note: We need to pass this to AudioPlayer, but this thread doesn't have direct access.
        // The caller (audio_thread) should check this and update NoiseShaper.

        log::info!(
            "WASAPI: Using format: {} Hz, {} ch, {}-bit {}, blockalign={}",
            actual_sample_rate,
            channels,
            bits_per_sample,
            if is_float { "float" } else { "int" },
            blockalign
        );
        // Set device quantization before entering the realtime loop.
        if !is_float {
            noise_shaper_params.set_bits(u32::from(bits_per_sample));
        }
        let mut final_noise_shaper = crate::player::callback::FinalNoiseShaper::new(
            channels,
            actual_sample_rate as u32,
            noise_shaper_params,
        )?;

        // Get device period
        let (_def_period, min_period) = audio_client
            .get_device_period()
            .map_err(|e| format!("Failed to get device period: {:?}", e))?;

        // Calculate aligned period
        // Fix for 96kHz+ popping: Don't use minimum latency.
        // Use at least 10ms (100,000 units) buffer or double the min period.
        let safe_period = std::cmp::max(100_000, 2 * min_period);
        log::info!(
            "WASAPI: Min period {}, requesting safe period {}",
            min_period,
            safe_period
        );

        let desired_period = audio_client
            .calculate_aligned_period_near(safe_period, Some(128), &desired_format)
            .map_err(|e| format!("Failed to calculate period: {:?}", e))?;

        log::info!("WASAPI: Using period {} (100ns units)", desired_period);

        let mut endpoint = Some(ExclusiveEndpoint::open(
            &device,
            audio_client,
            &desired_format,
            desired_period,
        )?);
        let max_buffer_frames = endpoint.as_ref().ok_or("Missing WASAPI endpoint")?.frames;
        let max_resampled_samples = match resampler.as_ref() {
            Some(rs) => {
                crate::player::resample_stream::max_output_samples_for_input(rs, 8192, channels)
                    .map_err(|e| format!("Resampler capacity: {e}"))?
            }
            None => 0,
        };
        let mut shutdown = false;
        let mut paused = false;
        let mut resample_leftover: Vec<f32> = Vec::with_capacity(max_resampled_samples);
        let mut resample_leftover_pos = 0usize;
        let mut resample_output_f64: Vec<f64> = Vec::with_capacity(8192 * channels);
        let mut resample_scratch_f64: Vec<f64> = Vec::with_capacity(max_resampled_samples);
        let mut resample_scratch: Vec<f64> = Vec::with_capacity(max_buffer_frames * channels);

        // P1-9 fix: Pre-allocate buffers used in the hot loop to avoid per-frame heap allocation
        let mut output_f32_buffer: Vec<f32> = vec![0.0; max_buffer_frames * channels];
        let mut byte_buffer: Vec<u8> = vec![0u8; max_buffer_frames * blockalign as usize];
        let mut temp_f32_buffer: Vec<f32> = vec![0.0; 8192 * channels]; // For resampler input

        // Prime the exclusive endpoint before starting its clock. All scratch
        // allocation must also finish before the device begins requesting data.
        endpoint
            .as_ref()
            .ok_or("Missing WASAPI endpoint")?
            .prime_and_start(&byte_buffer)?;
        shared_state
            .output_sample_rate
            .store(actual_sample_rate as u64, Ordering::Release);
        *shared_state.started_output.write() = Some(output);
        shared_state.is_active.store(true, Ordering::Release);
        *shared_state.state.write() = WasapiState::Playing;
        log::info!("WASAPI: Exclusive stream started!");
        endpoint
            .as_ref()
            .ok_or("Missing WASAPI endpoint")?
            .event
            .wait_for_event(1000)
            .map_err(|e| format!("WASAPI initial event wait: {e:?}"))?;

        loop {
            // Paused output sleeps until a command arrives.
            let command = if paused {
                Some(
                    cmd_rx
                        .recv()
                        .map_err(|e| format!("WASAPI command channel: {e}"))?,
                )
            } else {
                cmd_rx.try_recv().ok()
            };
            if let Some(cmd) = command {
                match cmd {
                    WasapiCommand::Pause => {
                        if !paused {
                            endpoint
                                .as_ref()
                                .ok_or("Missing WASAPI endpoint")?
                                .client
                                .stop_stream()
                                .map_err(|e| format!("WASAPI pause: {e:?}"))?;
                            *shared_state.state.write() = WasapiState::Paused;
                            paused = true;
                            log::info!("WASAPI: Paused");
                        }
                        continue;
                    }
                    WasapiCommand::Play => {
                        if paused {
                            let stream = endpoint.as_ref().ok_or("Missing WASAPI endpoint")?;
                            let _ = stream.event.wait_for_event(0);
                            stream
                                .client
                                .start_stream()
                                .map_err(|e| format!("WASAPI resume: {e:?}"))?;
                            *shared_state.state.write() = WasapiState::Playing;
                            paused = false;
                            log::info!("WASAPI: Resumed");
                        }
                        continue;
                    }
                    WasapiCommand::Seek(_frame) => {
                        resample_leftover.clear();
                        resample_leftover_pos = 0;
                        if let Some(resampler) = resampler.as_mut() {
                            resampler
                                .reset()
                                .map_err(|e| format!("WASAPI seek resampler reset: {e}"))?;
                        }
                        final_noise_shaper
                            .reset()
                            .map_err(|e| format!("WASAPI seek noise shaper reset: {e}"))?;
                        if apply_output_seek(
                            paused,
                            |action| {
                                match action {
                                    SeekStreamAction::Stop => endpoint
                                        .as_ref()
                                        .ok_or("Missing WASAPI endpoint")?
                                        .client
                                        .stop_stream()
                                        .map_err(|e| format!("WASAPI seek stop: {e}")),
                                    SeekStreamAction::Reopen => {
                                        // Reset on an existing exclusive client can leave a
                                        // driver signaling buffers slower than its sample clock.
                                        // Release the endpoint before opening its replacement;
                                        // the same negotiated format and DSP owner are retained.
                                        drop(endpoint.take());
                                        let client = device
                                            .get_iaudioclient()
                                            .map_err(|e| format!("WASAPI seek client: {e}"))?;
                                        let replacement = ExclusiveEndpoint::open(
                                            &device,
                                            client,
                                            &desired_format,
                                            desired_period,
                                        )?;
                                        if replacement.frames != max_buffer_frames {
                                            return Err(
                                                "WASAPI seek changed device buffer size".into()
                                            );
                                        }
                                        endpoint = Some(replacement);
                                        Ok(())
                                    }
                                    SeekStreamAction::Prime => {
                                        byte_buffer.fill(0);
                                        endpoint
                                            .as_ref()
                                            .ok_or("Missing WASAPI endpoint")?
                                            .render
                                            .write_to_device(max_buffer_frames, &byte_buffer, None)
                                            .map_err(|e| format!("WASAPI seek prime: {e}"))
                                    }
                                    SeekStreamAction::Start => {
                                        let stream =
                                            endpoint.as_ref().ok_or("Missing WASAPI endpoint")?;
                                        let _ = stream.event.wait_for_event(0);
                                        stream
                                            .client
                                            .start_stream()
                                            .map_err(|e| format!("WASAPI seek start: {e}"))
                                    }
                                }
                            },
                            dsp_callback,
                            channels,
                        )? {
                            break;
                        }
                        continue;
                    }
                    WasapiCommand::Stop | WasapiCommand::Shutdown => {
                        shutdown = matches!(cmd, WasapiCommand::Shutdown);
                        log::info!("WASAPI: Stopping playback");
                        let _ = endpoint
                            .as_ref()
                            .ok_or("Missing WASAPI endpoint")?
                            .client
                            .stop_stream();
                        break;
                    }
                }
            }

            let stream = endpoint.as_ref().ok_or("Missing WASAPI endpoint")?;
            // Get available buffer space
            let buffer_frame_count = match stream.client.get_available_space_in_frames() {
                Ok(count) => count,
                Err(e) => {
                    return Err(format!("WASAPI buffer space: {e:?}"));
                }
            };

            if buffer_frame_count == 0 {
                // Wait for event
                if stream.event.wait_for_event(1000).is_err() {
                    log::warn!("WASAPI: Event wait timeout");
                    continue;
                }
                continue;
            }

            let frames_to_write = buffer_frame_count as usize;
            let samples_to_write = frames_to_write * channels;

            // P1-9 fix: Resize pre-allocated buffers if needed (only grows, never shrinks)
            if output_f32_buffer.len() < samples_to_write {
                output_f32_buffer.resize(samples_to_write, 0.0);
            }
            output_f32_buffer[..samples_to_write].fill(0.0);
            let mut is_eof = false;

            if let Some(ref mut rs) = resampler {
                let mut samples_written = 0;
                while samples_written < samples_to_write {
                    if resample_leftover_pos < resample_leftover.len() {
                        let available = resample_leftover.len() - resample_leftover_pos;
                        let take = available.min(samples_to_write - samples_written);
                        let start = resample_leftover_pos;
                        let end = start + take;
                        output_f32_buffer[samples_written..samples_written + take]
                            .copy_from_slice(&resample_leftover[start..end]);
                        resample_leftover_pos += take;
                        if resample_leftover_pos >= resample_leftover.len() {
                            resample_leftover.clear();
                            resample_leftover_pos = 0;
                        }
                        samples_written += take;
                    }

                    if samples_written == samples_to_write {
                        break;
                    }

                    let output_frames_remaining = (samples_to_write - samples_written) / channels;
                    let source_frames_to_request =
                        crate::player::resample_stream::input_frames_for_output_frames(
                            rs,
                            output_frames_remaining,
                        )
                        .clamp(256, 8192);
                    // P1-9 fix: Reuse pre-allocated temp buffer instead of allocating per iteration
                    let temp_samples = source_frames_to_request * channels;
                    if temp_f32_buffer.len() < temp_samples {
                        temp_f32_buffer.resize(temp_samples, 0.0);
                    }
                    temp_f32_buffer[..temp_samples].fill(0.0);
                    let chunk_eof = dsp_callback(&mut temp_f32_buffer[..temp_samples], channels);
                    if chunk_eof {
                        is_eof = true;
                    }

                    // P1-9 fix: Convert f32 -> f64 using pre-allocated buffer
                    if resample_output_f64.len() < temp_samples {
                        resample_output_f64.resize(temp_samples, 0.0);
                    }
                    for (dst, src) in resample_output_f64[..temp_samples]
                        .iter_mut()
                        .zip(temp_f32_buffer[..temp_samples].iter())
                    {
                        *dst = *src as f64;
                    }
                    let temp_f64 = &resample_output_f64[..temp_samples];

                    // The core streaming contract requires caller-owned output
                    // storage; `resample_scratch_f64` is reused across iterations
                    // so this loop keeps its steady-state allocation behavior.
                    let required =
                        match crate::player::resample_stream::max_output_samples_for_input(
                            rs,
                            source_frames_to_request,
                            channels,
                        ) {
                            Ok(required) => required,
                            Err(error) => {
                                log::error!("WASAPI resampler capacity failed: {error}");
                                is_eof = true;
                                break;
                            }
                        };
                    if resample_scratch_f64.len() < required {
                        resample_scratch_f64.resize(required, 0.0);
                    }
                    let new_samples = match crate::player::resample_stream::resample_into(
                        rs,
                        temp_f64,
                        &mut resample_scratch_f64[..required],
                        channels,
                    ) {
                        Ok(produced) => produced,
                        Err(error) => {
                            log::error!("WASAPI resampling failed: {error}");
                            is_eof = true;
                            break;
                        }
                    };
                    if resample_leftover_pos >= resample_leftover.len() {
                        resample_leftover.clear();
                        resample_leftover_pos = 0;
                    }
                    let append_start = resample_leftover.len();
                    resample_leftover.resize(append_start + new_samples, 0.0);
                    for (dst, src) in resample_leftover[append_start..]
                        .iter_mut()
                        .zip(resample_scratch_f64[..new_samples].iter())
                    {
                        *dst = *src as f32;
                    }

                    if is_eof && new_samples == 0 {
                        break;
                    }
                }
            } else {
                // P1-9 fix: Only pass the exact number of samples needed, not the full pre-allocated buffer
                is_eof = dsp_callback(&mut output_f32_buffer[..samples_to_write], channels);
            }

            if is_eof
                && output_f32_buffer[..samples_to_write]
                    .iter()
                    .all(|&x| x == 0.0)
            {
                log::info!("WASAPI: Playback complete (EOF)");
                let _ = endpoint
                    .as_ref()
                    .ok_or("Missing WASAPI endpoint")?
                    .client
                    .stop_stream();
                break;
            }

            if !is_float {
                apply_final_noise_shaper_to_f32(
                    &mut final_noise_shaper,
                    &mut output_f32_buffer[..samples_to_write],
                    channels,
                    &mut resample_scratch,
                );
            }

            let actual_frames = frames_to_write;

            // P1-9 fix: Reuse pre-allocated byte buffer
            let data_len = actual_frames * blockalign as usize;
            if byte_buffer.len() < data_len {
                byte_buffer.resize(data_len, 0);
            }
            byte_buffer[..data_len].fill(0);
            let data = &mut byte_buffer[..data_len];

            // P1-9 fix: Only convert the actual samples needed (samples_to_write),
            // not the entire pre-allocated buffer.
            write_f32_samples_to_wasapi_bytes(
                &output_f32_buffer[..samples_to_write],
                data,
                bits_per_sample,
                is_float,
            );

            // Write to device
            if let Err(e) = stream.render.write_to_device(actual_frames, data, None) {
                return Err(format!("WASAPI device write: {e:?}"));
            }

            // Wait for next buffer request
            if stream.event.wait_for_event(1000).is_err() {
                log::warn!("WASAPI: Event wait timeout after write");
            }
        }

        Ok(shutdown)
    }

    fn apply_final_noise_shaper_to_f32(
        final_noise_shaper: &mut crate::player::callback::FinalNoiseShaper,
        output: &mut [f32],
        channels: usize,
        scratch: &mut Vec<f64>,
    ) {
        if output.is_empty() || !final_noise_shaper.is_enabled() {
            return;
        }

        let sample_count = output.len();
        if scratch.len() < sample_count {
            scratch.resize(sample_count, 0.0);
        }
        for (dst, src) in scratch[..sample_count].iter_mut().zip(output.iter()) {
            *dst = *src as f64;
        }
        if final_noise_shaper
            .process_in_place(&mut scratch[..sample_count], channels)
            .is_err()
        {
            // The WASAPI loop must keep feeding the device: emit the unshaped
            // buffer rather than aborting playback on one shaping failure.
            return;
        }
        for (dst, src) in output.iter_mut().zip(scratch[..sample_count].iter()) {
            *dst = *src as f32;
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn accepted_output_info_uses_container_bits_and_actual_wave_format() {
            for (format, expected_bits, expected_label) in [
                (
                    WaveFormat::new(32, 32, &SampleType::Float, 48_000, 2, None),
                    32,
                    "32 位浮点",
                ),
                (
                    WaveFormat::new(24, 24, &SampleType::Int, 96_000, 6, None),
                    24,
                    "24 位整数",
                ),
                (
                    WaveFormat::new(32, 24, &SampleType::Int, 96_000, 6, None),
                    32,
                    "32 位整数",
                ),
            ] {
                let info = accepted_output_info("Accepted endpoint".into(), &format).unwrap();
                assert_eq!(info.device_name, "Accepted endpoint");
                assert_eq!(info.bits_per_sample, expected_bits);
                assert_eq!(info.sample_format, expected_label);
                assert!(info.exclusive_mode);
                if expected_label == "32 位浮点" {
                    assert_eq!((info.sample_rate, info.channels), (48_000, 2));
                } else {
                    assert_eq!((info.sample_rate, info.channels), (96_000, 6));
                }
            }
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
        fn output_seek_applies_real_window_seek_without_rendering_or_resuming_pause() {
            use crate::player::callback::{audio_callback_lockfree, CallbackScratch};
            use crate::player::streaming::memory::DecodedMemoryOwner;
            use crate::player::streaming::pcm_window::{PcmWindow, PcmWindowGeometry};
            use crate::player::streaming::rt_view::{
                ProducerSnapshot, StreamingDecodeState, StreamingRtView, WindowIdentitySnapshot,
                WindowSeekKind, WindowSeekResult,
            };
            use crate::player::{PlayerState, SharedState, EVENT_PLAYBACK_SEEKED};
            use crate::processor::{AtomicLoudnessState, DspChain};

            let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");
            let parts = PcmWindow::create(geometry, 1, 100, DecodedMemoryOwner::ActiveWindow)
                .expect("window");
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
            shared.streaming_active.store(true, Ordering::Release);
            shared.streaming_v2_enabled.store(true, Ordering::Release);
            shared.publish_streaming_v2_rt(Some(Arc::clone(&rt)));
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
                    &cb_shared,
                    &mut chain,
                    None,
                    &loudness,
                    &spectrum_tx,
                    channels,
                    &mut None,
                    &mut scratch,
                );
                cb_shared.state.load() == PlayerState::Stopped
            });
            callback(&mut [], 2);
            let revision = shared.seek_revision.load(Ordering::Acquire);
            rt.request_seek(102, 1, 1, WindowSeekKind::Forward);
            let latest = rt.request_seek(104, 1, 1, WindowSeekKind::Forward);
            assert_eq!(shared.seek_revision.load(Ordering::Acquire), revision);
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
            assert_eq!(shared.seek_revision.load(Ordering::Acquire), revision + 1);
            assert_ne!(
                shared.event_flags.load(Ordering::Acquire) & EVENT_PLAYBACK_SEEKED,
                0
            );
            let applied = rt.applied_seek().expect("seek completion");
            assert_eq!(applied.serial, latest);
            assert_eq!(applied.result, WindowSeekResult::Applied);

            apply_output_seek(true, |_| Ok(()), &mut callback, 2).expect("consumed seek");
            rt.request_seek(0, 1, 1, WindowSeekKind::Backward);
            apply_output_seek(true, |_| Ok(()), &mut callback, 2).expect("rejected seek");
            assert_eq!(shared.position_frames(), 104);
            assert_eq!(shared.seek_revision.load(Ordering::Acquire), revision + 1);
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

        #[test]
        fn candidate_sample_rates_keep_requested_first_and_deduplicate() {
            let (rates, len) = build_candidate_sample_rates(48000);

            assert_eq!(&rates[..len], &[48000, 192000, 176400, 96000, 88200, 44100]);
        }

        #[test]
        fn candidate_sample_rates_include_non_common_requested_rate() {
            let (rates, len) = build_candidate_sample_rates(384000);

            assert_eq!(
                &rates[..len],
                &[384000, 192000, 176400, 96000, 88200, 48000, 44100]
            );
        }

        #[test]
        fn write_output_samples_uses_bulk_32_float_bytes() {
            let samples = [0.0f32, 0.5, -1.0, 1.0];
            let mut bytes = vec![0u8; samples.len() * 4];

            write_f32_samples_to_wasapi_bytes(&samples, &mut bytes, 32, true);

            let expected = samples
                .iter()
                .flat_map(|sample| sample.to_le_bytes())
                .collect::<Vec<_>>();
            assert_eq!(bytes, expected);
        }

        #[test]
        fn write_output_samples_supports_32_bit_integer() {
            let samples = [0.0f32, 1.0, -1.0, 0.5];
            let mut bytes = vec![0u8; samples.len() * 4];

            write_f32_samples_to_wasapi_bytes(&samples, &mut bytes, 32, false);

            let expected_values = [0i32, 2147483647, -2147483648, 1073741824];
            let expected = expected_values
                .iter()
                .flat_map(|sample| sample.to_le_bytes())
                .collect::<Vec<_>>();
            assert_eq!(bytes, expected);
        }

        #[test]
        fn write_output_samples_preserves_24_bit_integer_layout() {
            let samples = [0.0f32, 1.0, -1.0, 0.5];
            let mut bytes = vec![0u8; samples.len() * 3];

            write_f32_samples_to_wasapi_bytes(&samples, &mut bytes, 24, false);

            let expected_values = [0i32, 8388607, -8388608, 4194304];
            let expected = expected_values
                .iter()
                .flat_map(|sample| sample.to_le_bytes()[0..3].to_vec())
                .collect::<Vec<_>>();
            assert_eq!(bytes, expected);
        }

        #[test]
        fn write_output_samples_preserves_16_bit_integer_layout() {
            let samples = [0.0f32, 1.0, -1.0, 0.5];
            let mut bytes = vec![0u8; samples.len() * 2];

            write_f32_samples_to_wasapi_bytes(&samples, &mut bytes, 16, false);

            let expected_values = [0i16, 32767, -32768, 16384];
            let expected = expected_values
                .iter()
                .flat_map(|sample| sample.to_le_bytes())
                .collect::<Vec<_>>();
            assert_eq!(bytes, expected);
        }

        #[test]
        fn final_noise_shaper_disabled_leaves_output_and_scratch_untouched() {
            let params = Arc::new(AtomicNoiseShaperParams::new());
            params.set_enabled(false);
            let mut processor = crate::player::callback::FinalNoiseShaper::new(2, 48_000, params)
                .expect("final noise shaper");
            let mut output = vec![0.1f32, -0.2, 0.3, -0.4];
            let expected = output.clone();
            let mut scratch = Vec::new();

            apply_final_noise_shaper_to_f32(&mut processor, &mut output, 2, &mut scratch);

            assert_eq!(output, expected);
            assert_eq!(scratch.len(), 0);
        }

        #[test]
        fn final_noise_shaper_enabled_uses_scratch_and_updates_output() {
            let params = Arc::new(AtomicNoiseShaperParams::new());
            params.set_enabled(true);
            params.set_curve(crate::processor::NoiseShaperCurve::TpdfOnly);
            let mut processor = crate::player::callback::FinalNoiseShaper::new(2, 48_000, params)
                .expect("final noise shaper");
            let mut output = vec![0.1f32, -0.2, 0.3, -0.4];
            let original = output.clone();
            let mut scratch = Vec::new();

            apply_final_noise_shaper_to_f32(&mut processor, &mut output, 2, &mut scratch);

            assert_eq!(scratch.len(), original.len());
            assert_ne!(output, original);
        }
    }
}

// Re-export for convenience
#[cfg(windows)]
pub use wasapi_exclusive::*;

// Stub for non-Windows platforms
#[cfg(not(windows))]
pub mod wasapi_exclusive {
    pub type DspCallback = Box<dyn FnMut(&mut [f32], usize) -> bool + Send>;

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum WasapiState {
        Stopped,
        Playing,
        Paused,
    }

    pub struct WasapiExclusivePlayer;

    impl WasapiExclusivePlayer {
        pub fn new(
            _device_id: Option<usize>,
            _sample_rate: u32,
            _channels: usize,
            _resample_quality: crate::config::ResampleQuality,
            _phase_response: crate::config::PhaseResponse,
            _noise_shaper_params: std::sync::Arc<crate::processor::AtomicNoiseShaperParams>,
            _dsp_callback: DspCallback,
        ) -> Result<Self, String> {
            Err("WASAPI is only available on Windows".to_string())
        }

        pub fn get_state(&self) -> WasapiState {
            WasapiState::Stopped
        }
    }
}

#[cfg(not(windows))]
pub use wasapi_exclusive::WasapiState;
