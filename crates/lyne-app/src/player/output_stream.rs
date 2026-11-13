//! CPAL output stream lifecycle.
//!
//! Keeps device selection, output config negotiation, stream construction, and
//! stream activation out of the audio command loop.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, Host, Stream, StreamConfig};
use crossbeam::channel::Sender;

#[cfg(debug_assertions)]
use assert_no_alloc::assert_no_alloc;

use super::callback::{
    audio_callback_lockfree, CallbackScratch, LockfreeDspContext, AUDIO_PROCESS_BUFFER_FRAMES,
};
use super::settings_runtime::OutputSettingsRequest;
use super::spectrum::SpectrumBatch;
use super::state::{PlayerState, SharedState, EVENT_PLAYBACK_STARTED};
use crate::config::{PhaseResponse, ResampleQuality};
use crate::player::resample_stream;
use crate::processor::{
    AtomicCrossfeedParams, AtomicDynamicLoudnessParams, AtomicDynamicLoudnessTelemetry,
    AtomicIirEqParams, AtomicLoudnessState, AtomicNoiseShaperParams, AtomicPeakLimiterParams,
    AtomicSaturationParams, AtomicVolumeParams, StreamingResampler,
};

const MAX_DAC_RATE: u32 = 384000;
pub(super) struct PlaybackOutputPlan {
    pub device: Device,
    pub requested_device_selected: bool,
    pub requested_sample_rate: u32,
    pub actual_sample_rate: u32,
    pub channels: u16,
    pub config: StreamConfig,
}

pub(super) struct BuiltOutputStream {
    pub stream: Stream,
    pub source_sample_rate: u32,
    pub output_sample_rate: u32,
    pub source_channels: usize,
    pub channels: usize,
}

pub(super) struct OutputStreamContext<'a> {
    pub shared_state: &'a Arc<SharedState>,
    pub dsp_ctx: &'a Arc<LockfreeDspContext>,
    pub loudness_state: &'a Arc<AtomicLoudnessState>,
    pub spectrum_tx: &'a Sender<SpectrumBatch>,
}

#[derive(Clone, Copy)]
pub(super) struct DspParamRefs<'a> {
    pub eq_params: &'a Arc<AtomicIirEqParams>,
    pub saturation_params: &'a Arc<AtomicSaturationParams>,
    pub crossfeed_params: &'a Arc<AtomicCrossfeedParams>,
    pub limiter_params: &'a Arc<AtomicPeakLimiterParams>,
    pub volume_params: &'a Arc<AtomicVolumeParams>,
    pub noise_shaper_params: &'a Arc<AtomicNoiseShaperParams>,
    pub dynamic_loudness_params: &'a Arc<AtomicDynamicLoudnessParams>,
    pub dynamic_loudness_telemetry: &'a Arc<AtomicDynamicLoudnessTelemetry>,
}

#[derive(Clone, Copy)]
pub(super) struct ResamplerConfig {
    pub phase_response: PhaseResponse,
    pub quality: ResampleQuality,
}

