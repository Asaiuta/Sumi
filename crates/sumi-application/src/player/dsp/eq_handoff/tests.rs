use super::*;
use crate::player::dsp::{
    ConvolverChainRegistration, DspContextParameters, LockfreeDspContext, TrackedConvolverProcessor,
};
use crate::player::settings_runtime::RuntimeSettingsState;
use crate::processor::*;

// These are the actual production stage wrappers, separated only so a
// deterministic command can land between the preamp and convolver stages.
struct Chain {
    head: GatedEqPreamp,
    iir: IirEqProcessor,
    tail: TrackedConvolverProcessor,
    control: ConvolverControl,
    gate: Arc<EqGate>,
}
fn context() -> LockfreeDspContext {
    let ctx = LockfreeDspContext::from_params(DspContextParameters::default());
    ctx.eq_params.write(&[0.; 10], true);
    ctx.eq_preamp_params.set_gain(2.);
    ctx
}
impl Chain {
    fn new(ctx: &LockfreeDspContext) -> Self {
        let control = ConvolverControl::new(false);
        let gate = Arc::new(EqGate::new());
        let kind = Arc::new(AtomicEqKind::new());
        let alive = Arc::new(AtomicBool::new(true));
        let head = GatedEqPreamp::new(
            ctx.eq_preamp_params.clone(),
            2,
            gate.clone(),
            kind.clone(),
            control.clone(),
        );
        let iir = IirEqProcessor::new(2, 48_000., ctx.eq_params.clone(), kind);
        let mut tail = TrackedConvolverProcessor {
            inner: ConvolverProcessor::new(control.clone()).unwrap(),
            alive: alive.clone(),
            eq_gate: gate.clone(),
        };
        tail.set_sample_rate(48_000).unwrap();
        ctx.register_convolver_control(
            ConvolverChainRegistration {
                control: control.clone(),
                chain_alive: alive,
                eq_gate: gate.clone(),
            },
            48_000,
        );
        Self {
            head,
            iir,
            tail,
            control,
            gate,
        }
    }
    fn preamp(&mut self, block: &mut [f64]) {
        process(&mut self.head, block);
    }
    fn remainder(&mut self, block: &mut [f64]) {
        process(&mut self.iir, block);
        process(&mut self.tail, block);
    }
    fn block(&mut self, block: &mut [f64]) {
        self.preamp(block);
        self.remainder(block);
    }
}
fn process(stage: &mut impl StreamingProcessor, block: &mut [f64]) {
    let result = assert_no_alloc::assert_no_alloc(|| {
        process_checked(
            stage,
            ProcessBuffers::in_place(AudioBlockMut::new(block, 2).unwrap()),
        )
    });
    let _ = result.unwrap();
}
fn request(
    ctx: &LockfreeDspContext,
    runtime: &RuntimeSettingsState,
    id: u64,
    fir: Option<f64>,
    iir_gain: f32,
) {
    runtime.eq_requested.store(id, Ordering::Release);
    ctx.begin_eq_transition(
        super::super::EqTransitionRequest {
            request_id: id,
            ir_data: fir.map(|gain| vec![gain, gain]),
            channels: 2,
            gains: [0.; 10],
            iir_enabled: fir.is_none(),
            preamp_gain: iir_gain,
        },
        runtime,
    );
}
fn request_and_settle(
    ctx: &LockfreeDspContext,
    runtime: &RuntimeSettingsState,
    chain: &mut Chain,
    id: u64,
    fir: Option<Vec<f64>>,
    iir_enabled: bool,
) {
    runtime.eq_requested.store(id, Ordering::Release);
    ctx.begin_eq_transition(
        super::super::EqTransitionRequest {
            request_id: id,
            ir_data: fir,
            channels: 2,
            gains: [0.; 10],
            iir_enabled,
            preamp_gain: if iir_enabled { 2. } else { 1. },
        },
        runtime,
    );
    let mut block = [0.25; 128];
    for _ in 0..40 {
        block.fill(0.25);
        chain.block(&mut block);
        ctx.maintain_eq_transition(runtime);
    }
    assert_eq!(runtime.eq_acknowledgement(id), Some(Ok(())));
}
fn drive(
    ctx: &LockfreeDspContext,
    runtime: &RuntimeSettingsState,
    chain: &mut Chain,
    expected: f64,
) {
    let mut block = [0.25; 128];
    for _ in 0..40 {
        block.fill(0.25);
        chain.block(&mut block);
        assert!(block.iter().all(|sample| sample.abs() <= 0.750001));
        ctx.maintain_eq_transition(runtime);
    }
    assert!(
        block.iter().all(|sample| (sample - expected).abs() < 1e-9),
        "{} vs {expected}",
        block[0]
    );
}

