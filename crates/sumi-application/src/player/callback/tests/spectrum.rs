use super::*;

#[test]
fn spectrum_is_demand_driven_and_preserves_large_callback_continuity() {
    let shared = SharedState::new();
    let mut scratch = CallbackScratch::new(2);
    let (tx, rx) = crossbeam::channel::bounded(8);
    let data = vec![0.5; 2400];
    scratch
        .spectrum
        .publish(&data, &tx, 2, data.len(), &shared, 48000);
    assert!(rx.is_empty());
    shared.request_spectrum();
    scratch
        .spectrum
        .publish(&data, &tx, 2, data.len(), &shared, 48000);
    let batches: Vec<_> = rx.try_iter().collect();
    assert_eq!(
        batches
            .iter()
            .map(|batch| batch.as_slice().len())
            .sum::<usize>(),
        1200
    );
    assert_eq!(
        batches
            .iter()
            .map(|batch| batch.sequence)
            .collect::<Vec<_>>(),
        vec![1200, 1712, 2224]
    );
    assert!(batches.iter().all(|batch| batch.sample_rate == 48000));
}
