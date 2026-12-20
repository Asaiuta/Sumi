//! Persistent local streaming session assembled from the isolated windowed planes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use thiserror::Error;

use crate::config::{PhaseResponse, ResampleQuality};
use crate::decoder::StreamingDecoder;
use crate::player::resample_stream;
use crate::processor::{StreamingProcessor, StreamingResampler};

use super::memory::{
    DecodedMemoryLedger, DecodedMemoryOwner, DecodedMemoryReservation,
    process_decoded_memory_ledger,
};
use super::pcm_window::{
    PcmWindow, PcmWindowAccessError, PcmWindowParts, geometry::PcmWindowGeometry,
    writer::PcmWindowWriter,
};
use super::producer::{
    PersistentProducerHandle, ProducerCommand, ProducerCommandKind, ProducerSlot,
    ProducerWorkerControl, WindowPublishError, WindowSlotPublisher,
};
use super::rt_view::{
    ProducerSnapshot, StreamingDecodeState, StreamingRtView, WindowIdentitySnapshot, WindowSeekKind,
};
use super::source::{
    OpenedSource, StreamRecoveryPolicy, StreamSourceCapabilities, StreamSourceIdentity,
};

const MIN_BACKPRESSURE_PARK: Duration = Duration::from_micros(250);
const MAX_BACKPRESSURE_PARK: Duration = Duration::from_millis(50);
/// Initial producer-thread resample scratch depth, in frames.
const RESAMPLE_SCRATCH_FRAMES: usize = 16_384;

#[derive(Clone, Copy)]
pub(crate) struct LocalSessionConfig {
    pub target_output_sample_rate: Option<u32>,
    pub epoch: u64,
    pub origin_frame: u64,
    pub phase_response: PhaseResponse,
    pub resample_quality: ResampleQuality,
    /// Memory-ledger owner for the session window. Preload sessions charge
    /// `PendingPlayback` so active + pending budgets stay visible separately.
    pub window_owner: super::memory::DecodedMemoryOwner,
}

#[derive(Debug, Error)]
pub(crate) enum StreamingSessionError {
    #[error("failed to spawn persistent producer: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("decoder probe failed: {0}")]
    Decoder(String),
    #[error("memory reservation failed: {0}")]
    Reservation(String),
    #[error("source channels {source_channels} do not match window channels {window_channels}")]
    ChannelMismatch {
        source_channels: usize,
        window_channels: usize,
    },
}

#[derive(Debug, Error)]
enum WorkerError {
    #[error("decoder error: {0}")]
    Decoder(String),
    #[error("resampler error: {0}")]
    Resampler(String),
    #[error("memory reservation error: {0}")]
    Reservation(String),
    #[error("window error: {0:?}")]
    Window(PcmWindowAccessError),
}

pub struct PersistentStreamingSession {
    pub(crate) rt: Arc<StreamingRtView>,

    pub(crate) identity: StreamSourceIdentity,
    pub(crate) capabilities: StreamSourceCapabilities,
    pub(crate) recovery: StreamRecoveryPolicy,
    pub(crate) producer: PersistentProducerHandle,

    pub(crate) output_sample_rate: u32,
    pub(crate) channels: usize,
    pub(crate) total_frames: u64,
    pub(crate) metadata: crate::decoder::TrackMetadata,
}

impl std::fmt::Debug for PersistentStreamingSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PersistentStreamingSession")
            .field("identity", &self.identity)
            .field("capabilities", &self.capabilities)
            .field("recovery", &self.recovery)
            .field("producer_generation", &self.producer.generation())
            .finish_non_exhaustive()
    }
}

impl PersistentStreamingSession {
    /// Promote the session's primary window to the active memory owner. Called
    /// by the audio thread when a preloaded session becomes the active one.
    pub(crate) fn reown_window(&self, owner: super::memory::DecodedMemoryOwner) {
        if let Some(window) = self.rt.load_window_after_generation_change() {
            window.reown(owner);
        }
    }

    pub(crate) fn start_local_with_capacity_and_range(
        opened: OpenedSource,
        capacity_bytes: usize,
        config: LocalSessionConfig,
        frame_range_ticks: Option<(u64, Option<u64>)>,
        producer_slot: ProducerSlot,
    ) -> Result<Self, StreamingSessionError> {
        let OpenedSource {
            generation,
            source,
            cancel,
            capabilities,
            identity,
            recovery,
        } = opened;
        let mut builder = StreamingDecoder::probe_opened_source(source, Some(cancel.clone()))
            .map_err(|error| StreamingSessionError::Decoder(error.to_string()))?;
        if let Some((start_tick, end_tick)) = frame_range_ticks {
            let (start_frame, end_frame) = crate::cue_sheet::frame_range_for_audio(
                start_tick,
                end_tick,
                builder.info().sample_rate,
                builder.info().total_frames,
                builder.info().duration_secs,
            )
            .map_err(StreamingSessionError::Decoder)?;
            builder = builder
                .with_frame_range(start_frame, end_frame)
                .map_err(|error| StreamingSessionError::Decoder(error.to_string()))?;
        }
        let geometry = session_window_geometry(
            builder.info().channels,
            config
                .target_output_sample_rate
                .unwrap_or(builder.info().sample_rate),
            capabilities,
            capacity_bytes,
        )?;
        let parts = PcmWindow::create(
            geometry,
            config.epoch,
            config.origin_frame,
            config.window_owner,
        )
        .map_err(|error| StreamingSessionError::Reservation(error.to_string()))?;
        Self::start_local_from_builder(
            (generation, producer_slot, cancel),
            capabilities,
            identity,
            recovery,
            builder,
            parts,
            config,
        )
    }

    #[cfg(test)]
    pub(crate) fn start_local(
        opened: OpenedSource,
        parts: PcmWindowParts,
        config: LocalSessionConfig,
    ) -> Result<Self, StreamingSessionError> {
        let OpenedSource {
            generation,
            source,
            cancel,
            capabilities,
            identity,
            recovery,
        } = opened;
        let builder = StreamingDecoder::probe_opened_source(source, Some(cancel.clone()))
            .map_err(|error| StreamingSessionError::Decoder(error.to_string()))?;
        Self::start_local_from_builder(
            (
                generation,
                super::producer::ProducerAdmission::default().try_acquire()?,
                cancel,
            ),
            capabilities,
            identity,
            recovery,
            builder,
            parts,
            config,
        )
    }

    fn start_local_from_builder(
        (generation, producer_slot, cancel): (u64, ProducerSlot, crate::decoder::DecodeCancelToken),
        capabilities: StreamSourceCapabilities,
        identity: StreamSourceIdentity,
        recovery: StreamRecoveryPolicy,
        builder: audio_engine_core::decoder::StreamingDecoderBuilder,
        parts: PcmWindowParts,
        config: LocalSessionConfig,
    ) -> Result<Self, StreamingSessionError> {
        let PcmWindowParts {
            window,
            writer,
            reader: _,
        } = parts;
        let channels = builder.info().channels;
        if channels != writer.geometry().channels() {
            return Err(StreamingSessionError::ChannelMismatch {
                source_channels: channels,
                window_channels: writer.geometry().channels(),
            });
        }
        let source_sample_rate = builder.info().sample_rate;
        let metadata = builder.info().metadata.clone();
        let output_sample_rate = config
            .target_output_sample_rate
            .unwrap_or(source_sample_rate);
        let total_frames = builder.info().total_frames.map_or(0, |frames| {
            if source_sample_rate == output_sample_rate {
                frames
            } else {
                let numerator = u128::from(frames) * u128::from(output_sample_rate);
                let denominator = u128::from(source_sample_rate.max(1));
                numerator.div_ceil(denominator).min(u128::from(u64::MAX)) as u64
            }
        });
        let decoder_reservation = process_decoded_memory_ledger()
            .try_reserve(
                DecodedMemoryOwner::ProducerScratch,
                builder
                    .staging_buffer_bytes()
                    .map_err(|error| StreamingSessionError::Decoder(error.to_string()))?,
            )
            .map_err(|error| StreamingSessionError::Reservation(error.to_string()))?;
        let rt = Arc::new(StreamingRtView::for_source(matches!(
            identity,
            StreamSourceIdentity::Local(_)
        )));
        rt.install_window(Some(Arc::clone(&window)));
        rt.publish_identity(WindowIdentitySnapshot {
            generation,
            epoch: config.epoch,
            active: true,
        });
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: config.origin_frame,
            produced_end_frame: config.origin_frame,
            decode_state: StreamingDecodeState::Loading,
        });

        let worker_rt = Arc::clone(&rt);
        let producer = PersistentProducerHandle::spawn(
            generation,
            producer_slot,
            cancel,
            move |mut control| {
                worker_rt.record_worker_spawned();
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_worker(
                        crate::player::streaming::session::ProducerInput {
                            builder,
                            decoder_reservation,
                            writer,
                            config,
                            output_sample_rate,
                            startup_frames: capabilities.startup_frames,
                        },
                        &worker_rt,
                        &mut control,
                    )
                }));
                let failed = match outcome {
                    Ok(Ok(())) => false,
                    Ok(Err(error)) => {
                        log::error!("streaming producer {generation} failed: {error}");
                        true
                    }
                    Err(_) => {
                        log::error!("streaming producer {generation} panicked");
                        true
                    }
                };
                if failed && !control.is_cancelled() {
                    let previous = worker_rt.producer();
                    worker_rt.publish_producer(ProducerSnapshot {
                        decode_state: StreamingDecodeState::Failed,
                        ..previous
                    });
                }
                worker_rt.record_worker_exited(control.is_cancelled(), failed);
            },
        )?;

        Ok(Self {
            rt,
            identity,
            capabilities,
            recovery,
            producer,
            output_sample_rate,
            channels,
            total_frames,
            metadata,
        })
    }
}

