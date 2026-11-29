//! Opt-in measurements of the complete software callback with active toolbox EQ.
//! Device delivery and historical performance deltas are separate acceptance gates.
use super::*;
use crate::player::{DspContextParameters, LockfreeDspContext};
use std::time::{Duration, Instant};

#[test]
#[ignore = "paced EQ callback acceptance; SUMI_TOOLBOX_CALLBACK_REPORT must name a fresh file"]
fn toolbox_callback_matrix() {
    use std::io::{Seek, Write};
    let path = std::env::var("SUMI_TOOLBOX_CALLBACK_REPORT").expect("fresh report path");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .unwrap();
    let mut rows = Vec::new();
    for rate in [44_100u32, 48_000, 96_000] {
        for frames in [64usize, 512] {
            for scenario in ["disabled", "iir", "preamp_ramp", "fir", "handoff"] {
                let shared = SharedState::new();
                shared.sample_rate.store(u64::from(rate), Ordering::Release);
                shared.channels.store(2, Ordering::Release);
                let source_frames = rate as usize * 4;
                let samples = (0..source_frames * 2)
                    .map(|i| {
                        ((i / 2) as f64 * std::f64::consts::TAU * 440. / f64::from(rate)).sin()
                            * 0.1
                    })
                    .collect::<Vec<_>>();
                super::super::bench_support::install_pcm_window_for_bench(
                    &shared, &samples, 2, rate,
                );
                shared
                    .total_frames
                    .store(source_frames as u64, Ordering::Release);
                let (ctx, mut chain) =
                    LockfreeDspContext::new(DspContextParameters::default(), 2, rate).unwrap();
                let runtime = &shared.settings_runtime;
                let mut request_id = 0u64;
                let mut change = |fir: bool, enabled: bool, gain: f32| {
                    request_id += 1;
                    runtime.eq_requested.store(request_id, Ordering::Release);
                    let ir = fir.then(|| {
                        let mut ir = vec![0.; 2047 * 2];
                        ir[0] = f64::from(gain);
                        ir[1] = f64::from(gain);
                        for tap in 1..2047 {
                            let tail = 0.0001 * (-(tap as f64) / 128.).exp();
                            ir[tap * 2] = tail;
                            ir[tap * 2 + 1] = tail;
                        }
                        ir
                    });
                    ctx.begin_eq_transition(
                        super::super::dsp::EqTransitionRequest {
                            request_id,
                            ir_data: ir,
                            channels: 2,
                            gains: [2.; 10],
                            iir_enabled: enabled && !fir,
                            preamp_gain: gain,
                        },
                        runtime,
                    );
                    request_id
                };
                let mut latest = change(scenario == "fir", scenario != "disabled", 0.5);
                let loudness = Arc::new(AtomicLoudnessState::default());
                loudness.set_enabled(false);
                let spectrum = super::super::bench_support::spectrum_channel_for_bench(1).0;
                let mut scratch = CallbackScratch::new(2);
                let mut output = vec![0f32; frames * 2];
                let mut resampler = None;
                shared.state.store(PlayerState::Playing);
                for _ in 0..64 {
                    audio_callback_lockfree(
                        &mut output,
                        crate::player::CallbackContext {
                            shared: &shared,
                            dsp_chain: &mut chain,
                            final_noise_shaper: None,
                            loudness_state: &loudness,
                            spectrum_tx: &spectrum,
                            channels: 2,
                            resampler: &mut resampler,
                            scratch: &mut scratch,
                        },
                    );
                    ctx.maintain_eq_transition(runtime);
                }
                assert_eq!(runtime.eq_acknowledgement(latest), Some(Ok(())));
                let count = (rate as usize).div_ceil(frames);
                let mut timings = Vec::with_capacity(count);
                let anchor = Instant::now();
                let mut finite = true;
                let mut peak = 0f32;
                let mut transitions = 0;
                for index in 0..count {
                    if transitions < 5 && index == transitions * count / 5 {
                        if scenario == "preamp_ramp" {
                            ctx.eq_preamp_params.set_gain(if transitions % 2 == 0 {
                                2.
                            } else {
                                0.5
                            });
                            transitions += 1;
                        } else if scenario == "handoff" {
                            latest = change(transitions % 2 == 0, true, 0.5);
                            transitions += 1;
                        }
                    }
                    let start = Instant::now();
                    audio_callback_lockfree(
                        &mut output,
                        crate::player::CallbackContext {
                            shared: &shared,
                            dsp_chain: &mut chain,
                            final_noise_shaper: None,
                            loudness_state: &loudness,
                            spectrum_tx: &spectrum,
                            channels: 2,
                            resampler: &mut resampler,
                            scratch: &mut scratch,
                        },
                    );
                    timings.push(start.elapsed().as_nanos() as u64);
                    ctx.maintain_eq_transition(runtime);
                    finite &= output.iter().all(|sample| sample.is_finite());
                    peak = output
                        .iter()
                        .fold(peak, |peak, sample| peak.max(sample.abs()));
                    let deadline = anchor
                        + Duration::from_secs_f64(
                            (index + 1) as f64 * frames as f64 / f64::from(rate),
                        );
                    if let Some(left) = deadline.checked_duration_since(Instant::now()) {
                        std::thread::sleep(left);
                    }
                }
                timings.sort_unstable();
                let period = frames as u64 * 1_000_000_000 / u64::from(rate);
                rows.push(serde_json::json!({
                    "rate":rate,"frames":frames,"scenario":scenario,"callbacks":count,
                    "p50_ns":timings[(count-1)/2],"p99_ns":timings[(count-1)*99/100],
                    "max_ns":timings[count-1],"period_ns":period,
                    "deadline_misses":timings.iter().filter(|ns| **ns>period).count(),
                    "finite":finite,"peak":peak,"transitions":transitions,
                    "acknowledged":runtime.eq_acknowledgement(latest)==Some(Ok(())),
                    "underruns":shared.realtime_metrics.audio_underrun_count.load(Ordering::Acquire),
                    "dsp_errors":shared.realtime_metrics.dsp_stage_error_count.load(Ordering::Acquire),
                }));
                file.rewind().unwrap();
                serde_json::to_writer_pretty(&mut file, &serde_json::json!({
                    "expected_rows":30,"rows":rows,"complete":rows.len()==30,
                    "scope":"production software callback; no device, resampler, allocator or historical delta claim"
                })).unwrap();
                let end = file.stream_position().unwrap();
                file.set_len(end).unwrap();
                file.flush().unwrap();
            }
        }
    }
    assert!(
        rows.iter().all(|r| r["finite"] == true
            && r["acknowledged"] == true
            && r["peak"].as_f64().unwrap() > 0.001
            && r["peak"].as_f64().unwrap() < 1.
            && r["underruns"] == 0
            && r["dsp_errors"] == 0
            && r["deadline_misses"] == 0
            && r["p99_ns"].as_u64().unwrap() < r["period_ns"].as_u64().unwrap() / 2),
        "callback gate failed; retain all rows"
    );
}
