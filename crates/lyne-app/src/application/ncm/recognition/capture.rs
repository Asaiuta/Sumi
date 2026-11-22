use super::{CaptureSource, CAPTURE_SECONDS, MAX_CAPTURE_SAMPLES, MIN_RECOGNITION_SAMPLES};
use crate::application::{jobs::Cancellation, AppError};
use std::{
    ptr, slice,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc,
    },
    time::Instant,
};

#[cfg(windows)]
pub(super) fn capture_pcm(
    source: CaptureSource,
    canceled: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
    shutdown: Cancellation,
) -> Result<Vec<i16>, AppError> {
    use windows::{
        core::PCWSTR,
        Win32::{
            Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
            Media::Audio::{
                eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient,
                IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
                AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
                AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
            },
            System::{
                Com::{
                    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL,
                    COINIT_MULTITHREADED,
                },
                Threading::{CreateEventW, WaitForSingleObject},
            },
        },
    };

    struct ComApartment;
    impl Drop for ComApartment {
        fn drop(&mut self) {
            // SAFETY: This owner is dropped on the same thread that initialized COM.
            unsafe { CoUninitialize() };
        }
    }

    struct EventHandle(HANDLE);
    impl Drop for EventHandle {
        fn drop(&mut self) {
            // SAFETY: The event handle was created by this capture thread.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    struct ActiveStream(IAudioClient);
    impl Drop for ActiveStream {
        fn drop(&mut self) {
            // SAFETY: This client was started by this capture worker and remains alive here.
            let _ = unsafe { self.0.Stop() };
        }
    }

    // SAFETY: COM initialization is thread-local and is balanced by ComApartment.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|error| {
            AppError::Failed(format!("Could not initialize audio capture: {error}"))
        })?;
    let _apartment = ComApartment;
    let flow = match source {
        CaptureSource::System => eRender,
        CaptureSource::Microphone => eCapture,
    };
    // SAFETY: The enumerator CLSID and requested interface are Windows-defined.
    let device = unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .and_then(|enumerator| enumerator.GetDefaultAudioEndpoint(flow, eConsole))
    }
    .map_err(|error| AppError::Failed(format!("No capture device is available: {error}")))?;
    // SAFETY: The default endpoint owns the activated shared-mode audio client.
    let audio_client = unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None) }
        .map_err(|error| AppError::Failed(error.to_string()))?;
    let mut minimum_period = 0;
    // SAFETY: `minimum_period` is writable for the duration of the COM call.
    unsafe { audio_client.GetDevicePeriod(None, Some(&mut minimum_period)) }
        .map_err(|error| AppError::Failed(error.to_string()))?;

    let format = WAVEFORMATEX {
        wFormatTag: 1,
        nChannels: 1,
        nSamplesPerSec: 16_000,
        nAvgBytesPerSec: 32_000,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
        | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
    if source == CaptureSource::System {
        flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
    }
    // SAFETY: The format is a valid PCM WAVEFORMATEX and shared-mode duration is positive.
    unsafe {
        audio_client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            minimum_period.max(1),
            0,
            &format,
            None,
        )
    }
    .map_err(|error| AppError::Failed(format!("Shared-mode capture failed: {error}")))?;

    let event = EventHandle(
        // SAFETY: Creating an unnamed event with default security is valid here.
        unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map_err(|error| AppError::Failed(error.to_string()))?,
    );
    // SAFETY: The live event handle belongs to this audio client.
    unsafe { audio_client.SetEventHandle(event.0) }
        .map_err(|error| AppError::Failed(error.to_string()))?;
    // SAFETY: IAudioClient exposes IAudioCaptureClient after successful initialization.
    let capture: IAudioCaptureClient = unsafe { audio_client.GetService() }
        .map_err(|error| AppError::Failed(error.to_string()))?;
    // SAFETY: The event handle is installed and the client is initialized.
    unsafe { audio_client.Start() }.map_err(|error| AppError::Failed(error.to_string()))?;
    let _stream = ActiveStream(audio_client);

    let started = Instant::now();
    let mut samples = Vec::with_capacity(MAX_CAPTURE_SAMPLES);
    while samples.len() < MAX_CAPTURE_SAMPLES && started.elapsed() < CAPTURE_SECONDS {
        if canceled.load(Ordering::Acquire) || shutdown.is_cancelled() {
            return Err(AppError::Cancelled);
        }
        // SAFETY: The owned event handle remains live for the bounded wait.
        match unsafe { WaitForSingleObject(event.0, 100) } {
            WAIT_OBJECT_0 => {}
            WAIT_TIMEOUT => continue,
            result => {
                return Err(AppError::Failed(format!(
                    "Audio capture event failed with status {}",
                    result.0
                )));
            }
        }

        // SAFETY: The capture client is active and owned by this worker.
        while unsafe { capture.GetNextPacketSize() }
            .map_err(|error| AppError::Failed(error.to_string()))?
            > 0
        {
            if canceled.load(Ordering::Acquire) || shutdown.is_cancelled() {
                return Err(AppError::Cancelled);
            }
            let mut data = ptr::null_mut();
            let mut frames = 0;
            let mut flags = 0;
            // SAFETY: Each output pointer is writable and remains valid for the call.
            unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }
                .map_err(|error| AppError::Failed(error.to_string()))?;
            let accepted_frames = (frames as usize).min(MAX_CAPTURE_SAMPLES - samples.len());
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            let packet_result = if silent {
                samples.resize(samples.len() + accepted_frames, 0);
                level.store(0.0_f32.to_bits(), Ordering::Release);
                Ok(())
            } else if data.is_null() {
                Err(AppError::Failed(
                    "Audio device returned a null non-silent packet".into(),
                ))
            } else {
                // SAFETY: GetBuffer returned this packet, the silent flag is clear, and
                // the requested mono PCM format has two bytes per frame. The slice is
                // consumed before ReleaseBuffer invalidates the device-owned memory.
                let bytes = unsafe { slice::from_raw_parts(data, accepted_frames * 2) };
                let mut energy = 0.0_f64;
                for pair in bytes.as_chunks::<2>().0 {
                    let sample = i16::from_le_bytes(*pair);
                    energy += f64::from(sample) * f64::from(sample);
                    samples.push(sample);
                }
                let rms = if accepted_frames == 0 {
                    0.0
                } else {
                    (energy / accepted_frames as f64).sqrt() as f32 / i16::MAX as f32
                };
                level.store(rms.clamp(0.0, 1.0).to_bits(), Ordering::Release);
                Ok(())
            };
            // SAFETY: Release exactly the number of frames returned by GetBuffer.
            let release_result = unsafe { capture.ReleaseBuffer(frames) };
            packet_result?;
            release_result.map_err(|error| AppError::Failed(error.to_string()))?;
        }
    }

    if samples.len() < MIN_RECOGNITION_SAMPLES {
        return Err(AppError::Failed("No audio was captured".into()));
    }
    Ok(samples)
}

#[cfg(not(windows))]
pub(super) fn capture_pcm(
    _source: CaptureSource,
    _canceled: Arc<AtomicBool>,
    _level: Arc<AtomicU32>,
    _shutdown: Cancellation,
) -> Result<Vec<i16>, AppError> {
    Err(AppError::Failed(
        "Audio recognition capture is currently supported on Windows".into(),
    ))
}