/// Keep enough PCM for the source's time horizon plus the same amount of
/// resident seek history. The configured byte limit is a ceiling, not a fill
/// target. Round up slots for the horizon, then clamp to the admitted ceiling.
fn session_window_geometry(
    channels: usize,
    sample_rate: u32,
    capabilities: StreamSourceCapabilities,
    capacity_bytes: usize,
) -> Result<PcmWindowGeometry, StreamingSessionError> {
    let limit = PcmWindowGeometry::for_capacity_bytes(channels, capacity_bytes)
        .map_err(|error| StreamingSessionError::Reservation(error.to_string()))?;
    // At 2x, the 200 ms output pool needs 400 ms of source plus the
    // kernel's input lookahead. Reserve at least one second on supported
    // formats so enabling stretch does not resize a live window.
    let ahead_millis = if channels <= 2 && [44_100, 48_000, 96_000].contains(&sample_rate) {
        capabilities.target_ahead_millis.max(1_000)
    } else {
        capabilities.target_ahead_millis
    };
    let ahead_frames = (u128::from(sample_rate) * u128::from(ahead_millis))
        .div_ceil(1_000)
        .max(u128::from(capabilities.startup_frames));
    let slots = (ahead_frames * 2)
        .div_ceil(limit.slot_frames() as u128)
        .min(limit.slot_count() as u128) as usize;
    let slots = slots
        .max(2)
        .checked_next_power_of_two()
        .unwrap_or(limit.slot_count())
        .min(limit.slot_count());
    PcmWindowGeometry::for_slot_count(channels, slots)
        .map_err(|error| StreamingSessionError::Reservation(error.to_string()))
}

#[derive(Default)]
struct ResampleScratch {
    samples: Box<[f64]>,
    _reservation: Option<DecodedMemoryReservation>,
}

impl ResampleScratch {
    fn ensure(
        &mut self,
        samples: usize,
        ledger: &Arc<DecodedMemoryLedger>,
    ) -> Result<(), WorkerError> {
        if self.samples.len() >= samples {
            return Ok(());
        }
        let bytes = samples
            .checked_mul(std::mem::size_of::<f64>())
            .ok_or_else(|| WorkerError::Reservation("Resample scratch size overflow".into()))?;
        // No samples survive between calls. Release the old PCM arena before
        // reserving the new one, so a resize needs only the new capacity.
        *self = Self::default();
        let reservation = ledger
            .try_reserve(DecodedMemoryOwner::ProducerScratch, bytes)
            .map_err(|error| WorkerError::Reservation(error.to_string()))?;
        *self = Self {
            samples: vec![0.0; samples].into_boxed_slice(),
            _reservation: Some(reservation),
        };
        Ok(())
    }
}

struct LiveLoudnessTracker {
    meter: crate::analysis::LoudnessMeter,
    channels: usize,
    publish_interval_frames: u64,
    frames_since_query: u64,
    sequential: bool,
    last_integrated: Option<f64>,
    last_short_term: Option<f64>,
    queried: bool,
}

impl LiveLoudnessTracker {
    const MIN_PUBLISH_DELTA_DB: f64 = 0.25;

    fn new(channels: usize, sample_rate: u32, starts_at_beginning: bool) -> Option<Self> {
        let meter = crate::analysis::LoudnessMeter::new(channels, sample_rate).ok()?;
        Some(Self {
            meter,
            channels: channels.max(1),
            publish_interval_frames: u64::from(sample_rate / 2).max(1),
            frames_since_query: 0,
            sequential: starts_at_beginning,
            last_integrated: None,
            last_short_term: None,
            queried: false,
        })
    }

    fn on_seek(&mut self) {
        self.meter.reset();
        self.queried = false;
        self.frames_since_query = 0;
        self.sequential = false;
    }

    fn ingest(&mut self, samples: &[f64], rt: &StreamingRtView) {
        if samples.is_empty() || self.meter.process(samples).is_err() {
            return;
        }
        self.frames_since_query = self
            .frames_since_query
            .saturating_add((samples.len() / self.channels) as u64);
        if !self.meter.has_reliable_measurement() {
            return;
        }
        if self.queried && self.frames_since_query < self.publish_interval_frames {
            return;
        }
        self.frames_since_query = 0;
        self.queried = true;
        self.publish(rt, false);
    }

    fn finish(&mut self, rt: &StreamingRtView) {
        if !self.meter.has_reliable_measurement() {
            return;
        }
        self.publish(rt, self.sequential);
    }

    fn publish(&mut self, rt: &StreamingRtView, finalized: bool) {
        let integrated = valid_lufs(self.meter.integrated_loudness());
        let short_term = valid_lufs(self.meter.short_term_loudness());
        if integrated.is_none() && short_term.is_none() {
            return;
        }
        let changed = finalized
            || lufs_changed(self.last_integrated, integrated, Self::MIN_PUBLISH_DELTA_DB)
            || lufs_changed(self.last_short_term, short_term, Self::MIN_PUBLISH_DELTA_DB);
        if !changed {
            return;
        }
        self.last_integrated = integrated;
        self.last_short_term = short_term;
        rt.publish_measured_loudness(integrated, short_term, self.meter.true_peak(), finalized);
    }
}

fn valid_lufs(value: f64) -> Option<f64> {
    (value.is_finite() && value > -70.0).then_some(value)
}

fn lufs_changed(previous: Option<f64>, next: Option<f64>, min_delta: f64) -> bool {
    match (previous, next) {
        (Some(old), Some(new)) => (new - old).abs() >= min_delta,
        (None, Some(_)) => true,
        _ => false,
    }
}

struct ProducerInput {
    builder: audio_engine_core::decoder::StreamingDecoderBuilder,
    decoder_reservation: DecodedMemoryReservation,
    writer: PcmWindowWriter,
    config: LocalSessionConfig,
    output_sample_rate: u32,
    startup_frames: u64,
}
fn run_worker(
    input: ProducerInput,
    rt: &StreamingRtView,
    control: &mut ProducerWorkerControl,
) -> Result<(), WorkerError> {
    let ProducerInput {
        builder,
        decoder_reservation,
        writer,
        config,
        output_sample_rate,
        startup_frames,
    } = input;

    let channels = builder.info().channels;
    let input_rate = builder.info().sample_rate;
    let mut decoder = builder
        .build()
        .map_err(|error| WorkerError::Decoder(error.to_string()))?;
    let (mut resampler, resampler_reservation) = if input_rate != output_sample_rate {
        let bytes =
            StreamingResampler::working_buffer_bytes(channels, input_rate, output_sample_rate)
                .map_err(|error| WorkerError::Resampler(error.to_string()))?;
        let reservation = reserve(DecodedMemoryOwner::ResamplerCarry, bytes)?;
        let value = StreamingResampler::with_quality(
            channels,
            input_rate,
            output_sample_rate,
            config.phase_response,
            config.resample_quality,
        )
        .map_err(|error| WorkerError::Resampler(error.to_string()))?;
        (Some(value), Some(reservation))
    } else {
        (None, None)
    };
    let _reservations = (decoder_reservation, resampler_reservation);
    let ledger = process_decoded_memory_ledger();
    let mut resample_scratch = ResampleScratch::default();
    if resampler.is_some() {
        let samples = RESAMPLE_SCRATCH_FRAMES
            .checked_mul(channels)
            .ok_or_else(|| WorkerError::Reservation("Resample scratch size overflow".into()))?;
        resample_scratch.ensure(samples, ledger)?;
    }
    let mut epoch = config.epoch;
    let mut origin_frame = config.origin_frame;
    let mut publisher = WindowSlotPublisher::new(writer, epoch, origin_frame);
    let mut loudness_tracker = LiveLoudnessTracker::new(channels, input_rate, origin_frame == 0);
    let mut discard_output_frames = 0_u64;
    let mut activation_target = None;
    let mut at_eof = false;
    let mut pending_command = None;
    let mut park = MIN_BACKPRESSURE_PARK;

    'worker: loop {
        if control.is_cancelled() {
            return Ok(());
        }
        let mut handled_command = false;
        if let Some(command) = pending_command.take().or_else(|| control.take_latest())
            && command.kind == ProducerCommandKind::SourceSeek
        {
            if command.generation != rt.identity().generation {
                log::warn!(
                    "windowed src-seek: drop gen {} vs identity {}",
                    command.generation,
                    rt.identity().generation
                );
            } else {
                apply_source_seek(
                    command,
                    SourceSeekState {
                        decoder: &mut decoder,
                        resampler: resampler.as_mut(),
                        publisher: &mut publisher,
                        input_rate,
                        output_rate: output_sample_rate,
                        epoch: &mut epoch,
                        origin_frame: &mut origin_frame,
                        discard_output_frames: &mut discard_output_frames,
                        activation_target: &mut activation_target,
                        rt,
                    },
                    control,
                )?;
                if control.is_cancelled() {
                    return Ok(());
                }
                log::debug!(
                    "windowed src-seek: applied serial={} target={} epoch={}",
                    command.serial,
                    command.target_frame,
                    epoch
                );
                control.publish_source_seek_applied(command.serial);
                rt.record_source_seek_applied();
                if let Some(tracker) = loudness_tracker.as_mut() {
                    tracker.on_seek();
                }
                park = MIN_BACKPRESSURE_PARK;
                at_eof = false;
                handled_command = true;
            }
        }
        if at_eof && !handled_command {
            control.park();
            continue;
        }
        update_reclaim_boundary(&mut publisher, rt, origin_frame);
        let Some(decoded) = decoder
            .decode_next_borrowed()
            .map_err(|error| WorkerError::Decoder(error.to_string()))?
        else {
            if let Some(resampler) = resampler.as_mut() {
                loop {
                    let (drained, finished) = resample_stream::drain_into(
                        resampler,
                        &mut resample_scratch.samples,
                        channels,
                    )
                    .map_err(|error| WorkerError::Resampler(error.to_string()))?;
                    if let Some(command) = append_all(
                        &mut publisher,
                        &resample_scratch.samples[..drained],
                        rt,
                        control,
                        origin_frame,
                        startup_frames,
                        &mut park,
                    )? {
                        pending_command = Some(command);
                        continue 'worker;
                    }
                    if control.is_cancelled() {
                        return Ok(());
                    }
                    if finished {
                        break;
                    }
                }
            }
            let progress = publisher.finish_partial().map_err(window_error)?;
            if let Some(tracker) = loudness_tracker.as_mut() {
                tracker.finish(rt);
            }
            publish_progress(
                rt,
                origin_frame,
                progress.produced_end_frame,
                startup_frames,
                true,
            );
            if let Some(command) = control.take_latest() {
                pending_command = Some(command);
                at_eof = false;
                continue 'worker;
            }
            if control.is_cancelled() {
                return Ok(());
            }
            #[cfg(test)]
            before_source_seek_activation(
                control,
                activation_target,
                StreamingDecodeState::EndOfStream,
            );
            activate_source_seek_if_ready(
                rt,
                control,
                epoch,
                &mut activation_target,
                StreamingDecodeState::EndOfStream,
            );
            at_eof = true;
            control.park();
            continue;
        };
        if let Some(tracker) = loudness_tracker.as_mut() {
            tracker.ingest(decoded, rt);
        }
        let mut output = if let Some(resampler) = resampler.as_mut() {
            let input_frames = decoded.len() / channels.max(1);
            let required =
                resample_stream::max_output_samples_for_input(resampler, input_frames, channels)
                    .map_err(WorkerError::Resampler)?;
            resample_scratch.ensure(required, ledger)?;
            let produced = resample_stream::resample_into(
                resampler,
                decoded,
                &mut resample_scratch.samples[..required],
                channels,
            )
            .map_err(|error| WorkerError::Resampler(error.to_string()))?;
            &resample_scratch.samples[..produced]
        } else {
            decoded
        };
        if discard_output_frames != 0 {
            let output_frames = output.len() / channels;
            let discarded = output_frames.min(discard_output_frames as usize);
            output = &output[discarded * channels..];
            discard_output_frames -= discarded as u64;
            if output.is_empty() {
                continue;
            }
        }
        if let Some(command) = append_all(
            &mut publisher,
            output,
            rt,
            control,
            origin_frame,
            startup_frames,
            &mut park,
        )? {
            pending_command = Some(command);
            continue 'worker;
        }
        if let Some(command) = control.take_latest() {
            pending_command = Some(command);
            continue 'worker;
        }
        if control.is_cancelled() {
            return Ok(());
        }
        #[cfg(test)]
        before_source_seek_activation(control, activation_target, rt.producer().decode_state);
        activate_source_seek_if_ready(
            rt,
            control,
            epoch,
            &mut activation_target,
            rt.producer().decode_state,
        );
    }
}