/// The device's reported default format, used as the change token for cached
/// negotiations. cpal exposes no endpoint identity beyond the device name, so the
/// default format is the only per-call observable that moves when the endpoint
/// is reconfigured or replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ReportedDefaults {
    sample_rate: u32,
    channels: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NegotiationKey {
    device: String,
    requested_sample_rate: u32,
    channels: u16,
    exclusive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Negotiated {
    defaults: ReportedDefaults,
    actual_sample_rate: u32,
    buffer_size: cpal::BufferSize,
}

/// Bounded cache for `Device::supported_output_configs()`.
///
/// The enumeration probes every format the endpoint accepts and dominates
/// `output_prepare_ms` (660-827 ms measured 2026-11-12 for a 44.1 kHz track on a
/// 48 kHz shared device). It is skipped whenever the device default already
/// matches the requested rate, which is why the cost only appears on a
/// mismatched-rate library. The result depends on the endpoint's accepted
/// formats alone, so it is cached per (device, requested rate, channels,
/// exclusive) and dropped by three observable signals:
///
/// 1. a different device default format than the one the entry was built under
///    (Windows sound settings, a replacement endpoint reusing the name);
/// 2. a different `OutputSettingsRequest` revision, so a device switch or
///    exclusive flip cannot reuse an enumeration from another endpoint even when
///    the new one reports an identical default;
/// 3. a device-resolution fallback, which means the requested endpoint vanished.
///
/// A miss costs one enumeration; a wrong hit would open the stream at the wrong
/// sample rate. Every ambiguity here therefore resolves to a miss.
#[derive(Default)]
pub(super) struct OutputNegotiationCache {
    entries: Vec<(NegotiationKey, Negotiated)>,
    revision: Option<u64>,
    cache_hits: u64,
    cache_misses: u64,
}

impl OutputNegotiationCache {
    const CAPACITY: usize = 8;

    pub(super) fn counts(&self) -> (u64, u64) {
        (self.cache_hits, self.cache_misses)
    }

    /// Scope the cache to one settings revision and one resolved device.
    fn begin(&mut self, revision: u64, requested_device_selected: bool) {
        if self.revision != Some(revision) {
            self.entries.clear();
            self.revision = Some(revision);
        }
        if !requested_device_selected {
            self.entries.clear();
        }
    }

    fn get(
        &mut self,
        key: &NegotiationKey,
        defaults: Option<ReportedDefaults>,
    ) -> Option<Negotiated> {
        let defaults = defaults?;
        let hit = self
            .entries
            .iter()
            .find(|(existing, value)| existing == key && value.defaults == defaults)
            .map(|(_, value)| *value);
        match hit {
            Some(value) => {
                self.cache_hits = self.cache_hits.saturating_add(1);
                Some(value)
            }
            None => {
                self.cache_misses = self.cache_misses.saturating_add(1);
                None
            }
        }
    }

    fn put(&mut self, key: NegotiationKey, value: Negotiated) {
        self.entries.retain(|(existing, _)| existing != &key);
        if self.entries.len() == Self::CAPACITY {
            self.entries.remove(0);
        }
        self.entries.push((key, value));
    }

    #[cfg(test)]
    fn entry_count(&self) -> usize {
        self.entries.len()
    }
}

pub(super) fn prepare_playback_output(
    shared_state: &Arc<SharedState>,
    request: OutputSettingsRequest,
    cache: &mut OutputNegotiationCache,
) -> Option<PlaybackOutputPlan> {
    let host = cpal::default_host();
    let (device, requested_device_selected) = match select_output_device(&host, request.device_id) {
        Some((d, selected)) => {
            let name = d.name().unwrap_or_else(|_| "Unknown".to_string());
            log::info!("Using audio device: {}", name);
            (d, selected)
        }
        None => {
            log::error!("Failed to play: No audio output device found");
            shared_state.state.store(PlayerState::Stopped);
            return None;
        }
    };

    let requested_sample_rate = shared_state.sample_rate.load(Ordering::Relaxed) as u32;
    let channels = shared_state.channels.load(Ordering::Relaxed) as u16;

    if channels == 0 {
        log::error!("Failed to play: Invalid channel count (0)");
        shared_state.state.store(PlayerState::Stopped);
        return None;
    }

    cache.begin(request.revision, requested_device_selected);
    let prefer_default_output_config = shared_state
        .prefer_default_output_config
        .load(Ordering::Relaxed);
    let device_name = device.name().unwrap_or_else(|_| "Unknown".to_string());
    let (actual_sample_rate, buffer_size) = negotiate_output_config(
        &device,
        &device_name,
        requested_sample_rate,
        channels,
        request.exclusive_mode,
        prefer_default_output_config,
        cache,
    );
    let (cache_hits, cache_misses) = cache.counts();
    shared_state.publish_output_negotiation_counts(cache_hits, cache_misses);

    log::info!(
        "Opening stream: {} Hz (requested {}), {} channels, exclusive={}",
        actual_sample_rate,
        requested_sample_rate,
        channels,
        request.exclusive_mode
    );

    Some(PlaybackOutputPlan {
        device,
        requested_device_selected,
        requested_sample_rate,
        actual_sample_rate,
        channels,
        config: StreamConfig {
            channels,
            sample_rate: cpal::SampleRate(actual_sample_rate),
            buffer_size,
        },
    })
}

pub(super) fn build_requested_output_stream(
    output_plan: &PlaybackOutputPlan,
    context: &OutputStreamContext<'_>,
    dsp_params: &DspParamRefs<'_>,
    resampler_config: ResamplerConfig,
) -> Result<BuiltOutputStream, String> {
    // The startup defaults are not a playback format. Build every stream's
    // chain here, including the first, before the realtime callback starts.
    let dsp_chain = build_dsp_chain(
        output_plan.channels as usize,
        output_plan.requested_sample_rate,
        context,
        dsp_params,
    )?;

    log::info!("Building output stream...");
    let stream = build_output_stream_with_callback(
        &output_plan.device,
        &output_plan.config,
        output_plan.channels as usize,
        output_plan.requested_sample_rate,
        output_plan.actual_sample_rate,
        resampler_config,
        dsp_chain,
        context,
    )?;

    Ok(BuiltOutputStream {
        stream,
        source_sample_rate: output_plan.requested_sample_rate,
        output_sample_rate: output_plan.actual_sample_rate,
        source_channels: output_plan.channels as usize,
        channels: output_plan.channels as usize,
    })
}

pub(super) fn build_fallback_output_stream(
    output_plan: &PlaybackOutputPlan,
    context: &OutputStreamContext<'_>,
    dsp_params: &DspParamRefs<'_>,
    resampler_config: ResamplerConfig,
) -> Result<BuiltOutputStream, String> {
    let fallback_config: StreamConfig = output_plan
        .device
        .default_output_config()
        .map_err(|e| format!("Cannot get device default config: {}", e))?
        .into();
    let fallback_sample_rate = fallback_config.sample_rate.0;
    let fallback_channels = fallback_config.channels as usize;
    // Channel conversion precedes DSP, but sample-rate conversion follows it.
    let fallback_chain = build_dsp_chain(
        fallback_channels,
        output_plan.requested_sample_rate,
        context,
        dsp_params,
    )?;

    let stream = build_output_stream_with_callback(
        &output_plan.device,
        &fallback_config,
        fallback_channels,
        output_plan.requested_sample_rate,
        fallback_sample_rate,
        resampler_config,
        fallback_chain,
        context,
    )?;

    Ok(BuiltOutputStream {
        stream,
        source_sample_rate: output_plan.requested_sample_rate,
        output_sample_rate: fallback_sample_rate,
        source_channels: output_plan.channels as usize,
        channels: fallback_channels,
    })
}

fn build_dsp_chain(
    channels: usize,
    sample_rate: u32,
    context: &OutputStreamContext<'_>,
    params: &DspParamRefs<'_>,
) -> Result<crate::processor::DspChain, String> {
    let (chain, convolver_control) = LockfreeDspContext::build_dsp_chain(
        channels,
        sample_rate,
        Arc::clone(params.eq_params),
        Arc::clone(params.saturation_params),
        Arc::clone(params.crossfeed_params),
        Arc::clone(params.limiter_params),
        Arc::clone(params.volume_params),
        Arc::clone(params.noise_shaper_params),
        Arc::clone(params.dynamic_loudness_params),
        Arc::clone(params.dynamic_loudness_telemetry),
        context.dsp_ctx.convolver_is_enabled(),
    )?;
    context
        .dsp_ctx
        .register_convolver_control(convolver_control, sample_rate);
    Ok(chain)
}

#[allow(clippy::too_many_arguments)]
fn build_output_stream_with_callback(
    device: &Device,
    config: &StreamConfig,
    channels: usize,
    source_sample_rate: u32,
    output_sample_rate: u32,
    resampler_config: ResamplerConfig,
    mut dsp_chain: crate::processor::DspChain,
    context: &OutputStreamContext<'_>,
) -> Result<Stream, String> {
    let mut resampler = if output_sample_rate != source_sample_rate {
        Some(
            StreamingResampler::with_quality(
                channels,
                source_sample_rate,
                output_sample_rate,
                resampler_config.phase_response,
                resampler_config.quality,
            )
            .map_err(|e| format!("Failed to create resampler: {}", e))?,
        )
    } else {
        None
    };

    let cb_shared = Arc::clone(context.shared_state);
    let cb_loudness_state = Arc::clone(context.loudness_state);
    let cb_spectrum_tx = context.spectrum_tx.clone();
    let mut scratch = CallbackScratch::new(channels);
    if let Some(resampler) = resampler.as_ref() {
        // The render loop feeds at most AUDIO_PROCESS_BUFFER_FRAMES of input per
        // call (callback.rs `.min(AUDIO_PROCESS_BUFFER_FRAMES)`). Per-call output
        // is capped to the core's exact rational bound, so the leftover reserve
        // only needs to cover one such call.
        scratch.reserve_resample_leftover(resample_stream::max_output_samples_for_input(
            resampler,
            AUDIO_PROCESS_BUFFER_FRAMES,
            channels,
        )?);
    }
    let mut final_noise_shaper = crate::player::callback::FinalNoiseShaper::new(
        channels,
        output_sample_rate,
        Arc::clone(context.dsp_ctx.noise_shaper_params()),
    )?;

    device
        .build_output_stream(
            config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                crate::runtime::audio_thread_init();
                #[cfg(debug_assertions)]
                debug_assert!(crate::runtime::audio_thread_float_mode_is_enabled());

                #[cfg(debug_assertions)]
                assert_no_alloc(|| {
                    audio_callback_lockfree(
                        data,
                        &cb_shared,
                        &mut dsp_chain,
                        Some(&mut final_noise_shaper),
                        &cb_loudness_state,
                        &cb_spectrum_tx,
                        channels,
                        &mut resampler,
                        &mut scratch,
                    );
                });

                #[cfg(not(debug_assertions))]
                audio_callback_lockfree(
                    data,
                    &cb_shared,
                    &mut dsp_chain,
                    Some(&mut final_noise_shaper),
                    &cb_loudness_state,
                    &cb_spectrum_tx,
                    channels,
                    &mut resampler,
                    &mut scratch,
                );
            },
            |err| log::error!("Stream error: {}", err),
            None,
        )
        .map_err(|e| e.to_string())
}

