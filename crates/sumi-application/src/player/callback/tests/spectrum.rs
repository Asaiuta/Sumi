use super::*;
use crate::player::SpectrumBatch;

#[test]
fn spectrum_is_demand_driven_and_preserves_large_callback_continuity() {
    let shared = SharedState::new();
    let mut scratch = CallbackScratch::new(2);
    let handoff = &shared.streaming.spectrum;
    let data = vec![0.5; 2400];
    scratch
        .spectrum
        .publish(&data, 2, data.len(), &shared, 48000);
    assert!(handoff.pop().is_none());
    shared.request_spectrum();
    scratch
        .spectrum
        .publish(&data, 2, data.len(), &shared, 48000);
    let batches: Vec<_> = std::iter::from_fn(|| handoff.pop()).collect();
    assert_eq!(
        batches.iter().map(SpectrumBatch::len).collect::<Vec<_>>(),
        [512, 512, 176]
    );
    assert_eq!(
        batches
            .iter()
            .map(|batch| {
                let (rate, channels, frame, _) = batch.continuity_key();
                (rate, channels, frame)
            })
            .collect::<Vec<_>>(),
        [(48_000, 2, 1200), (48_000, 2, 1712), (48_000, 2, 2224)]
    );
}

#[test]
fn full_handoff_drops_batches_without_allocating_or_hiding_the_gap() {
    let shared = SharedState::new();
    shared.request_spectrum();
    let handoff = &shared.streaming.spectrum;
    let mut scratch = CallbackScratch::new(2);
    let samples = [0.25; 128];
    let publish = |scratch: &mut CallbackScratch| {
        assert_no_alloc::assert_no_alloc(|| {
            scratch
                .spectrum
                .publish(&samples, 2, samples.len(), &shared, 48_000);
        });
    };
    for _ in 0..24 {
        publish(&mut scratch);
    }
    let batches: Vec<_> = std::iter::from_fn(|| handoff.pop()).collect();
    assert_eq!(batches.len(), 16);
    assert_eq!(batches.last().unwrap().continuity_key().2, 15 * 64);

    publish(&mut scratch);
    assert_eq!(handoff.pop().unwrap().continuity_key().2, 24 * 64);
}