#[test]
fn eq_handoff_inflight_iir_block_cannot_adopt_fir_before_local_hold() {
    let ctx = context();
    let runtime = RuntimeSettingsState::default();
    let mut chain = Chain::new(&ctx);
    let mut block = [0.25; 128];
    chain.preamp(&mut block);
    assert_eq!(block, [0.5; 128]);
    request(&ctx, &runtime, 1, Some(2.), 1.);
    assert_eq!(chain.control.status().latest_published_generation, 0);
    assert!(runtime.eq_acknowledgement(1).is_none());
    chain.remainder(&mut block);
    assert_eq!(block, [0.5; 128]);

    block.fill(0.25);
    chain.preamp(&mut block);
    assert_eq!(block, [0.25; 128]);
    ctx.maintain_eq_transition(&runtime);
    assert!(chain.control.status().latest_published_generation > 0);
    chain.remainder(&mut block);
    assert!(block.iter().all(|sample| *sample <= 0.500001));
    assert!(runtime.eq_acknowledgement(1).is_none());
    drive(&ctx, &runtime, &mut chain, 0.5);
    assert_eq!(runtime.eq_acknowledgement(1), Some(Ok(())));
}

#[test]
fn eq_handoff_reverse_waits_for_fir_drain_before_iir_gain() {
    let ctx = context();
    let runtime = RuntimeSettingsState::default();
    let mut chain = Chain::new(&ctx);
    request(&ctx, &runtime, 1, Some(2.), 1.);
    drive(&ctx, &runtime, &mut chain, 0.5);
    let fir_generation = chain.control.status().latest_adopted_generation;
    request(&ctx, &runtime, 2, None, 3.);
    let mut block = [0.25; 64];
    chain.preamp(&mut block);
    ctx.maintain_eq_transition(&runtime);
    chain.remainder(&mut block);
    assert!(chain.control.status().audio_drained_generation < fir_generation);
    assert!(!chain.head.allowed);
    assert!(runtime.eq_acknowledgement(2).is_none());
    // Repeated small blocks exercise the real five-millisecond fade, not
    // just a fabricated generation receipt.
    for _ in 0..8 {
        block.fill(0.25);
        chain.preamp(&mut block);
        if chain.control.status().audio_drained_generation < fir_generation {
            assert_eq!(block, [0.25; 64]);
        }
        chain.remainder(&mut block);
        assert!(block.iter().all(|sample| *sample <= 0.750001));
        ctx.maintain_eq_transition(&runtime);
    }
    drive(&ctx, &runtime, &mut chain, 0.75);
    assert_eq!(runtime.eq_acknowledgement(2), Some(Ok(())));
}

#[test]
fn eq_handoff_parked_fir_chain_does_not_block_active_and_resumes_safely() {
    let ctx = context();
    let runtime = RuntimeSettingsState::default();
    let mut active = Chain::new(&ctx);
    let mut parked = Chain::new(&ctx);
    request(&ctx, &runtime, 1, Some(2.), 1.);
    drive(&ctx, &runtime, &mut active, 0.5);
    drive(&ctx, &runtime, &mut parked, 0.5);
    request(&ctx, &runtime, 2, None, 2.);
    drive(&ctx, &runtime, &mut active, 0.5);
    assert_eq!(runtime.eq_acknowledgement(2), Some(Ok(())));
    assert!(parked.control.is_enabled());
    ctx.eq_transition.lock().fast_poll_until = Some(std::time::Instant::now());
    assert!(!ctx.maintain_eq_transition(&runtime));
    // A later same-mode IIR drag can update shared values while this
    // consumer still owns FIR. Its local gate must remain closed.
    ctx.eq_preamp_params.set_gain(3.);
    ctx.eq_params.write(&[0.; 10], true);
    let mut block = [0.25; 128];
    parked.block(&mut block);
    assert!(block.iter().all(|sample| *sample <= 0.500001));
    drive(&ctx, &runtime, &mut parked, 0.75);
}