struct SourceSeekState<'a> {
    decoder: &'a mut StreamingDecoder,
    resampler: Option<&'a mut StreamingResampler>,
    publisher: &'a mut WindowSlotPublisher,
    input_rate: u32,
    output_rate: u32,
    epoch: &'a mut u64,
    origin_frame: &'a mut u64,
    discard_output_frames: &'a mut u64,
    activation_target: &'a mut Option<u64>,
    rt: &'a StreamingRtView,
}

fn apply_source_seek(
    command: ProducerCommand,
    state: SourceSeekState<'_>,
    control: &ProducerWorkerControl,
) -> Result<(), WorkerError> {
    let SourceSeekState {
        decoder,
        resampler,
        publisher,
        input_rate,
        output_rate,
        epoch,
        origin_frame,
        discard_output_frames,
        activation_target,
        rt,
    } = state;
    let target_frame = command.target_frame;
    decoder
        .seek(target_frame as f64 / f64::from(output_rate))
        .map_err(|error| WorkerError::Decoder(error.to_string()))?;
    if let Some(resampler) = resampler {
        resampler
            .reset()
            .map_err(|error| WorkerError::Resampler(error.to_string()))?;
    }
    let realized_output_frame = decoder
        .current_frame()
        .saturating_mul(u64::from(output_rate))
        / u64::from(input_rate.max(1));
    *discard_output_frames = target_frame.saturating_sub(realized_output_frame);
    *epoch = epoch
        .checked_add(1)
        .ok_or_else(|| WorkerError::Decoder("streaming epoch overflow".to_string()))?;
    *origin_frame = target_frame;
    let replacement = {
        let _commit = control.lock_seek_publication();
        if control.is_superseded() {
            return Ok(());
        }
        rt.publish_identity(WindowIdentitySnapshot {
            generation: command.generation,
            epoch: *epoch,
            active: false,
        });
        control.take_pending_window()
    };
    if let Some(parts) = replacement {
        *publisher = WindowSlotPublisher::new(parts.writer, 0, 0);
        reset_window_after_readers(publisher, *epoch, target_frame, control)?;
        rt.install_window(Some(parts.window));
    } else {
        reset_window_after_readers(publisher, *epoch, target_frame, control)?;
    }
    rt.publish_render_cursor(target_frame);
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: target_frame,
        produced_end_frame: target_frame,
        decode_state: StreamingDecodeState::Loading,
    });
    *activation_target = Some(target_frame);
    Ok(())
}

fn reset_window_after_readers(
    publisher: &mut WindowSlotPublisher,
    epoch: u64,
    target_frame: u64,
    control: &ProducerWorkerControl,
) -> Result<(), WorkerError> {
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        if control.is_cancelled() {
            return Ok(());
        }
        match publisher.reset_epoch(epoch, target_frame) {
            Ok(()) => return Ok(()),
            Err(PcmWindowAccessError::SlotBusy { .. }) if Instant::now() < deadline => {
                // An already claimed callback slot must finish its copy. The
                // new inactive identity prevents new readers entering it.
                control.park_timeout(Duration::from_millis(1));
            }
            Err(error) => return Err(WorkerError::Window(error)),
        }
    }
}

/// Fires only when the following activation will publish.
#[cfg(test)]
fn before_source_seek_activation(
    control: &ProducerWorkerControl,
    activation_target: Option<u64>,
    state: StreamingDecodeState,
) {
    if activation_target.is_some()
        && matches!(
            state,
            StreamingDecodeState::Ready | StreamingDecodeState::EndOfStream
        )
    {
        control.before_source_seek_activation();
    }
}

/// Activate the applied source seek unless a newer command superseded it. The
/// check and the publication are one commit with the command owner, which
/// deactivates the identity and publishes its command under the same lock. A
/// superseded target is dropped when the worker applies that command.
fn activate_source_seek_if_ready(
    rt: &StreamingRtView,
    control: &ProducerWorkerControl,
    epoch: u64,
    activation_target: &mut Option<u64>,
    state: StreamingDecodeState,
) {
    if activation_target.is_none()
        || !matches!(
            state,
            StreamingDecodeState::Ready | StreamingDecodeState::EndOfStream
        )
    {
        return;
    }
    let _commit = control.lock_seek_publication();
    if control.is_superseded() {
        return;
    }
    let Some(target_frame) = activation_target.take() else {
        return;
    };
    let generation = rt.identity().generation;
    rt.request_seek(target_frame, generation, epoch, WindowSeekKind::Forward);
    rt.publish_identity(WindowIdentitySnapshot {
        generation,
        epoch,
        active: true,
    });
}

fn reserve(
    owner: DecodedMemoryOwner,
    bytes: usize,
) -> Result<DecodedMemoryReservation, WorkerError> {
    process_decoded_memory_ledger()
        .try_reserve(owner, bytes)
        .map_err(|error| WorkerError::Reservation(error.to_string()))
}

fn update_reclaim_boundary(
    publisher: &mut WindowSlotPublisher,
    rt: &StreamingRtView,
    origin_frame: u64,
) {
    let geometry = publisher.geometry();
    let cursor_sequence = geometry
        .sequence_for_frame(origin_frame, rt.render_cursor().max(origin_frame))
        .unwrap_or(0);
    let retained_slots = (geometry.slot_count() / 2).max(1) as u64;
    let mut reclaim_before = cursor_sequence.saturating_sub(retained_slots);
    if let Some(request) = rt.seek_request() {
        let applied_serial = rt.applied_seek().map_or(0, |applied| applied.serial);
        if request.kind == super::rt_view::WindowSeekKind::Backward
            && request.serial > applied_serial
            && let Ok(target_sequence) =
                geometry.sequence_for_frame(origin_frame, request.target_frame)
        {
            reclaim_before = reclaim_before.min(target_sequence);
        }
    }
    if let Some(floor) = rt.retention_floor()
        && let Ok(sequence) = geometry.sequence_for_frame(origin_frame, floor)
    {
        reclaim_before = reclaim_before.min(sequence);
    }
    publisher.set_reclaim_before_sequence(reclaim_before);
    let previous = rt.producer();
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: origin_frame
            .saturating_add(reclaim_before.saturating_mul(geometry.slot_frames() as u64)),
        ..previous
    });
}

