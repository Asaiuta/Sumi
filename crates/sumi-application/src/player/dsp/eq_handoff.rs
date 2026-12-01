//! Per-chain EQ stage handoff. Control waits for this chain's preamp boundary
//! before publishing a FIR kernel; the audio side waits for its own convolver
//! receipt before allowing IIR again. All callback operations are bounded atomics.
use super::RegisteredConvolver;
use crate::audio_block::AudioBlockMut;
use crate::processor::{AtomicEqKind, EqKind};
use crate::processor::{
    ConvolverControl, FFTConvolver, FixedInPlaceProcessor, ProcessBuffers, ProcessError,
    ProcessProgress, StreamingProcessor,
};
use std::sync::atomic::AtomicU64;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

pub(super) struct EqGate {
    requested: AtomicU64,
    initial_iir_epoch: AtomicU64,
    held: AtomicU64,
    ready: AtomicU64,
    generation: AtomicU64,
    drain: AtomicBool,
    allow_iir: AtomicBool,
    candidate: AtomicU64,
    applied: AtomicU64,
}
impl EqGate {
    pub(super) fn new() -> Self {
        Self {
            requested: AtomicU64::new(0),
            initial_iir_epoch: AtomicU64::new(0),
            held: AtomicU64::new(0),
            ready: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            drain: AtomicBool::new(false),
            allow_iir: AtomicBool::new(true),
            candidate: AtomicU64::new(0),
            applied: AtomicU64::new(0),
        }
    }
    pub(super) fn hold(&self, epoch: u64) {
        self.requested.store(epoch, Ordering::Release);
    }
    /// Only registration may grant this, before installing a successful IIR
    /// seed. The consumer accepts it once, at this exact nonzero epoch.
    pub(super) fn authorize_initial_iir(&self, epoch: u64) {
        self.initial_iir_epoch.store(epoch, Ordering::Release);
    }
    pub(super) fn is_held(&self, epoch: u64) -> bool {
        self.held.load(Ordering::Acquire) == epoch
    }
    pub(super) fn is_applied(&self, epoch: u64) -> bool {
        self.applied.load(Ordering::Acquire) == epoch
    }
    pub(super) fn confirm_processed(&self) {
        let epoch = self.candidate.load(Ordering::Relaxed);
        if epoch != 0 && epoch == self.requested.load(Ordering::Acquire) {
            self.applied.store(epoch, Ordering::Release);
        }
    }
    /// Only after `held == epoch`, or before the chain has been installed.
    /// That boundary guarantees a previous block cannot still read the prior
    /// ready payload. A new request must get a new hold receipt before reuse.
    pub(super) fn release(&self, epoch: u64, generation: u64, drain: bool, allow_iir: bool) {
        self.generation.store(generation, Ordering::Relaxed);
        self.drain.store(drain, Ordering::Relaxed);
        self.allow_iir.store(allow_iir, Ordering::Relaxed);
        self.ready.store(epoch, Ordering::Release);
    }
}