#[test]
fn eq_handoff_external_ir_change_cannot_bypass_pending_hold() {
    let ctx = context();
    let runtime = RuntimeSettingsState::default();
    let mut chain = Chain::new(&ctx);
    let mut inflight = [0.25; 128];
    chain.preamp(&mut inflight);
    request(&ctx, &runtime, 1, Some(2.), 1.);
    ctx.set_external_ir_convolver(&[0.5, 0.5], 2).unwrap();
    assert_eq!(chain.control.status().latest_published_generation, 0);
    chain.remainder(&mut inflight);
    assert_eq!(inflight, [0.5; 128]);
    drive(&ctx, &runtime, &mut chain, 0.25);
    request(&ctx, &runtime, 2, None, 2.);
    drive(&ctx, &runtime, &mut chain, 0.25);
    assert_eq!(
        ctx.external_ir_kernel.lock().as_ref().unwrap().0,
        vec![0.5, 0.5]
    );
    assert_eq!(runtime.eq_acknowledgement(2), Some(Ok(())));
}

#[test]
fn eq_off_and_mode_switch_preserve_external_room_ir() {
    let ctx = context();
    let runtime = RuntimeSettingsState::default();
    let mut chain = Chain::new(&ctx);
    let external = [0.5, 0.5];
    let fir = vec![0.75, 0.75];
    ctx.set_external_ir_convolver(&external, 2).unwrap();

    request_and_settle(&ctx, &runtime, &mut chain, 1, Some(fir.clone()), false);
    assert_eq!(
        ctx.external_ir_kernel
            .lock()
            .as_ref()
            .map(|(ir, channels)| (ir.as_slice(), *channels)),
        Some((external.as_slice(), 2))
    );
    assert_ne!(
        ctx.merged_ir_kernel
            .lock()
            .as_ref()
            .map(|(ir, channels)| (ir.as_slice(), *channels)),
        Some((external.as_slice(), 2))
    );

    request_and_settle(&ctx, &runtime, &mut chain, 2, None, false);
    assert_eq!(
        ctx.merged_ir_kernel
            .lock()
            .as_ref()
            .map(|(ir, channels)| (ir.as_slice(), *channels)),
        Some((external.as_slice(), 2))
    );

    request_and_settle(&ctx, &runtime, &mut chain, 3, None, true);
    assert_eq!(
        ctx.merged_ir_kernel
            .lock()
            .as_ref()
            .map(|(ir, channels)| (ir.as_slice(), *channels)),
        Some((external.as_slice(), 2))
    );

    request_and_settle(&ctx, &runtime, &mut chain, 4, Some(fir), false);
    assert_eq!(
        ctx.external_ir_kernel
            .lock()
            .as_ref()
            .map(|(ir, channels)| (ir.as_slice(), *channels)),
        Some((external.as_slice(), 2))
    );
    assert_ne!(
        ctx.merged_ir_kernel
            .lock()
            .as_ref()
            .map(|(ir, channels)| (ir.as_slice(), *channels)),
        Some((external.as_slice(), 2))
    );
}

#[test]
fn eq_handoff_superseded_fir_is_discarded_before_publication() {
    let ctx = context();
    let runtime = RuntimeSettingsState::default();
    let mut chain = Chain::new(&ctx);
    request(&ctx, &runtime, 1, Some(2.), 1.);
    request(&ctx, &runtime, 2, None, 2.);
    drive(&ctx, &runtime, &mut chain, 0.5);
    assert_eq!(chain.control.status().latest_published_generation, 0);
    assert_eq!(runtime.eq_acknowledgement(2), Some(Ok(())));
    assert!(runtime.eq_acknowledgement(1).is_none());
}

#[test]
fn eq_handoff_new_iir_seed_applies_target_on_first_block() {
    for external in [false, true] {
        let ctx = context();
        let runtime = RuntimeSettingsState::default();
        let mut old = Chain::new(&ctx);
        if external {
            ctx.set_external_ir_convolver(&[0.5, 0.5], 2).unwrap();
        }
        request_and_settle(&ctx, &runtime, &mut old, 1, Some(vec![2., 2.]), false);
        request(&ctx, &runtime, 2, None, 3.);
        assert!(runtime.eq_acknowledgement(2).is_none());

        let mut fresh = Chain::new(&ctx);
        let mut block = [0.25; 128];
        fresh.preamp(&mut block);
        assert!(fresh.head.allowed);
        assert_eq!(block, [0.75; 128]);
        fresh.remainder(&mut block);
        let expected = if external { 0.375 } else { 0.75 };
        assert!(block.iter().all(|sample| (sample - expected).abs() < 1e-9));
        // The next block must not start a ramp after an initial unity block.
        block.fill(0.25);
        fresh.block(&mut block);
        assert!(block.iter().all(|sample| (sample - expected).abs() < 1e-9));
        ctx.maintain_eq_transition(&runtime);
        assert_eq!(runtime.eq_acknowledgement(2), Some(Ok(())));

        // Initial authorization must not open a later mode transition.
        let published = fresh.control.status().latest_published_generation;
        request(&ctx, &runtime, 3, Some(2.), 1.);
        assert_eq!(
            fresh.control.status().latest_published_generation,
            published
        );
        block.fill(0.25);
        fresh.preamp(&mut block);
        assert!(!fresh.head.allowed);
        assert_eq!(block, [0.25; 128]);
        ctx.maintain_eq_transition(&runtime);
        fresh.remainder(&mut block);
        drive(
            &ctx,
            &runtime,
            &mut fresh,
            if external { 0.25 } else { 0.5 },
        );
    }
}