fn append_all(
    publisher: &mut WindowSlotPublisher,
    mut samples: &[f64],
    rt: &StreamingRtView,
    control: &mut ProducerWorkerControl,
    origin_frame: u64,
    startup_frames: u64,
    park: &mut Duration,
) -> Result<Option<ProducerCommand>, WorkerError> {
    while !samples.is_empty() {
        if let Some(command) = control.take_latest() {
            return Ok(Some(command));
        }
        update_reclaim_boundary(publisher, rt, origin_frame);
        match publisher.append_borrowed(samples) {
            Ok(progress) => {
                publish_progress(
                    rt,
                    origin_frame,
                    progress.produced_end_frame,
                    startup_frames,
                    false,
                );
                *park = MIN_BACKPRESSURE_PARK;
                return Ok(None);
            }
            Err(error) => {
                let consumed = error.progress.consumed_samples;
                publish_progress(
                    rt,
                    origin_frame,
                    error.progress.produced_end_frame,
                    startup_frames,
                    false,
                );
                samples = &samples[consumed..];
                if control.is_cancelled() {
                    return Ok(None);
                }
                if !matches!(
                    error.source,
                    PcmWindowAccessError::SlotBusy { .. }
                        | PcmWindowAccessError::SlotNotReclaimable { .. }
                ) {
                    return Err(window_error(error));
                }
                control.park_timeout(*park);
                *park = (*park * 2).min(MAX_BACKPRESSURE_PARK);
            }
        }
    }
    Ok(None)
}

fn window_error(error: WindowPublishError) -> WorkerError {
    WorkerError::Window(error.source)
}