fn select_output_device(host: &Host, requested_device_id: Option<usize>) -> Option<(Device, bool)> {
    if let Some(id) = requested_device_id {
        log::info!("Attempting to select device by ID: {}", id);
        return host
            .output_devices()
            .ok()
            .and_then(|mut devices| devices.nth(id))
            .map(|device| (device, true))
            .or_else(|| {
                log::warn!("Device ID {} not found, falling back to default", id);
                host.default_output_device().map(|device| (device, false))
            });
    }

    host.default_output_device().map(|device| (device, true))
}

fn negotiate_output_config(
    device: &Device,
    device_name: &str,
    requested_sample_rate: u32,
    channels: u16,
    use_exclusive: bool,
    prefer_default_output_config: bool,
    cache: &mut OutputNegotiationCache,
) -> (u32, cpal::BufferSize) {
    // Reading the default config is cheap (one GetMixFormat on WASAPI) and is the
    // per-call ground truth for "what is this endpoint now". It doubles as the
    // cache's invalidation token, so a format change can never be masked.
    let defaults = device
        .default_output_config()
        .ok()
        .map(|config| ReportedDefaults {
            sample_rate: config.sample_rate().0,
            channels: config.channels(),
        });

    if !use_exclusive {
        if let Some(reported) = defaults {
            if reported.channels == channels && prefer_default_output_config {
                log::info!(
                    "Using device default output config for quick start: {} Hz, {} channels (source {} Hz)",
                    reported.sample_rate,
                    channels,
                    requested_sample_rate
                );
                return (reported.sample_rate, cpal::BufferSize::Default);
            }
            if reported.sample_rate == requested_sample_rate && reported.channels == channels {
                log::info!(
                    "Using device default output config directly: {} Hz, {} channels",
                    requested_sample_rate,
                    channels
                );
                return (requested_sample_rate, cpal::BufferSize::Default);
            }
        }
    }

    let key = NegotiationKey {
        device: device_name.to_string(),
        requested_sample_rate,
        channels,
        exclusive: use_exclusive,
    };
    if let Some(cached) = cache.get(&key, defaults) {
        log::info!(
            "Reusing negotiated output config for '{}': {} Hz, {} channels (requested {} Hz, exclusive={})",
            device_name,
            cached.actual_sample_rate,
            channels,
            requested_sample_rate,
            use_exclusive
        );
        return (cached.actual_sample_rate, cached.buffer_size);
    }
    let (actual_sample_rate, buffer_size) =
        enumerate_supported_output_config(device, requested_sample_rate, channels, use_exclusive);
    // Without a default-config token the entry could never be validated later, so
    // it is deliberately not stored.
    if let Some(reported) = defaults {
        cache.put(
            key,
            Negotiated {
                defaults: reported,
                actual_sample_rate,
                buffer_size,
            },
        );
    }
    (actual_sample_rate, buffer_size)
}