#[test]
fn eq_handoff_superseded_new_iir_seed_cannot_authorize_fir() {
    let ctx = context();
    let runtime = RuntimeSettingsState::default();
    let mut old = Chain::new(&ctx);
    request_and_settle(&ctx, &runtime, &mut old, 1, Some(vec![2., 2.]), false);
    request(&ctx, &runtime, 2, None, 3.);
    let mut fresh = Chain::new(&ctx);
    // Supersede the authorized seed before this new chain renders anything.
    request(&ctx, &runtime, 3, Some(2.), 1.);
    let mut block = [0.25; 128];
    fresh.preamp(&mut block);
    assert!(!fresh.head.allowed);
    assert_eq!(block, [0.25; 128]);
    assert_eq!(fresh.control.status().latest_published_generation, 0);
    ctx.maintain_eq_transition(&runtime);
    fresh.remainder(&mut block);
    drive(&ctx, &runtime, &mut fresh, 0.5);
    assert_eq!(runtime.eq_acknowledgement(3), Some(Ok(())));
}

#[test]
fn eq_handoff_empty_plan_seeds_new_chain_without_double_preamp() {
    let ctx = context();
    let runtime = RuntimeSettingsState::default();
    request(&ctx, &runtime, 1, Some(2.), 1.);
    assert_eq!(runtime.eq_acknowledgement(1), Some(Ok(())));
    ctx.eq_preamp_params.set_gain(3.);
    ctx.eq_preamp_params.set_active(true);
    let mut chain = Chain::new(&ctx);
    let mut first = [0.25; 128];
    chain.block(&mut first);
    assert!(first.iter().all(|sample| (sample - 0.5).abs() < 1e-9));
    drive(&ctx, &runtime, &mut chain, 0.5);
    assert!(!chain.head.allowed);
}

#[test]
fn eq_handoff_finish_does_not_forge_hold_and_reset_can_resume() {
    let ctx = context();
    let runtime = RuntimeSettingsState::default();
    let mut chain = Chain::new(&ctx);
    request(&ctx, &runtime, 1, Some(2.), 1.);
    let mut empty = [];
    let result = assert_no_alloc::assert_no_alloc(|| {
        chain
            .head
            .finish(AudioBlockMut::new(&mut empty, 2).unwrap())
    });
    let _ = result.unwrap();
    ctx.eq_transition.lock().fast_poll_until = Some(std::time::Instant::now());
    assert!(!ctx.maintain_eq_transition(&runtime));
    assert_eq!(chain.gate.held.load(Ordering::Acquire), 0);
    assert!(runtime.eq_acknowledgement(1).is_none());
    assert_eq!(chain.control.status().latest_published_generation, 0);
    chain.head.reset().unwrap();
    drive(&ctx, &runtime, &mut chain, 0.5);
    assert_eq!(runtime.eq_acknowledgement(1), Some(Ok(())));
}

#[test]
fn eq_handoff_failed_kernel_keeps_previous_plan_and_iir_edit_is_direct() {
    let ctx = context();
    let runtime = RuntimeSettingsState::default();
    let mut chain = Chain::new(&ctx);
    ctx.eq_preamp_params.set_gain(3.);
    drive(&ctx, &runtime, &mut chain, 0.75);
    assert_eq!(chain.gate.requested.load(Ordering::Acquire), 0);
    assert!(ctx.set_external_ir_convolver(&[1.], 0).is_err());
    assert!(ctx.external_ir_kernel.lock().is_none());
    assert_eq!(chain.gate.requested.load(Ordering::Acquire), 0);
    drive(&ctx, &runtime, &mut chain, 0.75);
}