fn publish_progress(
    rt: &StreamingRtView,
    origin_frame: u64,
    produced_end_frame: u64,
    startup_frames: u64,
    eof: bool,
) {
    let previous = rt.producer();
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: previous.retained_start_frame,
        produced_end_frame,
        decode_state: if eof {
            StreamingDecodeState::EndOfStream
        } else if produced_end_frame.saturating_sub(origin_frame) >= startup_frames {
            StreamingDecodeState::Ready
        } else {
            StreamingDecodeState::Loading
        },
    });
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Mutex, MutexGuard, OnceLock};
    use std::time::Instant;

    use crate::decoder::DecodeCancelToken;

    use super::*;
    use crate::player::streaming::memory::DecodedMemoryOwner;
    use crate::player::streaming::pcm_window::{
        geometry::PcmWindowGeometry, reader::PcmWindowReader,
    };
    use crate::player::streaming::producer::ProducerReaper;
    use crate::player::streaming::source::{
        LocalFileSourceFactory, OpenRequest, StreamFetchPolicy, StreamOpenIntent,
        StreamSourceFactory,
    };

    #[test]
    fn time_horizon_sizes_pcm_windows_within_byte_limit() {
        let capabilities = StreamSourceCapabilities {
            seekable: true,
            reopen_for_seek: false,
            startup_frames: 12_288,
            target_ahead_millis: 2_000,
        };
        for rate in [44_100, 48_000, 96_000, 192_000] {
            let geometry =
                session_window_geometry(2, rate, capabilities, 128 * 1024 * 1024).unwrap();
            let frames = geometry.slot_count() * geometry.slot_frames();
            assert!(frames >= rate as usize * 4);
            assert!(frames < rate as usize * 8);
        }
        let ordinary = session_window_geometry(2, 44_100, capabilities, 128 * 1024 * 1024).unwrap();
        assert_eq!(ordinary.payload_bytes(), 4 * 1024 * 1024);
        let capped = session_window_geometry(2, 192_000, capabilities, 1024 * 1024).unwrap();
        assert!(capped.payload_bytes() <= 1024 * 1024);
    }

    #[test]
    fn ab_region_retains_a_then_releases_grown_window_on_disable() {
        use crate::player::ab_loop::AbLoopRegionCommand;
        use crate::player::audio_thread::sessions::{
            apply_ab_retention_command, request_resident_window_seek,
        };
        use std::sync::atomic::Ordering;

        let _guard = session_test_guard();
        let baseline = PcmWindowGeometry::for_slot_count(1, 4).unwrap();
        let grown = PcmWindowGeometry::for_slot_count(1, 32).unwrap();
        let fixture = TempWav::pcm16(1, 8_000, &vec![16_384; 160_000]);
        let parts = PcmWindow::create(baseline, 3, 17, DecodedMemoryOwner::ActiveWindow).unwrap();
        let session =
            PersistentStreamingSession::start_local(fixture.open(41), parts, config(8_000))
                .unwrap();
        wait_until(Duration::from_secs(2), || {
            session.rt.producer().produced_end_frame > 8_000
        });
        let original = Arc::downgrade(&session.rt.load_window_after_generation_change().unwrap());
        apply_ab_retention_command(
            &session,
            AbLoopRegionCommand {
                load_generation: 41,
                rt: Arc::clone(&session.rt),
                floor: Some(2_000),
                target: 2_000,
                replacement: Some(
                    PcmWindow::create(grown, 0, 0, DecodedMemoryOwner::ActiveWindow).unwrap(),
                ),
            },
        );
        wait_until(Duration::from_secs(3), || {
            session.rt.identity().active && session.rt.producer().produced_end_frame >= 100_000
        });
        assert!(original.upgrade().is_none());
        let grown_weak = Arc::downgrade(&session.rt.load_window_after_generation_change().unwrap());
        session.rt.publish_render_cursor(100_000);
        let shared = crate::player::SharedState::new();
        shared
            .playback_clock
            .callback
            .position_frames
            .store(100_000, Ordering::Release);
        for _ in 0..5 {
            assert!(request_resident_window_seek(&shared, &session, 0.25).is_some());
        }
        assert_eq!(session.rt.seek_telemetry().source_seek_requests, 1);
        assert!(session.rt.producer().retained_start_frame <= 2_000);
        {
            let mut reader = PcmWindowReader::from_window(
                session.rt.load_window_after_generation_change().unwrap(),
            );
            let claim = reader
                .try_claim_frame(session.rt.identity().epoch, 2_000)
                .unwrap();
            assert!((claim.samples()[0] - 0.5).abs() < 0.000_001);
        }
        apply_ab_retention_command(
            &session,
            AbLoopRegionCommand {
                load_generation: 41,
                rt: Arc::clone(&session.rt),
                floor: None,
                target: 90_000,
                replacement: Some(
                    PcmWindow::create(baseline, 0, 0, DecodedMemoryOwner::ActiveWindow).unwrap(),
                ),
            },
        );
        wait_until(Duration::from_secs(3), || {
            let window = session.rt.load_window_after_generation_change().unwrap();
            session.rt.identity().active
                && window.origin_frame() == 90_000
                && window.geometry() == baseline
        });
        assert!(grown_weak.upgrade().is_none());
        assert_eq!(session.rt.retention_floor(), None);
    }

    #[test]
    fn ab_disable_supersedes_a_late_preparation_activation() {
        use crate::player::ab_loop::AbLoopRegionCommand;
        use crate::player::audio_thread::sessions::apply_ab_retention_command;

        let _guard = session_test_guard();
        let baseline = PcmWindowGeometry::for_slot_count(1, 4).unwrap();
        let fixture = TempWav::pcm16(1, 8_000, &vec![1; 80_000]);
        let parts = PcmWindow::create(baseline, 3, 17, DecodedMemoryOwner::ActiveWindow).unwrap();
        let session =
            PersistentStreamingSession::start_local(fixture.open(42), parts, config(8_000))
                .unwrap();
        wait_until(Duration::from_secs(2), || {
            session.rt.producer().produced_end_frame > 8_000
        });
        let gate = CommitGate::default();
        let worker_gate = gate.clone();
        let mut held = false;
        session.producer.set_before_source_seek_activation(move || {
            if !std::mem::replace(&mut held, true) {
                worker_gate.hold(Duration::from_secs(5));
            }
        });
        apply_ab_retention_command(
            &session,
            AbLoopRegionCommand {
                load_generation: 42,
                rt: Arc::clone(&session.rt),
                floor: Some(2_000),
                target: 2_000,
                replacement: Some(
                    PcmWindow::create(
                        PcmWindowGeometry::for_slot_count(1, 16).unwrap(),
                        0,
                        0,
                        DecodedMemoryOwner::ActiveWindow,
                    )
                    .unwrap(),
                ),
            },
        );
        wait_until(Duration::from_secs(2), || gate.is_reached());
        apply_ab_retention_command(
            &session,
            AbLoopRegionCommand {
                load_generation: 42,
                rt: Arc::clone(&session.rt),
                floor: None,
                target: 40_000,
                replacement: Some(
                    PcmWindow::create(baseline, 0, 0, DecodedMemoryOwner::ActiveWindow).unwrap(),
                ),
            },
        );
        gate.release();
        wait_until(Duration::from_secs(3), || {
            let window = session.rt.load_window_after_generation_change().unwrap();
            session.rt.identity().active
                && window.origin_frame() == 40_000
                && window.geometry() == baseline
        });
        assert_eq!(session.rt.retention_floor(), None);
        assert_eq!(session.rt.seek_request().unwrap().target_frame, 40_000);
        assert_eq!(session.rt.seek_telemetry().requests, 1);
    }

    #[test]
    fn silent_loudness_queries_observe_interval_before_first_publication() {
        let mut tracker = super::LiveLoudnessTracker::new(2, 48000, true).unwrap();
        let rt = StreamingRtView::new();
        // Preserve the first reliable 400 ms window, then throttle retries.
        tracker.ingest(&vec![0.; 19200 * 2], &rt);
        assert!(tracker.queried);
        assert_eq!(tracker.frames_since_query, 0);
        tracker.ingest(&[0.; 512], &rt);
        assert_eq!(tracker.frames_since_query, 256);
        assert!(rt.measured_loudness().is_none());
    }

    #[test]
    fn ab_reclaim_floor_pins_a_and_releases_without_a_seek_request() {
        let geometry = PcmWindowGeometry::for_slot_count(1, 4).unwrap();
        let parts = PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow).unwrap();
        let mut publisher = WindowSlotPublisher::new(parts.writer, 1, 0);
        let rt = StreamingRtView::new();
        rt.publish_render_cursor(geometry.slot_frames() as u64 * 20);
        rt.set_retention_floor(Some(geometry.slot_frames() as u64));
        update_reclaim_boundary(&mut publisher, &rt, 0);
        assert_eq!(
            rt.producer().retained_start_frame,
            geometry.slot_frames() as u64
        );
        rt.set_retention_floor(None);
        update_reclaim_boundary(&mut publisher, &rt, 0);
        assert_eq!(
            rt.producer().retained_start_frame,
            geometry.slot_frames() as u64 * 18
        );
    }

    #[test]
    fn source_seek_waits_for_inflight_callback_reader() {
        let geometry = PcmWindowGeometry::for_slot_count(2, 2).unwrap();
        let parts = PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow).unwrap();
        let mut publisher = WindowSlotPublisher::new(parts.writer, 1, 0);
        publisher
            .append_borrowed(&vec![0.5; geometry.slot_samples()])
            .unwrap();
        let mut reader = parts.reader;
        let claim = reader.try_claim_frame(1, 0).unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let producer = PersistentProducerHandle::spawn(
            1,
            super::super::producer::ProducerAdmission::default()
                .try_acquire()
                .unwrap(),
            DecodeCancelToken::new(),
            move |control| {
                sent.send(reset_window_after_readers(
                    &mut publisher,
                    2,
                    10_000,
                    &control,
                ))
                .unwrap();
            },
        )
        .unwrap();
        assert!(received.recv_timeout(Duration::from_millis(20)).is_err());
        claim.release();
        received
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap();
        drop(producer);
        assert_eq!(parts.window.epoch(), 2);
    }

    struct TempWav {
        path: PathBuf,
    }

    impl TempWav {
        fn pcm16(channels: u16, sample_rate: u32, samples: &[i16]) -> Self {
            let path = std::env::temp_dir().join(format!(
                "sumi-stream-session-{}-{:?}-{}.wav",
                std::process::id(),
                std::thread::current().id(),
                samples.len()
            ));
            let data_bytes = std::mem::size_of_val(samples);
            let mut bytes = Vec::with_capacity(44 + data_bytes);
            bytes.extend_from_slice(b"RIFF");
            bytes.extend_from_slice(&(36_u32 + data_bytes as u32).to_le_bytes());
            bytes.extend_from_slice(b"WAVEfmt ");
            bytes.extend_from_slice(&16_u32.to_le_bytes());
            bytes.extend_from_slice(&1_u16.to_le_bytes());
            bytes.extend_from_slice(&channels.to_le_bytes());
            bytes.extend_from_slice(&sample_rate.to_le_bytes());
            let byte_rate = sample_rate * u32::from(channels) * 2;
            bytes.extend_from_slice(&byte_rate.to_le_bytes());
            bytes.extend_from_slice(&(channels * 2).to_le_bytes());
            bytes.extend_from_slice(&16_u16.to_le_bytes());
            bytes.extend_from_slice(b"data");
            bytes.extend_from_slice(&(data_bytes as u32).to_le_bytes());
            for sample in samples {
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
            let mut file = std::fs::File::create(&path).expect("create WAV fixture");
            file.write_all(&bytes).expect("write WAV fixture");
            file.flush().expect("flush WAV fixture");
            Self { path }
        }

        fn open(&self, generation: u64) -> OpenedSource {
            LocalFileSourceFactory
                .open(OpenRequest {
                    generation,
                    intent: StreamOpenIntent::InitialPlayback,
                    path: &self.path,
                    cancel: DecodeCancelToken::from_flag(Arc::new(AtomicBool::new(false))),
                    source_access: &crate::player::MediaSourceAccess::public_only(),
                    expected_identity: None,
                    fetch_policy: StreamFetchPolicy::LocalOnly,
                })
                .expect("open WAV fixture")
        }
    }

    impl Drop for TempWav {
        fn drop(&mut self) {
            match std::fs::remove_file(&self.path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    log::warn!(
                        "Could not remove temporary WAV fixture {:?}: {error}",
                        self.path
                    );
                }
            }
        }
    }

    fn config(output_sample_rate: u32) -> LocalSessionConfig {
        LocalSessionConfig {
            window_owner: DecodedMemoryOwner::ActiveWindow,
            target_output_sample_rate: Some(output_sample_rate),
            epoch: 3,
            origin_frame: 17,
            phase_response: PhaseResponse::default(),
            resample_quality: ResampleQuality::default(),
        }
    }

    fn wait_until(timeout: Duration, predicate: impl Fn() -> bool) {
        let deadline = Instant::now() + timeout;
        while !predicate() {
            assert!(Instant::now() < deadline, "condition timed out");
            std::thread::yield_now();
        }
    }

    fn session_test_guard() -> MutexGuard<'static, ()> {
        static GUARD: OnceLock<Mutex<()>> = OnceLock::new();
        GUARD
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Holds a publishing thread at a commit point while the test runs the
    /// invalidating side. It spins instead of parking, so a producer command's
    /// unpark token is still there when the worker next parks.
    #[derive(Clone, Default)]
    struct CommitGate {
        reached: Arc<AtomicBool>,
        released: Arc<AtomicBool>,
    }

    impl CommitGate {
        fn hold(&self, limit: Duration) {
            use std::sync::atomic::Ordering;
            self.reached.store(true, Ordering::Release);
            let deadline = Instant::now() + limit;
            while !self.released.load(Ordering::Acquire) && Instant::now() < deadline {
                std::thread::yield_now();
            }
        }

        fn is_reached(&self) -> bool {
            self.reached.load(std::sync::atomic::Ordering::Acquire)
        }

        fn release(&self) {
            self.released
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    /// Hold for publications whose invalidator is a real `AudioPlayer::load`.
    /// Bounded: a load that waits on a commit boundary for the held
    /// publication to finish must not deadlock against the hold.
    const LOAD_COMMIT_HOLD: Duration = Duration::from_secs(2);

    fn missing_track_path() -> String {
        std::env::temp_dir()
            .join(format!(
                "sumi-stream-session-missing-{}-{}.wav",
                std::process::id(),
                rand::random::<u64>()
            ))
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn local_session_publishes_exact_pcm_and_reaches_eof() {
        let _guard = session_test_guard();
        let fixture = TempWav::pcm16(1, 44_100, &[0, 16_384, -16_384, 32_767]);
        let parts = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(1, 1).expect("geometry"),
            3,
            17,
            DecodedMemoryOwner::ActiveWindow,
        )
        .expect("window");
        let session =
            PersistentStreamingSession::start_local(fixture.open(7), parts, config(44_100))
                .expect("start session");
        let mut reader =
            PcmWindowReader::from_window(session.rt.load_window_after_generation_change().unwrap());

        wait_until(Duration::from_secs(2), || {
            session.rt.producer().decode_state == StreamingDecodeState::EndOfStream
        });
        let slot = reader.try_claim_sequence(3, 0).expect("claim PCM");
        assert_eq!(slot.valid_frames(), 4);
        let samples = slot.samples();
        assert_eq!(samples[0], 0.0);
        assert!((samples[1] - 0.5).abs() < 0.000_001);
        assert!((samples[2] + 0.5).abs() < 0.000_001);
        assert!(samples[3] > 0.999);

        assert_eq!(session.output_sample_rate, 44_100);
        assert_eq!(session.channels, 1);
        assert_eq!(session.total_frames, 4);
    }

    #[test]
    fn session_without_target_rate_uses_probed_source_rate() {
        let _guard = session_test_guard();
        let fixture = TempWav::pcm16(1, 48_000, &[0, 0, 0, 0]);
        let parts = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(1, 1).expect("geometry"),
            3,
            17,
            DecodedMemoryOwner::ActiveWindow,
        )
        .expect("window");
        let mut session_config = config(44_100);
        session_config.target_output_sample_rate = None;
        let session =
            PersistentStreamingSession::start_local(fixture.open(12), parts, session_config)
                .expect("start session");

        assert_eq!(session.output_sample_rate, 48_000);
        assert_eq!(session.total_frames, 4);
    }

    #[test]
    fn audio_thread_ready_and_eof_state_machine_is_one_shot() {
        let _guard = session_test_guard();
        let fixture = TempWav::pcm16(1, 44_100, &[0, 0, 0, 0]);
        let parts = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(1, 1).expect("geometry"),
            3,
            17,
            DecodedMemoryOwner::ActiveWindow,
        )
        .expect("window");
        let session =
            PersistentStreamingSession::start_local(fixture.open(13), parts, config(44_100))
                .expect("start session");
        wait_until(Duration::from_secs(2), || {
            session.rt.producer().decode_state == StreamingDecodeState::EndOfStream
        });
        let shared = crate::player::state::SharedState::new();
        shared
            .loading
            .is_loading
            .store(true, std::sync::atomic::Ordering::Release);
        shared
            .streaming
            .streaming_active
            .store(true, std::sync::atomic::Ordering::Release);
        let mut ready_generation = 0;
        let mut autoplay_pending = true;

        session.rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 17,
            produced_end_frame: 17,
            decode_state: StreamingDecodeState::Loading,
        });
        assert!(
            !crate::player::audio_thread::sessions::apply_streaming_session_state(
                &shared,
                &session,
                &mut ready_generation,
                &mut autoplay_pending,
            )
        );
        assert!(
            shared
                .loading
                .is_loading
                .load(std::sync::atomic::Ordering::Acquire)
        );

        session.rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 17,
            produced_end_frame: 21,
            decode_state: StreamingDecodeState::Ready,
        });
        assert!(
            crate::player::audio_thread::sessions::apply_streaming_session_state(
                &shared,
                &session,
                &mut ready_generation,
                &mut autoplay_pending,
            )
        );
        assert!(
            !shared
                .loading
                .is_loading
                .load(std::sync::atomic::Ordering::Acquire)
        );
        assert!(!autoplay_pending);
        assert!(
            !crate::player::audio_thread::sessions::apply_streaming_session_state(
                &shared,
                &session,
                &mut ready_generation,
                &mut autoplay_pending,
            )
        );

        session.rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 17,
            produced_end_frame: 21,
            decode_state: StreamingDecodeState::EndOfStream,
        });
        assert!(
            !crate::player::audio_thread::sessions::apply_streaming_session_state(
                &shared,
                &session,
                &mut ready_generation,
                &mut autoplay_pending,
            )
        );
        assert!(
            shared
                .streaming
                .streaming_decode_finished
                .load(std::sync::atomic::Ordering::Acquire)
        );
        assert!(
            shared
                .streaming
                .streaming_active
                .load(std::sync::atomic::Ordering::Acquire)
        );

        shared
            .loading
            .is_loading
            .store(true, std::sync::atomic::Ordering::Release);
        shared
            .state
            .store(crate::player::state::PlayerState::Playing);
        shared
            .events
            .event_flags
            .store(0, std::sync::atomic::Ordering::Release);
        autoplay_pending = true;
        session.rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 17,
            produced_end_frame: 21,
            decode_state: StreamingDecodeState::Failed,
        });
        assert!(!shared.current_session_requires_reload());
        assert!(
            !crate::player::audio_thread::sessions::apply_streaming_session_state(
                &shared,
                &session,
                &mut ready_generation,
                &mut autoplay_pending,
            )
        );
        assert!(
            !shared
                .loading
                .is_loading
                .load(std::sync::atomic::Ordering::Acquire)
        );
        assert_eq!(
            shared.state.load(),
            crate::player::state::PlayerState::Stopped
        );
        assert!(!autoplay_pending);
        let flags = shared
            .events
            .event_flags
            .load(std::sync::atomic::Ordering::Acquire);
        assert_ne!(flags & crate::player::state::EVENT_PLAYBACK_STOPPED, 0);
        assert_ne!(flags & crate::player::state::EVENT_LOAD_ERROR, 0);
        assert!(shared.current_session_requires_reload());
    }

    #[test]
    fn cancellation_reaps_worker_and_releases_decoder_reservation() {
        let _guard = session_test_guard();
        let geometry = PcmWindowGeometry::for_slot_count(1, 1).expect("geometry");
        let fixture = TempWav::pcm16(1, 44_100, &vec![1; geometry.slot_frames() * 3]);
        let baseline = process_decoded_memory_ledger().snapshot().reserved_by_owner
            [DecodedMemoryOwner::ProducerScratch as usize];
        let parts =
            PcmWindow::create(geometry, 3, 17, DecodedMemoryOwner::ActiveWindow).expect("window");
        let session =
            PersistentStreamingSession::start_local(fixture.open(8), parts, config(44_100))
                .expect("start session");

        wait_until(Duration::from_secs(2), || {
            session.rt.producer().produced_end_frame >= 17 + geometry.slot_frames() as u64
        });
        assert!(
            process_decoded_memory_ledger().snapshot().reserved_by_owner
                [DecodedMemoryOwner::ProducerScratch as usize]
                > baseline
        );
        wait_until(Duration::from_secs(1), || {
            session.rt.seek_telemetry().workers_live == 1
        });
        let worker_rt = Arc::clone(&session.rt);
        session.producer.request_source_seek(2_000);

        let PersistentStreamingSession { producer, .. } = session;
        let reaper = ProducerReaper::new().expect("start reaper");
        let reaper_handle = reaper.handle().expect("reaper handle");
        assert!(producer.retire(&reaper_handle).is_ok(), "submit producer");
        wait_until(Duration::from_secs(2), || reaper_handle.reaped_count() == 1);
        let telemetry = worker_rt.seek_telemetry();
        assert_eq!(telemetry.workers_spawned, 1);
        assert_eq!(telemetry.workers_live, 0);
        assert_eq!(telemetry.workers_cancelled, 1);
        assert_eq!(
            process_decoded_memory_ledger().snapshot().reserved_by_owner
                [DecodedMemoryOwner::ProducerScratch as usize],
            baseline
        );
    }

    #[test]
    fn resample_scratch_replaces_reserved_capacity_and_rejects_over_budget_growth() {
        let ledger = Arc::new(DecodedMemoryLedger::new(128));
        let mut scratch = ResampleScratch::default();
        scratch.ensure(8, &ledger).unwrap();
        assert_eq!(ledger.snapshot().reserved_bytes, 64);
        scratch.samples[0] = 0.25;
        scratch.ensure(4, &ledger).unwrap();
        assert_eq!(scratch.samples[0], 0.25);
        scratch.ensure(16, &ledger).unwrap();
        assert_eq!(ledger.snapshot().reserved_bytes, 128);
        assert_eq!(scratch.samples.len(), 16);
        assert!(scratch.ensure(17, &ledger).is_err());
        assert!(scratch.samples.is_empty());
        assert_eq!(ledger.snapshot().reserved_bytes, 0);
        assert_eq!(ledger.snapshot().peak_reserved_bytes, 128);
        scratch.ensure(8, &ledger).unwrap();
        drop(scratch);
        assert_eq!(ledger.snapshot().reserved_bytes, 0);
    }

    #[test]
    fn resampled_worker_holds_and_releases_exact_carry_reservation() {
        let _guard = session_test_guard();
        let geometry = PcmWindowGeometry::for_slot_count(1, 4).expect("geometry");
        let fixture = TempWav::pcm16(1, 44_100, &vec![1; geometry.slot_frames() * 3]);
        let baseline = process_decoded_memory_ledger().snapshot().reserved_by_owner
            [DecodedMemoryOwner::ResamplerCarry as usize];
        // Core 2.1's Rust backend uses caller-owned interleaved buffers, so
        // adapter PCM scratch is zero. Kernel/history setup memory is outside
        // this API's accounting; do not assume every backend duplicates PCM.
        let carry_bytes = StreamingResampler::working_buffer_bytes(1, 44_100, 48_000)
            .expect("backend adapter scratch bytes");
        let parts =
            PcmWindow::create(geometry, 3, 17, DecodedMemoryOwner::ActiveWindow).expect("window");
        let session =
            PersistentStreamingSession::start_local(fixture.open(10), parts, config(48_000))
                .expect("start resampled session");
        let mut reader =
            PcmWindowReader::from_window(session.rt.load_window_after_generation_change().unwrap());

        wait_until(Duration::from_secs(2), || {
            session.rt.producer().produced_end_frame >= 17 + geometry.slot_frames() as u64
        });
        assert_eq!(
            process_decoded_memory_ledger().snapshot().reserved_by_owner
                [DecodedMemoryOwner::ResamplerCarry as usize],
            baseline + carry_bytes
        );
        let generation = session.producer.generation();
        session.producer.request_source_seek(8_000);
        wait_until(Duration::from_secs(2), || {
            let identity = session.rt.identity();
            identity.epoch > 3
                && identity.active
                && session
                    .rt
                    .load_window_after_generation_change()
                    .unwrap()
                    .origin_frame()
                    == 8_000
        });
        assert_eq!(session.producer.generation(), generation);
        let slot = reader
            .try_claim_frame(session.rt.identity().epoch, 8_000)
            .expect("claim resampled source-seek target");
        assert!(!slot.samples().is_empty());
        slot.release();

        assert_eq!(
            process_decoded_memory_ledger().snapshot().reserved_by_owner
                [DecodedMemoryOwner::ResamplerCarry as usize],
            baseline + carry_bytes
        );

        let PersistentStreamingSession { producer, .. } = session;
        let reaper = ProducerReaper::new().expect("start reaper");
        let reaper_handle = reaper.handle().expect("reaper handle");
        assert!(producer.retire(&reaper_handle).is_ok(), "submit producer");
        wait_until(Duration::from_secs(2), || reaper_handle.reaped_count() == 1);
        assert_eq!(
            process_decoded_memory_ledger().snapshot().reserved_by_owner
                [DecodedMemoryOwner::ResamplerCarry as usize],
            baseline
        );
    }

    #[test]
    fn source_seek_commands_keep_the_same_persistent_worker() {
        let _guard = session_test_guard();
        let geometry = PcmWindowGeometry::for_slot_count(1, 4).expect("geometry");
        let samples = (0..geometry.slot_frames() * 3)
            .map(|frame| (frame % 30_000) as i16)
            .collect::<Vec<_>>();
        let fixture = TempWav::pcm16(1, 44_100, &samples);
        let parts =
            PcmWindow::create(geometry, 3, 17, DecodedMemoryOwner::ActiveWindow).expect("window");
        let session =
            PersistentStreamingSession::start_local(fixture.open(11), parts, config(44_100))
                .expect("start session");
        let mut reader =
            PcmWindowReader::from_window(session.rt.load_window_after_generation_change().unwrap());

        wait_until(Duration::from_secs(2), || {
            session.rt.producer().produced_end_frame >= 17 + geometry.slot_frames() as u64
        });
        let generation = session.producer.generation();
        let shared = crate::player::state::SharedState::new();
        shared
            .state
            .store(crate::player::state::PlayerState::Paused);
        let first_serial = session.producer.request_source_seek(4_000);
        let latest_serial = crate::player::audio_thread::sessions::request_persistent_source_seek(
            &session,
            8_000.0 / 44_100.0,
        );
        assert!(latest_serial > first_serial);
        assert_eq!(session.producer.generation(), generation);
        assert_eq!(
            shared.state.load(),
            crate::player::state::PlayerState::Paused
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while !{
            let identity = session.rt.identity();
            identity.epoch > 3
                && identity.active
                && session.rt.producer().produced_end_frame >= 8_000
        } {
            assert!(
                Instant::now() < deadline,
                "source seek timed out: identity={:?} producer={:?} window_epoch={} origin={}",
                session.rt.identity(),
                session.rt.producer(),
                session
                    .rt
                    .load_window_after_generation_change()
                    .unwrap()
                    .epoch(),
                session
                    .rt
                    .load_window_after_generation_change()
                    .unwrap()
                    .origin_frame(),
            );
            std::thread::yield_now();
        }
        assert_eq!(
            session
                .rt
                .load_window_after_generation_change()
                .unwrap()
                .origin_frame(),
            8_000
        );
        assert_eq!(session.producer.generation(), generation);
        assert_eq!(session.producer.applied_source_seek_serial(), latest_serial);
        let telemetry = session.rt.seek_telemetry();
        assert_eq!(telemetry.source_seek_requests, 1);
        assert!(telemetry.source_seek_applied >= 1);
        let epoch = session.rt.identity().epoch;
        let slot = reader
            .try_claim_frame(epoch, 8_000)
            .expect("claim exact source-seek target");
        let expected = f64::from(samples[8_000]) / 32_768.0;
        assert!((slot.samples()[0] - expected).abs() < 1.0e-9);
        slot.release();

        let near_eof_target = samples.len() as u64 - 10;
        let previous_epoch = epoch;
        let near_eof_serial = session.producer.request_source_seek(near_eof_target);
        wait_until(Duration::from_secs(2), || {
            let identity = session.rt.identity();
            session.producer.applied_source_seek_serial() >= near_eof_serial
                && identity.epoch > previous_epoch
                && identity.active
                && session.rt.producer().decode_state == StreamingDecodeState::EndOfStream
        });
        assert_eq!(
            session
                .rt
                .load_window_after_generation_change()
                .unwrap()
                .origin_frame(),
            near_eof_target
        );
        assert_eq!(
            session.rt.producer().produced_end_frame,
            samples.len() as u64
        );
        let near_eof_epoch = session.rt.identity().epoch;
        let near_eof_slot = reader
            .try_claim_frame(near_eof_epoch, near_eof_target)
            .expect("claim near-EOF target");
        let expected_near_eof = f64::from(samples[near_eof_target as usize]) / 32_768.0;
        assert!((near_eof_slot.samples()[0] - expected_near_eof).abs() < 1.0e-9);
        assert_eq!(near_eof_slot.valid_frames(), 10);
        near_eof_slot.release();

        let PersistentStreamingSession { producer, .. } = session;
        let reaper = ProducerReaper::new().expect("start reaper");
        let reaper_handle = reaper.handle().expect("reaper handle");
        assert!(producer.retire(&reaper_handle).is_ok(), "submit producer");
        wait_until(Duration::from_secs(2), || reaper_handle.reaped_count() == 1);
        assert_eq!(reaper_handle.submitted_count(), 1);
    }

    #[test]
    fn backward_request_protects_reclaim_floor_until_applied() {
        let _guard = session_test_guard();
        let geometry = PcmWindowGeometry::for_slot_count(1, 4).expect("geometry");
        let parts = PcmWindow::create(geometry, 3, 1_000, DecodedMemoryOwner::ActiveWindow)
            .expect("window");
        let mut publisher = WindowSlotPublisher::new(parts.writer, 3, 1_000);
        let rt = StreamingRtView::new();
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 1_000,
            produced_end_frame: 1_000 + geometry.slot_frames() as u64 * 12,
            decode_state: StreamingDecodeState::Ready,
        });
        rt.publish_render_cursor(1_000 + geometry.slot_frames() as u64 * 10);

        update_reclaim_boundary(&mut publisher, &rt, 1_000);
        assert_eq!(
            rt.producer().retained_start_frame,
            1_000 + geometry.slot_frames() as u64 * 8
        );

        let target = 1_000 + geometry.slot_frames() as u64 * 6;
        let serial = rt.request_seek(
            target,
            9,
            3,
            super::super::rt_view::WindowSeekKind::Backward,
        );
        update_reclaim_boundary(&mut publisher, &rt, 1_000);
        assert_eq!(rt.producer().retained_start_frame, target);
        for _ in 0..8 {
            rt.publish_render_cursor(1_000 + geometry.slot_frames() as u64 * 11);
            update_reclaim_boundary(&mut publisher, &rt, 1_000);
            assert_eq!(rt.producer().retained_start_frame, target);
        }

        rt.publish_applied_seek(super::super::rt_view::AppliedWindowSeek {
            serial,
            result: super::super::rt_view::WindowSeekResult::Applied,
            audible_frame: target,
            observed_generation: 9,
            observed_epoch: 3,
        });
        update_reclaim_boundary(&mut publisher, &rt, 1_000);
        assert_eq!(
            rt.producer().retained_start_frame,
            1_000 + geometry.slot_frames() as u64 * 9
        );
    }

    #[test]
    fn streaming_install_applies_cached_loudness_instead_of_flat_gain() {
        use crate::config::{EngineSettings, NormalizationMode};
        use crate::player::{AudioPlayer, state::AudioCommand, state::CachedLoudness};
        use std::sync::atomic::Ordering;

        let _guard = session_test_guard();
        let fixture = TempWav::pcm16(1, 16_000, &vec![0; 16_000]);
        let parts = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(1, 4).expect("geometry"),
            3,
            5,
            DecodedMemoryOwner::ActiveWindow,
        )
        .expect("window");
        let session =
            PersistentStreamingSession::start_local(fixture.open(1), parts, config(16_000))
                .expect("session");

        let settings = EngineSettings {
            loudness: crate::config::LoudnessConfig {
                mode: NormalizationMode::Track,
                target_lufs: -12.0,
                ..Default::default()
            },
            ..EngineSettings::default()
        };
        let target_lufs = settings.loudness.target_lufs;
        let player = AudioPlayer::new(settings).expect("player");
        let shared = player.shared_state();
        shared.loading.load_generation.store(1, Ordering::Release);

        // A windowed session never holds the whole track, so this table entry is
        // the only thing that can produce a gain. Before the fix it was dropped
        // during install and playback silently ran at 0 dB.
        let cached = CachedLoudness {
            integrated_lufs: -22.0,
            true_peak_dbtp: -1.0,
            loudness_range: None,
        };
        let expected_gain = cached.gain_for_target(target_lufs).expect("gain");
        assert!(expected_gain.abs() > 1.0, "fixture must not be a 0 dB gain");

        player
            .cmd_tx
            .send(AudioCommand::InstallWindowedSession {
                generation: 1,
                settings_revision: 0,
                autoplay: false,
                start_position: 0.0,
                cached_loudness: Some(cached.clone()),
                session: Box::new(session),
            })
            .expect("install");
        wait_until(Duration::from_secs(2), || {
            shared
                .streaming
                .windowed_streaming_enabled
                .load(Ordering::Acquire)
        });

        assert!(
            (player.get_loudness_info().target_gain_db - expected_gain).abs() < 1.0e-9,
            "streaming install must apply the cached gain"
        );
        // Published as well as applied: a later target-LUFS edit re-reads this
        // slot, and an empty slot would flat-gain the same track mid-session.
        assert!(shared.track_identity().cached_loudness.is_some());
    }

    #[test]
    fn streaming_session_measures_live_ebu_r128_and_applies_target_gain_without_cache() {
        use crate::config::{EngineSettings, NormalizationMode};
        use crate::player::{AudioPlayer, state::AudioCommand};
        use std::sync::atomic::Ordering;

        let _guard = session_test_guard();
        // 1.0s stereo 44.1 kHz sine wave at ~-18 dBFS so integrated loudness is
        // well below -14 LUFS and requires positive normalization gain.
        let sample_rate = 44_100u32;
        let frames = sample_rate as usize;
        let amplitude = 0.125_f64 * f64::from(i16::MAX);
        let mut pcm = Vec::with_capacity(frames * 2);
        for frame in 0..frames {
            let phase =
                2.0 * std::f64::consts::PI * 1000.0 * (frame as f64) / f64::from(sample_rate);
            let sample = (phase.sin() * amplitude) as i16;
            pcm.push(sample);
            pcm.push(sample);
        }
        let fixture = TempWav::pcm16(2, sample_rate, &pcm);
        let parts = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(2, 16).expect("geometry"),
            3,
            0,
            DecodedMemoryOwner::ActiveWindow,
        )
        .expect("window");
        let session = PersistentStreamingSession::start_local(
            fixture.open(1),
            parts,
            LocalSessionConfig {
                origin_frame: 0,
                ..config(sample_rate)
            },
        )
        .expect("session");
        let rt = Arc::clone(&session.rt);

        let settings = EngineSettings {
            loudness: crate::config::LoudnessConfig {
                enabled: true,
                mode: NormalizationMode::Track,
                target_lufs: -14.0,
                ..Default::default()
            },
            ..EngineSettings::default()
        };
        let mut player = AudioPlayer::new(settings).expect("player");
        let shared = player.shared_state();
        shared.loading.load_generation.store(1, Ordering::Release);

        player
            .cmd_tx
            .send(AudioCommand::InstallWindowedSession {
                generation: 1,
                settings_revision: 0,
                autoplay: false,
                start_position: 0.0,
                cached_loudness: None,
                session: Box::new(session),
            })
            .expect("install");

        wait_until(Duration::from_secs(3), || {
            rt.measured_loudness().is_some_and(|m| m.finalized)
                && player.get_loudness_info().target_gain_db.abs() > 0.5
        });

        let measured = rt.measured_loudness().expect("measured loudness");
        let integrated = measured.integrated_lufs.expect("integrated LUFS");
        assert!(
            (-26.0..=-12.0).contains(&integrated),
            "unexpected measured integrated loudness: {integrated} LUFS"
        );
        let info = player.get_loudness_info();
        assert!(
            (info.integrated_lufs - integrated).abs() < 1.0e-6,
            "get_loudness_info should expose live measured LUFS"
        );
        let expected_gain = (-14.0 - integrated).clamp(-20.0, 20.0);
        assert!(
            (info.target_gain_db - expected_gain).abs() < 1.0e-6,
            "expected gain {expected_gain}, got {}",
            info.target_gain_db
        );

        // Changing target LUFS should recompute target_gain_db from live measurement.
        player.set_target_lufs(-20.0);
        let expected_updated = (-20.0 - integrated).clamp(-20.0, 20.0);
        wait_until(Duration::from_secs(2), || {
            (player.get_loudness_info().target_gain_db - expected_updated).abs() < 1.0e-6
        });
    }

    #[test]
    fn streaming_install_cannot_publish_into_a_newer_load() {
        use crate::player::{AudioPlayer, state::AudioCommand, state::PublishPoint};
        use std::sync::atomic::Ordering;

        let _guard = session_test_guard();
        let fixture = TempWav::pcm16(1, 16_000, &vec![0; 16_000]);
        let parts = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(1, 4).expect("geometry"),
            3,
            17,
            DecodedMemoryOwner::ActiveWindow,
        )
        .expect("window");
        let mut session =
            PersistentStreamingSession::start_local(fixture.open(1), parts, config(16_000))
                .expect("session");
        session.metadata.title = Some("Superseded".into());
        let mut player =
            AudioPlayer::new(crate::config::EngineSettings::default()).expect("player");
        let shared = player.shared_state();
        shared.loading.load_generation.store(1, Ordering::Release);

        let gate = CommitGate::default();
        let install_gate = gate.clone();
        shared.set_before_publish(PublishPoint::StreamingInstall, move || {
            install_gate.hold(LOAD_COMMIT_HOLD)
        });
        player
            .cmd_tx
            .send(AudioCommand::InstallWindowedSession {
                generation: 1,
                settings_revision: 0,
                autoplay: false,
                start_position: 0.0,
                cached_loudness: None,
                session: Box::new(session),
            })
            .expect("install");
        wait_until(Duration::from_secs(2), || gate.is_reached());

        // The install has passed its generation check. The control thread now
        // starts a newer load, which resets the track publication.
        player
            .load(&missing_track_path())
            .expect("newer load admission");
        gate.release();

        // Joining after Shutdown drains the held install and the StopForLoad
        // queued behind it without an output device.
        player
            .cmd_tx
            .send(AudioCommand::Shutdown)
            .expect("shutdown");
        player
            .audio_thread
            .take()
            .expect("audio thread")
            .join()
            .expect("join");
        assert_eq!(
            shared.track_identity().metadata.title,
            None,
            "the superseded install published its metadata into the newer load"
        );
        assert_eq!(shared.total_frames.load(Ordering::Acquire), 0);
        assert!(!shared.streaming.streaming_active.load(Ordering::Acquire));
    }

    #[test]
    fn failed_load_cannot_publish_its_error_into_a_newer_load() {
        use crate::player::{AudioPlayer, state::PublishPoint, workers::Kind};
        use std::sync::atomic::Ordering;

        let _guard = session_test_guard();
        let newer = TempWav::pcm16(1, 16_000, &vec![0; 16_000]);
        let mut player =
            AudioPlayer::new(crate::config::EngineSettings::default()).expect("player");
        let shared = player.shared_state();
        let gate = CommitGate::default();
        let worker_gate = gate.clone();
        shared.set_before_publish(PublishPoint::LoadWorkerError, move || {
            worker_gate.hold(LOAD_COMMIT_HOLD)
        });

        player
            .load(&missing_track_path())
            .expect("first load admission");
        // A worker with no publication of its own exits without reaching the gate.
        wait_until(Duration::from_secs(5), || {
            gate.is_reached() || player.workers.running(Kind::Decode) == 0
        });

        // The failed worker is past its cancellation and generation checks.
        // The control thread now starts a newer load that succeeds.
        player
            .load(&newer.path.to_string_lossy())
            .expect("newer load admission");
        gate.release();
        wait_until(Duration::from_secs(5), || {
            player.workers.running(Kind::Decode) == 0
                && !shared.loading.is_loading.load(Ordering::Acquire)
        });

        assert_eq!(
            shared.loading.load_error.read().clone(),
            None,
            "the superseded load's failure was published into the newer load"
        );
    }

    #[test]
    fn superseded_source_seek_is_never_activated() {
        const LATEST_FRAME: u64 = 8_000;

        let _guard = session_test_guard();
        let geometry = PcmWindowGeometry::for_slot_count(1, 4).expect("geometry");
        let fixture = TempWav::pcm16(1, 44_100, &vec![1; geometry.slot_frames() * 3]);
        let parts =
            PcmWindow::create(geometry, 3, 17, DecodedMemoryOwner::ActiveWindow).expect("window");
        let session =
            PersistentStreamingSession::start_local(fixture.open(15), parts, config(44_100))
                .expect("start session");
        wait_until(Duration::from_secs(2), || {
            session.rt.producer().produced_end_frame >= 17 + geometry.slot_frames() as u64
        });

        let gate = CommitGate::default();
        let worker_gate = gate.clone();
        let mut raced = false;
        session.producer.set_before_source_seek_activation(move || {
            // Only the first activation is raced; the latest one must go through.
            if !std::mem::replace(&mut raced, true) {
                worker_gate.hold(Duration::from_secs(10));
            }
        });

        crate::player::audio_thread::sessions::request_persistent_source_seek(
            &session,
            4_000.0 / 44_100.0,
        );
        wait_until(Duration::from_secs(2), || gate.is_reached());
        // The worker found no newer command and no cancellation and is about to
        // activate the first target. The audio thread issues a newer seek now.
        let latest_serial = crate::player::audio_thread::sessions::request_persistent_source_seek(
            &session,
            LATEST_FRAME as f64 / 44_100.0,
        );
        gate.release();
        wait_until(Duration::from_secs(2), || {
            session.producer.applied_source_seek_serial() == latest_serial
                && session.rt.identity().active
                && session
                    .rt
                    .load_window_after_generation_change()
                    .unwrap()
                    .origin_frame()
                    == LATEST_FRAME
        });

        assert_eq!(
            session
                .rt
                .seek_request()
                .map(|request| request.target_frame),
            Some(LATEST_FRAME)
        );
        // Every activation publishes exactly one callback seek request.
        assert_eq!(
            session.rt.seek_telemetry().requests,
            1,
            "the worker activated the superseded source seek"
        );
    }

    #[test]
    fn audio_thread_routes_only_resident_targets_to_window_mailbox() {
        let _guard = session_test_guard();
        let fixture = TempWav::pcm16(1, 44_100, &[0, 0, 0, 0]);
        let parts = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(1, 1).expect("geometry"),
            3,
            0,
            DecodedMemoryOwner::ActiveWindow,
        )
        .expect("window");
        let session =
            PersistentStreamingSession::start_local(fixture.open(14), parts, config(44_100))
                .expect("start session");
        wait_until(Duration::from_secs(2), || {
            session.rt.producer().decode_state == StreamingDecodeState::EndOfStream
        });
        session.rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 1_000,
            produced_end_frame: 5_000,
            decode_state: StreamingDecodeState::Ready,
        });
        let shared = crate::player::state::SharedState::new();
        shared
            .playback_clock
            .callback
            .position_frames
            .store(3_000, std::sync::atomic::Ordering::Release);

        assert!(
            crate::player::audio_thread::sessions::request_resident_window_seek(
                &shared,
                &session,
                4_000.0 / 44_100.0,
            )
            .is_some()
        );
        assert_eq!(
            session.rt.seek_request().expect("forward request").kind,
            super::super::rt_view::WindowSeekKind::Forward
        );
        assert_eq!(session.rt.seek_telemetry().source_seek_requests, 0);
        assert_eq!(session.rt.seek_telemetry().source_seek_applied, 0);
        assert!(
            crate::player::audio_thread::sessions::request_resident_window_seek(
                &shared,
                &session,
                2_000.0 / 44_100.0,
            )
            .is_some()
        );
        assert_eq!(
            session.rt.seek_request().expect("backward request").kind,
            super::super::rt_view::WindowSeekKind::Backward
        );
        assert!(
            crate::player::audio_thread::sessions::request_resident_window_seek(
                &shared,
                &session,
                999.0 / 44_100.0,
            )
            .is_none()
        );
        assert!(
            crate::player::audio_thread::sessions::request_resident_window_seek(
                &shared,
                &session,
                5_000.0 / 44_100.0,
            )
            .is_none()
        );
    }

    #[test]
    fn channel_mismatch_fails_before_worker_spawn() {
        let _guard = session_test_guard();
        let fixture = TempWav::pcm16(2, 44_100, &[0, 0, 0, 0]);
        let parts = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(1, 1).expect("geometry"),
            3,
            17,
            DecodedMemoryOwner::ActiveWindow,
        )
        .expect("window");
        let error = PersistentStreamingSession::start_local(fixture.open(9), parts, config(44_100))
            .expect_err("reject mismatched channels");
        assert!(matches!(
            error,
            StreamingSessionError::ChannelMismatch {
                source_channels: 2,
                window_channels: 1
            }
        ));
    }
}
