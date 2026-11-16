//! Revision receipts from non-realtime decoder and output lifecycle owners.

use parking_lot::{Mutex, RwLock};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct OutputSettingsRequest {
    pub revision: u64,
    pub device_id: Option<usize>,
    pub exclusive_mode: bool,
}

#[derive(Debug)]
pub(crate) struct OutputSettingsAcknowledgement {
    pub revision: u64,
    pub result: Result<(), String>,
}

#[derive(Default)]
pub(crate) struct RuntimeSettingsState {
    pub eq_requested: AtomicU64,
    eq_ack: Mutex<Option<OutputSettingsAcknowledgement>>,
    pub next_track_requested: AtomicU64,
    pub next_track_applied: AtomicU64,
    pub output_requested: RwLock<OutputSettingsRequest>,
    output_applied: AtomicU64,
    output_ack: Mutex<Option<OutputSettingsAcknowledgement>>,
}

impl RuntimeSettingsState {
    /// The caller confirms its documented boundary: IIR control snapshot publication,
    /// a live FIR chain's adoption/drain, or a stored FIR plan when no live chain
    /// exists. These receipts never confirm delivery to the audio device.
    pub fn acknowledge_eq(&self, request_id: u64, result: Result<(), String>) {
        if self.eq_requested.load(Ordering::Acquire) == request_id {
            *self.eq_ack.lock() = Some(OutputSettingsAcknowledgement {
                revision: request_id,
                result,
            });
        }
    }

    pub fn eq_acknowledgement(&self, request_id: u64) -> Option<Result<(), String>> {
        self.eq_ack
            .lock()
            .as_ref()
            .filter(|ack| ack.revision == request_id)
            .map(|ack| ack.result.clone())
    }

    pub fn acknowledge_output(&self, request: OutputSettingsRequest, result: Result<(), String>) {
        if result.is_ok() {
            self.output_applied
                .fetch_max(request.revision, Ordering::AcqRel);
        }
        let mut ack = self.output_ack.lock();
        if ack
            .as_ref()
            .is_none_or(|previous| request.revision >= previous.revision)
        {
            *ack = Some(OutputSettingsAcknowledgement {
                revision: request.revision,
                result,
            });
        }
    }

    pub fn take_output_acknowledgement(&self) -> Option<OutputSettingsAcknowledgement> {
        self.output_ack.lock().take()
    }

    pub fn requires_fresh_load(&self) -> bool {
        self.next_track_requested.load(Ordering::Acquire)
            > self.next_track_applied.load(Ordering::Acquire)
            || self.requires_output_rebuild()
    }

    pub fn requires_output_rebuild(&self) -> bool {
        self.output_requested.read().revision > self.output_applied.load(Ordering::Acquire)
    }
}
