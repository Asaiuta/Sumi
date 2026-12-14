//! Capture, fingerprinting and public recognition have an account-independent lifetime.
mod capture;
mod shazam;
mod signature;

use super::{
    AppError, AppServices,
    jobs::{Cancellation, Ticket},
};
use serde::Serialize;
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_CAPTURE_SAMPLES: usize = 16_000 * 8;
const MIN_RECOGNITION_SAMPLES: usize = 16_000 * 3;
const CAPTURE_SECONDS: Duration = Duration::from_secs(8);
const RECOGNITION_TIMEOUT: Duration = Duration::from_secs(12);
/// A capture worker, request supervisor and fingerprint worker fit without
/// consuming provider or playback admission capacity.
pub(crate) const JOB_CAPACITY: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureSource {
    System,
    Microphone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RecognitionPhase {
    Capturing,
    Fingerprinting,
    Matching,
}

#[derive(Clone)]
pub struct CaptureControl {
    canceled: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
    phase: Arc<AtomicU8>,
    request_cancel: Cancellation,
}

impl CaptureControl {
    fn new() -> Self {
        Self {
            canceled: Arc::new(AtomicBool::new(false)),
            level: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            phase: Arc::new(AtomicU8::new(RecognitionPhase::Capturing as u8)),
            request_cancel: Cancellation::default(),
        }
    }

    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::Release);
        self.request_cancel.cancel();
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Acquire))
    }

    pub fn phase(&self) -> RecognitionPhase {
        match self.phase.load(Ordering::Acquire) {
            1 => RecognitionPhase::Fingerprinting,
            2 => RecognitionPhase::Matching,
            _ => RecognitionPhase::Capturing,
        }
    }

    fn set_phase(&self, phase: RecognitionPhase) {
        self.phase.store(phase as u8, Ordering::Release);
    }
}

pub struct CaptureSession {
    pub control: CaptureControl,
    pub ticket: Ticket<Vec<i16>>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecognitionResult {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub cover_url: Option<String>,
    pub song_id: Option<crate::TrackId>,
}

#[derive(Clone)]
pub struct RecognitionService(AppServices);

impl RecognitionService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn begin_capture(&self, source: CaptureSource) -> Result<CaptureSession, AppError> {
        let state = self.0.state()?;
        let control = CaptureControl::new();
        let worker = control.clone();
        let ticket = state.recognition_jobs.spawn_blocking(move |shutdown| {
            capture::capture_pcm(source, worker.canceled, worker.level, shutdown)
        })?;
        Ok(CaptureSession { control, ticket })
    }

    pub fn recognize(
        &self,
        samples: Vec<i16>,
        control: CaptureControl,
    ) -> Result<Ticket<Vec<RecognitionResult>>, AppError> {
        validate_samples(&samples)?;
        control.request_cancel.check()?;
        let state = self.0.state()?;
        let jobs = state.recognition_jobs.clone();
        let client = state.network.clients.load_full().provider.clone();
        let progress = control.clone();
        self.start(control, async move {
            let sample_count = samples.len();
            let fingerprint_control = progress.clone();
            let fingerprint = jobs.spawn_blocking(move |shutdown| {
                shutdown.check()?;
                fingerprint_control.set_phase(RecognitionPhase::Fingerprinting);
                let signature =
                    signature::generate_cancellable(&samples, &fingerprint_control.canceled)
                        .ok_or_else(|| {
                            if fingerprint_control.canceled.load(Ordering::Acquire) {
                                AppError::Cancelled
                            } else {
                                AppError::NotFound("No identifiable audio was captured".into())
                            }
                        })?;
                shutdown.check()?;
                Ok(signature)
            })?;
            let signature = fingerprint.result().await?;
            progress.set_phase(RecognitionPhase::Matching);
            shazam::identify(&client, &signature, sample_count).await
        })
    }

    fn start(
        &self,
        control: CaptureControl,
        recognition: impl Future<Output = Result<Option<shazam::Match>, AppError>> + Send + 'static,
    ) -> Result<Ticket<Vec<RecognitionResult>>, AppError> {
        let state = self.0.state()?;
        let closing = state.closing.clone();
        let services = self.0.clone();
        let deadline = Instant::now() + RECOGNITION_TIMEOUT;
        state.recognition_jobs.spawn_drain(async move {
            let operation = async {
                let matched = tokio::time::timeout_at(deadline.into(), recognition)
                    .await
                    .map_err(|_| AppError::Timeout("Song recognition timed out".into()))??;
                let Some(matched) = matched else {
                    return Ok(Vec::new());
                };
                let song_id = optional_ncm_mapping(&services, &matched, deadline).await;
                Ok(vec![RecognitionResult {
                    title: matched.title,
                    artist: matched.artist,
                    album: matched.album,
                    cover_url: matched.cover_url,
                    song_id,
                }])
            };
            let result = tokio::select! {
                biased;
                _ = closing.cancelled() => Err(AppError::Cancelled),
                _ = control.request_cancel.cancelled() => Err(AppError::Cancelled),
                result = operation => result,
            };
            if result.is_err() {
                // A blocking fingerprint worker stays joined by recognition_jobs;
                // stopping the waiter also asks that worker to stop cooperatively.
                control.cancel();
            }
            result
        })
    }
}