/// Probe every format the endpoint accepts. Only called on a cache miss: this is
/// the 660-827 ms path.
fn enumerate_supported_output_config(
    device: &Device,
    requested_sample_rate: u32,
    channels: u16,
    use_exclusive: bool,
) -> (u32, cpal::BufferSize) {
    match device.supported_output_configs() {
        Ok(configs) => {
            let configs: Vec<_> = configs.collect();
            log::info!("Device supports {} output configurations", configs.len());

            let mut best_rate = None;
            let mut max_supported_rate = 0u32;

            for config in &configs {
                let min_rate = config.min_sample_rate().0;
                let max_rate = config.max_sample_rate().0;
                log::debug!(
                    "  Config: {} ch, {}-{} Hz",
                    config.channels(),
                    min_rate,
                    max_rate
                );

                if config.channels() != channels {
                    continue;
                }

                if max_rate > max_supported_rate {
                    max_supported_rate = max_rate;
                }

                if requested_sample_rate >= min_rate && requested_sample_rate <= max_rate {
                    best_rate = Some(requested_sample_rate);
                    break;
                }

                if best_rate.is_none() {
                    for multiplier in [2u32, 4u32] {
                        if let Some(candidate) = requested_sample_rate.checked_mul(multiplier) {
                            if candidate >= min_rate
                                && candidate <= max_rate
                                && candidate <= MAX_DAC_RATE
                            {
                                best_rate = Some(candidate);
                                log::debug!(
                                    "Found same-family rate: {} Hz ({}x requested)",
                                    candidate,
                                    multiplier
                                );
                                break;
                            }
                        }
                    }
                }
            }

            let final_rate = best_rate.unwrap_or_else(|| {
                if max_supported_rate > 0 {
                    log::warn!(
                        "Requested {} Hz not supported, using device max {} Hz",
                        requested_sample_rate,
                        max_supported_rate
                    );
                    max_supported_rate
                } else {
                    device
                        .default_output_config()
                        .map(|c| c.sample_rate().0)
                        .unwrap_or(48000)
                }
            });

            let buffer_size = if use_exclusive && best_rate.is_some() {
                cpal::BufferSize::Fixed(512)
            } else {
                cpal::BufferSize::Default
            };

            (final_rate, buffer_size)
        }
        Err(e) => {
            log::warn!("Failed to query device configs: {}. Using default.", e);
            let rate = device
                .default_output_config()
                .map(|c| c.sample_rate().0)
                .unwrap_or(48000);
            (rate, cpal::BufferSize::Default)
        }
    }
}

