//! Independent P0 acceptance signals, not musical listening acceptance.
#[path = "../benches/stretch_candidate/allocations.rs"]
mod allocations;
#[path = "../benches/stretch_candidate/mod.rs"]
mod candidate;

use candidate::Candidate;

#[global_allocator]
static ALLOCATOR: allocations::Observer = allocations::Observer;

fn render(
    rate: u32,
    channels: usize,
    speed: f32,
    pitch: f32,
    right_silent: bool,
) -> (Vec<f64>, f32) {
    let mut p = Candidate::new(rate, channels).unwrap();
    let (actual_speed, actual_pitch) = p.ratio(speed, pitch).unwrap();
    assert!((actual_speed / speed - 1.0).abs() < 0.01);
    assert!((actual_pitch / pitch - 1.0).abs() < 0.01);
    let mut input = vec![0.0; p.core.input_capacity() * channels];
    let mut output = Vec::with_capacity(rate as usize * 6 * channels);
    let mut cursor = 0;
    let mut warm_input = 0;
    let mut warm_output = 0;
    let mut iterations = 0;
    while output.len() < rate as usize * 5 * channels {
        iterations += 1;
        assert!(iterations < 100_000, "candidate made no bounded progress");
        let demand = p.demand().unwrap();
        for (i, frame) in input[..demand * channels]
            .chunks_exact_mut(channels)
            .enumerate()
        {
            for (ch, sample) in frame.iter_mut().enumerate() {
                let frequency = if ch == 0 { 440.0 } else { 660.0 };
                *sample = if ch == 1 && right_silent {
                    0.0
                } else {
                    (std::f64::consts::TAU * frequency * (cursor + i) as f64 / f64::from(rate))
                        .sin()
                        * 0.25
                };
            }
        }
        let before = allocations::snapshot();
        let cycle = p.process(&input[..demand * channels]).unwrap();
        allocations::assert_unchanged(before);
        assert!(cycle.max_step_ns > 0);
        if output.len() >= rate as usize * channels {
            warm_input += demand;
            warm_output += cycle.frames;
        }
        output.extend_from_slice(p.output(cycle.frames));
        cursor += demand;
        assert!(cursor < rate as usize * 20);
    }
    let measured_speed = warm_input as f64 / warm_output as f64;
    assert!(
        (measured_speed / f64::from(actual_speed) - 1.0).abs() < 0.01,
        "source/output accounting: {measured_speed} vs {actual_speed}"
    );
    assert!(p.adapter_bytes() > 0);
    (output, actual_speed)
}

#[test]
fn observer_is_active_in_release_and_counts_allocations_and_frees() {
    let before = allocations::snapshot();
    let buffer = std::hint::black_box(vec![0u8; 2048]);
    let during = allocations::snapshot();
    drop(buffer);
    let after = allocations::snapshot();
    assert_eq!(during.allocations - before.allocations, 1);
    assert_eq!(during.allocated_bytes - before.allocated_bytes, 2048);
    assert_eq!(after.deallocations - before.deallocations, 1);
    assert_eq!(after.freed_bytes - before.freed_bytes, 2048);
}

#[test]
fn pure_tones_keep_pitch_and_channels_across_native_rates_and_speeds() {
    for rate in [44_100, 48_000, 96_000] {
        for speed in [0.5, 1.25, 2.0] {
            for pitch in [0.5, 1.0, 2.0] {
                let (output, _) = render(rate, 2, speed, pitch, false);
                assert!(output.iter().all(|sample| sample.is_finite()));
                // Count positive zero-crossings over the middle 3 seconds,
                // independently of the processor's spectral diagnostics.
                for (ch, frequency) in [440.0, 660.0].into_iter().enumerate() {
                    let samples: Vec<_> = output[rate as usize * 2..rate as usize * 8]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|frame| frame[ch])
                        .collect();
                    let crossings = samples
                        .windows(2)
                        .filter(|v| v[0] <= 0.0 && v[1] > 0.0)
                        .count();
                    let observed = crossings as f64 / 3.0;
                    let expected = frequency * f64::from(pitch);
                    assert!(
                        (observed / expected - 1.0).abs() < 0.01,
                        "{rate} Hz {speed}x pitch={pitch} channel={ch}: {observed} vs {expected}"
                    );
                    let rms =
                        (samples.iter().map(|v| v * v).sum::<f64>() / samples.len() as f64).sqrt();
                    assert!((0.08..0.3).contains(&rms), "unexpected tone RMS {rms}");
                }
            }
        }
    }
}

#[test]
fn silent_channel_stays_silent_and_mono_works() {
    let (output, _) = render(48_000, 2, 1.25, 1.0, true);
    let energy: [f64; 2] = std::array::from_fn(|ch| {
        output
            .as_chunks::<2>()
            .0
            .iter()
            .map(|frame| frame[ch] * frame[ch])
            .sum()
    });
    assert!(
        energy[1] < energy[0] * 1e-6,
        "channel leakage exceeds -60 dB"
    );
    let (mono, _) = render(48_000, 1, 0.5, 2.0, false);
    assert!(mono.iter().all(|sample| sample.is_finite()));
}

#[test]
fn formats_and_nonfinite_parameters_are_rejected() {
    for (rate, channels) in [(88_200, 2), (192_000, 2), (48_000, 0), (48_000, 3)] {
        assert!(Candidate::new(rate, channels).is_err());
    }
    let mut p = Candidate::new(48_000, 2).unwrap();
    for speed in [f32::NAN, f32::INFINITY, 0.0, 2.01] {
        assert!(p.ratio(speed, 1.0).is_err());
    }
    for pitch in [f32::NAN, f32::INFINITY, 0.0, 2.01] {
        assert!(p.ratio(1.0, pitch).is_err());
    }
    assert!(p.process(&[0.0; 3]).is_err());
}

#[test]
fn ratio_changes_and_restart_are_allocation_free_and_clear_old_audio() {
    let mut p = Candidate::new(48_000, 2).unwrap();
    let signal = candidate::fixture(48_000);
    let input = vec![0.0; p.core.input_capacity() * 2];
    let before = allocations::snapshot();
    for speed in [0.5, 2.0, 1.25] {
        p.ratio(speed, 1.0).unwrap();
        for _ in 0..40 {
            let demand = p.demand().unwrap();
            p.process(&signal[..demand * 2]).unwrap();
        }
    }
    p.core.restart().unwrap();
    for _ in 0..60 {
        let demand = p.demand().unwrap();
        let cycle = p.process(&input[..demand * 2]).unwrap();
        assert!(
            p.output(cycle.frames).iter().all(|v| v.abs() < 1e-12),
            "old audio leaked after restart"
        );
    }
    allocations::assert_unchanged(before);
}