async fn optional_ncm_mapping(
    services: &AppServices,
    matched: &shazam::Match,
    deadline: Instant,
) -> Option<crate::TrackId> {
    struct CancelMappingOnDrop(Cancellation);
    impl Drop for CancelMappingOnDrop {
        fn drop(&mut self) {
            self.0.cancel();
        }
    }
    let mapping_cancel = CancelMappingOnDrop(Cancellation::default());
    let mapping = async {
        services
            .ncm()
            .map_recognized_track(
                matched.title.clone(),
                matched.artist.clone(),
                mapping_cancel.0.clone(),
            )?
            .result()
            .await
    };
    let result = tokio::time::timeout_at(deadline.into(), mapping)
        .await
        .unwrap_or_else(|_| {
            Err(AppError::Timeout(
                "Recognition track mapping timed out".into(),
            ))
        });
    match result {
        Ok(song_id) => song_id,
        Err(error) => {
            log::warn!("NCM mapping for recognized track failed: {error}");
            None
        }
    }
}

fn validate_samples(samples: &[i16]) -> Result<(), AppError> {
    if !(MIN_RECOGNITION_SAMPLES..=MAX_CAPTURE_SAMPLES).contains(&samples.len()) {
        return Err(AppError::InvalidInput(
            "Recognition input must contain between 3 and 8 seconds of 16 kHz mono PCM".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        CaptureControl, MAX_CAPTURE_SAMPLES, MIN_RECOGNITION_SAMPLES, RecognitionPhase,
        validate_samples,
    };
    use crate::application::{AppError, AppOptions, AppRuntime};

    #[test]
    fn account_change_and_unavailable_mapping_preserve_the_recognized_song() {
        let directory =
            std::env::temp_dir().join(format!("sumi-recognition-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let (entered, started) = std::sync::mpsc::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let ticket = services
            .recognition()
            .start(CaptureControl::new(), async move {
                entered.send(()).unwrap();
                wait.await.unwrap();
                Ok(Some(super::shazam::Match {
                    title: "Recognized song".into(),
                    artist: "Artist".into(),
                    album: None,
                    cover_url: None,
                }))
            })
            .unwrap();
        started
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        services
            .accounts()
            .save(crate::app_database::NcmAccountUpsert {
                user_id: 1,
                cookie: "local-fixture".into(),
                nickname: None,
                avatar_url: None,
                vip_type: None,
                level: None,
                signin_at_ms: None,
            })
            .unwrap()
            .blocking_result()
            .unwrap();
        // A provider that cannot admit work must not erase an independent match.
        // Closing this lane also guarantees that this test sends no upstream request.
        services.state().unwrap().online.jobs.close();
        release.send(()).unwrap();
        let results = ticket.blocking_result().unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Recognized song");
        assert_eq!(results[0].song_id, None);
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn cancellation_drops_the_request_and_signals_the_fingerprint_worker() {
        struct NotifyDrop(std::sync::mpsc::Sender<()>);
        impl Drop for NotifyDrop {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let directory =
            std::env::temp_dir().join(format!("sumi-recognition-cancel-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let control = CaptureControl::new();
        let (entered, started) = std::sync::mpsc::channel();
        let (dropped, drop_observed) = std::sync::mpsc::channel();
        let ticket = services
            .recognition()
            .start(control.clone(), async move {
                let _notify = NotifyDrop(dropped);
                entered.send(()).unwrap();
                std::future::pending().await
            })
            .unwrap();
        started
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        control.cancel();
        drop_observed
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert!(matches!(ticket.blocking_result(), Err(AppError::Cancelled)));
        assert!(control.canceled.load(std::sync::atomic::Ordering::Acquire));
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn cancellation_control_carries_phase_and_interrupts_the_request() {
        let control = CaptureControl {
            canceled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            level: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0.0_f32.to_bits())),
            phase: std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0)),
            request_cancel: crate::application::jobs::Cancellation::default(),
        };
        assert_eq!(control.phase(), RecognitionPhase::Capturing);
        control.set_phase(RecognitionPhase::Matching);
        assert_eq!(control.phase(), RecognitionPhase::Matching);
        control.cancel();
        assert!(control.request_cancel.is_cancelled());
        assert!(control.canceled.load(std::sync::atomic::Ordering::Acquire));
    }

    #[test]
    fn recognition_window_is_bounded_to_eight_seconds_and_at_least_three() {
        assert_eq!(MAX_CAPTURE_SAMPLES, 128_000);
        assert_eq!(MIN_RECOGNITION_SAMPLES, 48_000);
        assert_eq!(
            super::RECOGNITION_TIMEOUT,
            std::time::Duration::from_secs(12)
        );
        assert!(validate_samples(&vec![0; 47_999]).is_err());
        assert!(validate_samples(&vec![0; 48_000]).is_ok());
        assert!(validate_samples(&vec![0; 128_000]).is_ok());
        assert!(validate_samples(&vec![0; 128_001]).is_err());
    }
}