pub(super) fn activate_started_stream(
    stream_slot: &mut Option<Stream>,
    built_stream: BuiltOutputStream,
    shared_state: &SharedState,
    output_settings: OutputSettingsRequest,
) -> Result<(), String> {
    let BuiltOutputStream {
        stream: started_stream,
        source_sample_rate,
        output_sample_rate,
        source_channels,
        channels,
    } = built_stream;
    if let Err(e) = started_stream.play() {
        // The stream never started; dropping it here (non-RT thread) is safe.
        // Do NOT mark Playing — the caller branches to the fallback/rebuild
        // path immediately instead of waiting for the progress watchdog.
        return Err(format!("stream.play() failed: {}", e));
    }
    shared_state.mark_stream_play_returned();
    shared_state.mark_active_output_stream_with_settings(
        source_sample_rate,
        output_sample_rate,
        source_channels,
        channels,
        output_settings,
    );
    *stream_slot = Some(started_stream);

    // Only transition to Playing if the user has not paused during stream
    // creation. If paused, pause the stream immediately and skip STARTED.
    if shared_state.state.load() == PlayerState::Paused {
        if let Some(stream) = stream_slot {
            let _ = stream.pause();
        }
        return Ok(());
    }

    shared_state.state.store(PlayerState::Playing);
    shared_state
        .event_flags
        .fetch_or(EVENT_PLAYBACK_STARTED, Ordering::Release);
    Ok(())
}