pub(super) struct GatedEqPreamp {
    inner: crate::eq_preamp::EqPreampProcessor,
    gate: Arc<EqGate>,
    kind: Arc<AtomicEqKind>,
    control: ConvolverControl,
    seen: u64,
    allowed: bool,
}
impl GatedEqPreamp {
    pub(super) fn new(
        params: Arc<crate::eq_preamp::AtomicEqPreampParams>,
        channels: usize,
        gate: Arc<EqGate>,
        kind: Arc<AtomicEqKind>,
        control: ConvolverControl,
    ) -> Self {
        Self {
            inner: crate::eq_preamp::EqPreampProcessor::new(params, channels),
            gate,
            kind,
            control,
            seen: 0,
            allowed: true,
        }
    }
    fn boundary(&mut self) -> (u64, bool) {
        let epoch = self.gate.requested.load(Ordering::Acquire);
        if epoch != self.seen {
            let initial_iir =
                self.seen == 0 && self.gate.initial_iir_epoch.load(Ordering::Acquire) == epoch;
            self.seen = epoch;
            self.allowed = initial_iir;
            if !initial_iir {
                return (epoch, false);
            }
            // A new IIR consumer has no old FIR block to isolate. Preserve the
            // constructor's target gain instead of forcing it through unity.
        }
        if epoch == 0 {
            return (0, false);
        }
        if self.gate.ready.load(Ordering::Acquire) != epoch {
            return (epoch, false);
        }
        let generation = self.gate.generation.load(Ordering::Relaxed);
        let status = self.control.status();
        let reached = if self.gate.drain.load(Ordering::Relaxed) {
            status.audio_drained_generation >= generation
        } else {
            status.latest_adopted_generation >= generation
        };
        if reached {
            self.allowed = self.gate.allow_iir.load(Ordering::Relaxed);
        }
        (epoch, reached)
    }
}
impl StreamingProcessor for GatedEqPreamp {
    fn name(&self) -> &'static str {
        self.inner.name()
    }
    fn process(&mut self, buffers: ProcessBuffers<'_>) -> Result<ProcessProgress, ProcessError> {
        let (epoch, applied) = self.boundary();
        self.kind.set(if self.allowed {
            EqKind::Iir
        } else {
            EqKind::Fir
        });
        self.inner.set_allowed(self.allowed);
        let progress = self.inner.process(buffers)?;
        // The local selector is fixed until the next preamp block, so the IIR
        // stage later in this block is also bypassed before control may publish.
        if !self.allowed {
            self.gate.held.store(epoch, Ordering::Release);
        }
        self.gate
            .candidate
            .store(if applied { epoch } else { 0 }, Ordering::Relaxed);
        Ok(progress)
    }
    fn finish(&mut self, output: AudioBlockMut<'_>) -> Result<ProcessProgress, ProcessError> {
        self.inner.finish(output)
    }
    fn reset(&mut self) -> Result<(), ProcessError> {
        self.inner.reset()
    }
    fn set_sample_rate(&mut self, rate: u32) -> Result<(), ProcessError> {
        self.inner.set_sample_rate(rate)
    }
}
impl FixedInPlaceProcessor for GatedEqPreamp {}

pub(super) enum PendingEq {
    Hold {
        epoch: u64,
        kernel: Option<FFTConvolver>,
        fir: bool,
    },
    Receipt {
        epoch: u64,
    },
}
#[derive(Default)]
pub(super) struct EqTransition {
    pub(super) epoch: u64,
    pub(super) request_id: Option<u64>,
    pub(super) fast_poll_until: Option<std::time::Instant>,
}

impl RegisteredConvolver {
    /// Called only on the control thread. Parked chains retain their own Hold
    /// and cannot delay publication into another chain that is rendering.
    pub(super) fn advance_eq(&mut self) -> Result<(), String> {
        let Some(PendingEq::Hold { epoch, .. }) = &self.pending_eq else {
            return Ok(());
        };
        if !self.eq_gate.is_held(*epoch) {
            return Ok(());
        }
        let Some(PendingEq::Hold { epoch, kernel, fir }) = self.pending_eq.take() else {
            return Ok(());
        };
        self.publish_eq(epoch, kernel, fir)
    }
    pub(super) fn publish_eq(
        &mut self,
        epoch: u64,
        kernel: Option<FFTConvolver>,
        fir: bool,
    ) -> Result<(), String> {
        let (generation, drain) = if let Some(kernel) = kernel {
            let generation = self
                .control
                .publish_at_rate(kernel, self.sample_rate_hz)
                .map_err(|e| format!("Publish EQ kernel: {e}"))?;
            self.control.set_enabled(true);
            (generation, false)
        } else {
            self.control.set_enabled(false);
            (self.control.status().latest_published_generation, true)
        };
        self.fir_active = fir;
        self.eq_gate.release(epoch, generation, drain, !fir);
        self.pending_eq = Some(PendingEq::Receipt { epoch });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
