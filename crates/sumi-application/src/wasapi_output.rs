//! Exclusive WASAPI player: command ownership, worker lifetime and transport.
//! Device negotiation and sample conversion are independent owners below it.
mod conversion;
mod device;
mod encoding;

use crate::{
    config::{PhaseResponse, ResampleQuality},
    player::OutputInfo,
    processor::AtomicNoiseShaperParams,
};
use crossbeam::channel::{Receiver, Sender, TryRecvError, bounded};
use parking_lot::RwLock;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
};
use wasapi::initialize_mta;

/// State of WASAPI playback
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WasapiState {
    Stopped,
    Playing,
    Paused,
}

pub enum DspCallbackEvent<'a> {
    Render(&'a mut [f32], usize),
    // Finalize applies transport before quantization and returns this buffer's
    // exact silent sample range; Commit remains a separate submission receipt.
    Finalize(&'a mut [f32], usize, u32, &'a mut std::ops::Range<usize>),
    Commit,
}

pub type DspCallback = Box<dyn for<'a> FnMut(DspCallbackEvent<'a>) -> bool + Send>;

/// Commands for the WASAPI playback thread
enum WasapiCommand {
    Play(Sender<Result<(), String>>),
    Pause,
    Stop,
    Shutdown,
    // The callback owns the seek cursor; this command resets queued output.
    Seek(u64),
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

fn complete_startup_handshake<T>(
    shared_state: &WasapiSharedState,
    startup_reply: Sender<Result<(), String>>,
    start_through_first_event: impl FnOnce() -> Result<(T, OutputInfo), String>,
) -> Result<T, String> {
    let (session, output) = match start_through_first_event() {
        Ok(started) => started,
        Err(error) => {
            let _ = startup_reply.send(Err(error.clone()));
            return Err(error);
        }
    };
    shared_state
        .output_sample_rate
        .store(output.sample_rate as u64, Ordering::Release);
    *shared_state.started_output.write() = Some(output);
    shared_state.is_active.store(true, Ordering::Release);
    *shared_state.state.write() = WasapiState::Playing;
    if startup_reply.send(Ok(())).is_err() {
        return Err("WASAPI startup caller disconnected before readiness".into());
    }
    Ok(session)
}

impl Default for WasapiSharedState {
    fn default() -> Self {
        Self::new()
    }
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
        let (startup_tx, startup_rx) = bounded(1);
        self.cmd_tx
            .send(WasapiCommand::Play(startup_tx))
            .map_err(|error| format!("Failed to send play command: {error}"))?;
        startup_rx
            .recv()
            .map_err(|error| format!("WASAPI startup handshake closed: {error}"))?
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
        if let Err(error) = self.cmd_tx.send(WasapiCommand::Shutdown) {
            log::debug!("WASAPI playback thread has already closed its command channel: {error}");
        }
        if let Some(handle) = self.thread_handle.take()
            && handle.join().is_err()
        {
            log::error!("WASAPI playback thread panicked during shutdown");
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
            Ok(WasapiCommand::Play(startup_reply)) => {
                log::info!("WASAPI: Received Play command");

                // Get audio parameters
                let sample_rate = shared_state.sample_rate.load(Ordering::Relaxed) as usize;
                let channels = shared_state.channels.load(Ordering::Relaxed) as usize;

                if channels == 0 {
                    let _ = startup_reply.send(Err("Invalid WASAPI channel count".into()));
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
                    startup_reply,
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
    let ended = dsp_callback(DspCallbackEvent::Render(&mut [], channels));
    if !ended {
        control(SeekStreamAction::Prime)?;
        if !paused {
            control(SeekStreamAction::Start)?;
        }
    }
    Ok(ended)
}

/// Start exclusive mode playback
struct ExclusiveOutputSettings {
    sample_rate: usize,
    channels: usize,
    device_id: Option<usize>,
    resample_quality: ResampleQuality,
    phase_response: PhaseResponse,
}

struct ExclusivePlaybackSession {
    device: device::DeviceSession,
    converter: conversion::OutputConverter,
    shutdown: bool,
    paused: bool,
}

impl ExclusivePlaybackSession {
    fn open(
        settings: ExclusiveOutputSettings,
        noise_shaper_params: Arc<AtomicNoiseShaperParams>,
    ) -> Result<(Self, OutputInfo), String> {
        let (device, output, format) = device::DeviceSession::open(
            settings.device_id,
            settings.sample_rate,
            settings.channels,
        )?;
        let converter = conversion::OutputConverter::new(
            settings.sample_rate,
            format,
            device.buffer_frames(),
            settings.resample_quality,
            settings.phase_response,
            noise_shaper_params,
        )?;
        Ok((
            Self {
                device,
                converter,
                shutdown: false,
                paused: false,
            },
            output,
        ))
    }

    fn prime_and_wait_for_first_event(&mut self) -> Result<(), String> {
        // Conversion storage is prepared before the endpoint starts. A play
        // receipt requires its first event, not only a successful Start call.
        self.device.prime_and_start(self.converter.silence())?;
        self.device.wait_for_event(1000)
    }
    fn run(
        &mut self,
        shared_state: &WasapiSharedState,
        cmd_rx: &Receiver<WasapiCommand>,
        dsp_callback: &mut DspCallback,
    ) -> Result<bool, String> {
        loop {
            let command = if self.paused {
                Some(
                    cmd_rx
                        .recv()
                        .map_err(|error| format!("WASAPI command channel: {error}"))?,
                )
            } else {
                match cmd_rx.try_recv() {
                    Ok(command) => Some(command),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        return Err("WASAPI command channel disconnected".into());
                    }
                }
            };
            if let Some(command) = command {
                if self.handle_command(command, shared_state, dsp_callback)? {
                    break;
                }
                continue;
            }
            if self.render_next_buffer(dsp_callback)? {
                break;
            }
        }
        Ok(self.shutdown)
    }

    fn handle_command(
        &mut self,
        command: WasapiCommand,
        shared_state: &WasapiSharedState,
        dsp_callback: &mut DspCallback,
    ) -> Result<bool, String> {
        match command {
            WasapiCommand::Pause => {
                if !self.paused {
                    self.device.stop()?;
                    self.converter.reset()?;
                    *shared_state.state.write() = WasapiState::Paused;
                    self.paused = true;
                    log::info!("WASAPI: Paused");
                }
                Ok(false)
            }
            WasapiCommand::Play(startup_reply) => {
                if self.paused {
                    if let Err(error) = self.device.start() {
                        let _ = startup_reply.send(Err(error.clone()));
                        return Err(error);
                    }
                    *shared_state.state.write() = WasapiState::Playing;
                    self.paused = false;
                    log::info!("WASAPI: Resumed");
                }
                let _ = startup_reply.send(Ok(()));
                Ok(false)
            }
            WasapiCommand::Seek(_) => {
                if self.seek(dsp_callback)? {
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            WasapiCommand::Stop => self.stop(false),
            WasapiCommand::Shutdown => self.stop(true),
        }
    }

    fn seek(&mut self, dsp_callback: &mut DspCallback) -> Result<bool, String> {
        self.converter.reset()?;
        let paused = self.paused;
        let channels = self.converter.channels();
        apply_output_seek(
            paused,
            |action| self.apply_seek_action(action),
            dsp_callback,
            channels,
        )
    }

    fn apply_seek_action(&mut self, action: SeekStreamAction) -> Result<(), String> {
        match action {
            SeekStreamAction::Stop => self.device.stop(),
            SeekStreamAction::Reopen => self.device.reopen(),
            SeekStreamAction::Prime => self
                .device
                .write(self.device.buffer_frames(), self.converter.silence()),
            SeekStreamAction::Start => self.device.start(),
        }
    }

    fn stop(&mut self, shutdown: bool) -> Result<bool, String> {
        self.shutdown = shutdown;
        log::info!("WASAPI: Stopping playback");
        self.device.stop()?;
        Ok(true)
    }

    fn render_next_buffer(&mut self, dsp_callback: &mut DspCallback) -> Result<bool, String> {
        let frames = self.device.available_frames()?;
        if frames == 0 {
            if self.device.wait_for_event(1000).is_err() {
                log::warn!("WASAPI: Event wait timeout");
            }
            return Ok(false);
        }
        let ended = submit_output_block(
            self.converter.render(frames, dsp_callback),
            |bytes| self.device.write(frames, bytes),
            dsp_callback,
        )?;
        if ended {
            log::info!("WASAPI: Playback complete (EOF)");
            self.device.stop()?;
            return Ok(true);
        }
        if self.device.wait_for_event(1000).is_err() {
            log::warn!("WASAPI: Event wait timeout after write");
        }
        Ok(false)
    }
}

fn submit_output_block(
    block: conversion::OutputBlock<'_>,
    write: impl FnOnce(&[u8]) -> Result<(), String>,
    callback: &mut DspCallback,
) -> Result<bool, String> {
    match block {
        conversion::OutputBlock::Finished => Ok(true),
        conversion::OutputBlock::Audio(bytes) => {
            write(bytes)?;
            callback(DspCallbackEvent::Commit);
            Ok(false)
        }
    }
}

fn start_exclusive_playback(
    shared_state: &Arc<WasapiSharedState>,
    cmd_rx: &Receiver<WasapiCommand>,
    settings: ExclusiveOutputSettings,
    noise_shaper_params: Arc<AtomicNoiseShaperParams>,
    dsp_callback: &mut DspCallback,
    startup_reply: Sender<Result<(), String>>,
) -> Result<bool, String> {
    let mut session = complete_startup_handshake(shared_state, startup_reply, || {
        let (mut session, output) = ExclusivePlaybackSession::open(settings, noise_shaper_params)?;
        session.prime_and_wait_for_first_event()?;
        Ok((session, output))
    })?;
    log::info!("WASAPI: Exclusive stream started!");
    session.run(shared_state.as_ref(), cmd_rx, dsp_callback)
}

#[cfg(test)]
mod tests;