pub(super) fn detect_output_bits(device: &Device, fallback_bits: u32) -> u32 {
    match device.default_output_config() {
        Ok(cfg) => match cfg.sample_format() {
            cpal::SampleFormat::I16 => 16,
            cpal::SampleFormat::I32 => 24,
            cpal::SampleFormat::F32 => 24,
            _ => fallback_bits.max(16),
        },
        Err(_) => fallback_bits.max(16),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_stream_chain_applies_parameters_and_kernels_loaded_before_playback() {
        for channels in [1, 2] {
            for source_rate in [44_100, 48_000, 96_000] {
                let dsp_ctx = Arc::new(LockfreeDspContext::from_params(
                    Arc::new(AtomicIirEqParams::new()),
                    Arc::new(AtomicSaturationParams::new()),
                    Arc::new(AtomicCrossfeedParams::new()),
                    Arc::new(AtomicPeakLimiterParams::new()),
                    Arc::new(AtomicVolumeParams::new()),
                    Arc::new(AtomicNoiseShaperParams::new()),
                    Arc::new(AtomicDynamicLoudnessParams::new()),
                ));
                let shared = Arc::new(SharedState::new());
                let loudness = Arc::new(AtomicLoudnessState::default());
                let telemetry = Arc::new(AtomicDynamicLoudnessTelemetry::new());
                let (spectrum_tx, _spectrum_rx) = crossbeam::channel::bounded(1);
                let context = OutputStreamContext {
                    shared_state: &shared,
                    dsp_ctx: &dsp_ctx,
                    loudness_state: &loudness,
                    spectrum_tx: &spectrum_tx,
                };
                let params = DspParamRefs {
                    eq_params: &dsp_ctx.eq_params,
                    saturation_params: &dsp_ctx.saturation_params,
                    crossfeed_params: &dsp_ctx.crossfeed_params,
                    limiter_params: &dsp_ctx.limiter_params,
                    volume_params: &dsp_ctx.volume_params,
                    noise_shaper_params: &dsp_ctx.noise_shaper_params,
                    dynamic_loudness_params: &dsp_ctx.dynamic_loudness_params,
                    dynamic_loudness_telemetry: &telemetry,
                };

                // No chain exists yet, as at runtime startup. The first stream
                // must adopt both control parameters and the merged IR/FIR.
                // Isolate the known linear gains from other effects' defaults.
                dsp_ctx.saturation_params.set_enabled(false);
                dsp_ctx.crossfeed_params.set_enabled(false);
                dsp_ctx.dynamic_loudness_params.set_enabled(false);
                dsp_ctx.limiter_params.set_enabled(false);
                dsp_ctx.volume_params.set_volume(0.5);
                dsp_ctx
                    .set_external_ir_convolver(&vec![0.25; channels], channels)
                    .expect("pre-play IR");
                dsp_ctx
                    .set_fir_convolver(&vec![0.5; channels], channels)
                    .expect("pre-play FIR");
                let mut chain = build_dsp_chain(channels, source_rate, &context, &params)
                    .expect("first stream chain");
                let mut samples = vec![0.5; 512 * channels];
                for _ in 0..16 {
                    samples.fill(0.5);
                    let progress = chain.process(&mut samples, channels).expect("DSP process");
                    assert_eq!(progress.produced_frames(), 512);
                }
                // 0.5 input * 0.5 volume * 0.25 IR * 0.5 FIR. Checking the
                // signal catches a missing registration or wrong rate domain,
                // both of which can silently bypass convolution without errors.
                assert!(
                    samples.iter().all(|sample| (sample - 0.03125).abs() < 1e-6),
                    "{channels} channels at {source_rate} Hz: {}",
                    samples[0]
                );
            }
        }
    }

    const DEFAULTS_48K_STEREO: ReportedDefaults = ReportedDefaults {
        sample_rate: 48_000,
        channels: 2,
    };
    const DEFAULTS_44K_STEREO: ReportedDefaults = ReportedDefaults {
        sample_rate: 44_100,
        channels: 2,
    };

    fn key(requested_sample_rate: u32, channels: u16, exclusive: bool) -> NegotiationKey {
        NegotiationKey {
            device: "Speakers (Test)".to_string(),
            requested_sample_rate,
            channels,
            exclusive,
        }
    }

    fn negotiated(defaults: ReportedDefaults, actual_sample_rate: u32) -> Negotiated {
        Negotiated {
            defaults,
            actual_sample_rate,
            buffer_size: cpal::BufferSize::Default,
        }
    }

    #[test]
    fn negotiation_cache_hits_only_for_the_same_endpoint_and_request() {
        let mut cache = OutputNegotiationCache::default();
        cache.begin(1, true);
        let request = key(44_100, 2, false);
        assert!(cache.get(&request, Some(DEFAULTS_48K_STEREO)).is_none());
        cache.put(request.clone(), negotiated(DEFAULTS_48K_STEREO, 48_000));

        // Same device, same request, same reported default: the 660-827 ms
        // enumeration is skipped.
        assert_eq!(
            cache.get(&request, Some(DEFAULTS_48K_STEREO)),
            Some(negotiated(DEFAULTS_48K_STEREO, 48_000))
        );
        assert_eq!(cache.counts(), (1, 1));

        // Every field of the request is part of the identity.
        assert!(cache
            .get(&key(96_000, 2, false), Some(DEFAULTS_48K_STEREO))
            .is_none());
        assert!(cache
            .get(&key(44_100, 1, false), Some(DEFAULTS_48K_STEREO))
            .is_none());
        assert!(cache
            .get(&key(44_100, 2, true), Some(DEFAULTS_48K_STEREO))
            .is_none());
        let other_device = NegotiationKey {
            device: "Headphones (Test)".to_string(),
            ..request.clone()
        };
        assert!(cache
            .get(&other_device, Some(DEFAULTS_48K_STEREO))
            .is_none());
    }

    #[test]
    fn unchanged_request_renegotiates_when_the_device_default_format_moves() {
        let mut cache = OutputNegotiationCache::default();
        cache.begin(7, true);
        let request = key(44_100, 2, false);
        cache.put(request.clone(), negotiated(DEFAULTS_48K_STEREO, 48_000));
        assert!(cache.get(&request, Some(DEFAULTS_48K_STEREO)).is_some());

        // The endpoint was reconfigured (or replaced by one reusing the name) and
        // now reports 44.1 kHz. Reusing the 48 kHz entry would open the stream at
        // the wrong rate, so this must miss.
        assert!(cache.get(&request, Some(DEFAULTS_44K_STEREO)).is_none());

        // An unreadable default config cannot validate an entry.
        assert!(cache.get(&request, None).is_none());
    }

    #[test]
    fn a_new_output_settings_revision_and_a_device_fallback_drop_entries() {
        let mut cache = OutputNegotiationCache::default();
        cache.begin(1, true);
        let request = key(44_100, 2, false);
        cache.put(request.clone(), negotiated(DEFAULTS_48K_STEREO, 48_000));
        assert_eq!(cache.entry_count(), 1);

        // Same revision: the entry survives a load.
        cache.begin(1, true);
        assert_eq!(cache.entry_count(), 1);

        // A device or exclusive-mode change bumps the revision.
        cache.begin(2, true);
        assert_eq!(cache.entry_count(), 0);
        assert!(cache.get(&request, Some(DEFAULTS_48K_STEREO)).is_none());

        // The requested endpoint vanished, so the device that answers is not the
        // one the entries were built for.
        cache.begin(2, true);
        cache.put(request.clone(), negotiated(DEFAULTS_48K_STEREO, 48_000));
        assert_eq!(cache.entry_count(), 1);
        cache.begin(2, false);
        assert_eq!(cache.entry_count(), 0);
    }

    #[test]
    fn cache_evicts_oldest_entry_at_capacity() {
        let mut cache = OutputNegotiationCache::default();
        cache.begin(1, true);
        let rates = [
            44_100u32, 48_000, 88_200, 96_000, 176_400, 192_000, 32_000, 22_050, 11_025,
        ];
        for (index, rate) in rates.iter().enumerate() {
            cache.put(key(*rate, 2, false), negotiated(DEFAULTS_48K_STEREO, *rate));
            assert!(cache.entry_count() <= OutputNegotiationCache::CAPACITY);
            if index >= OutputNegotiationCache::CAPACITY {
                // The first entry is gone; the newest one is present.
                assert!(cache
                    .get(&key(rates[0], 2, false), Some(DEFAULTS_48K_STEREO))
                    .is_none());
                assert!(cache
                    .get(&key(*rate, 2, false), Some(DEFAULTS_48K_STEREO))
                    .is_some());
            }
        }
    }

    #[test]
    fn storing_the_same_request_twice_keeps_one_entry() {
        let mut cache = OutputNegotiationCache::default();
        cache.begin(1, true);
        let request = key(44_100, 2, false);
        cache.put(request.clone(), negotiated(DEFAULTS_48K_STEREO, 48_000));
        cache.put(request.clone(), negotiated(DEFAULTS_48K_STEREO, 48_000));
        assert_eq!(cache.entry_count(), 1);
    }
}
