//! Opt-in hardware regression for repeated exclusive stream lifecycles.
#![cfg(windows)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use sumi_application::config::{PhaseResponse, ResampleQuality};
use sumi_application::processor::AtomicNoiseShaperParams;
use sumi_application::wasapi_output::{DspCallbackEvent, WasapiExclusivePlayer, WasapiState};

#[test]
#[ignore = "requires an idle default output device supporting 44.1/48/96 kHz stereo exclusive"]
fn repeated_exclusive_streams_deliver_at_device_rate() {
    let _ = env_logger::try_init();
    let mut rows = Vec::new();
    let trials = std::env::var("SUMI_WASAPI_CADENCE_TRIALS")
        .map(|value| value.parse::<usize>().expect("trial count"))
        .unwrap_or(3);
    assert!((1..=3).contains(&trials));
    for trial in 0..trials {
        for rate in [44_100, 48_000, 96_000] {
            let delivered = Arc::new(AtomicU64::new(0));
            let counter = Arc::clone(&delivered);
            let mut submitted_frames = 0;
            let player = WasapiExclusivePlayer::new(
                None,
                rate,
                2,
                ResampleQuality::High,
                PhaseResponse::Linear,
                Arc::new(AtomicNoiseShaperParams::new()),
                Box::new(move |event| {
                    match event {
                        DspCallbackEvent::Render(samples, _) => samples.fill(0.0),
                        DspCallbackEvent::Finalize(samples, channels, ..) => {
                            submitted_frames = (samples.len() / channels) as u64;
                        }
                        DspCallbackEvent::Commit => {
                            counter.fetch_add(submitted_frames, Ordering::Relaxed);
                        }
                    }
                    false
                }),
            )
            .expect("create exclusive output");
            player.play().expect("start output");
            let started = Instant::now();
            while player.get_state() != WasapiState::Playing
                && started.elapsed() < Duration::from_secs(5)
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            let playing = player.get_state() == WasapiState::Playing;
            for phase in [
                "start",
                "continued",
                "pause_resume",
                "playing_seek",
                "paused_seek_resume",
            ] {
                if phase == "playing_seek" {
                    player.seek(0).expect("playing seek");
                } else if phase == "paused_seek_resume" || phase == "pause_resume" {
                    player.pause().expect("pause");
                    let start = Instant::now();
                    while player.get_state() != WasapiState::Paused
                        && start.elapsed() < Duration::from_secs(2)
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    assert_eq!(player.get_state(), WasapiState::Paused);
                    if phase == "paused_seek_resume" {
                        player.seek(0).expect("paused seek");
                    }
                    std::thread::sleep(Duration::from_millis(100));
                    let paused_frames = delivered.load(Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(100));
                    assert_eq!(delivered.load(Ordering::Relaxed), paused_frames);
                    player.play().expect("resume");
                }
                std::thread::sleep(Duration::from_millis(500));
                let baseline = delivered.load(Ordering::Relaxed);
                let start = Instant::now();
                std::thread::sleep(Duration::from_secs(3));
                let frames = delivered.load(Ordering::Relaxed) - baseline;
                let elapsed = start.elapsed().as_secs_f64();
                let ratio = frames as f64 / rate as f64 / elapsed;
                let actual_rate = player
                    .shared_state()
                    .output_sample_rate
                    .load(Ordering::Acquire);
                rows.push(serde_json::json!({
                    "trial": trial, "phase": phase, "rate": rate, "actual_rate": actual_rate,
                    "playing": playing, "frames": frames, "seconds": elapsed, "ratio": ratio,
                    "passed": playing && actual_rate == u64::from(rate) && (ratio - 1.0).abs() < 0.05,
                }));
                println!("{}", rows.last().expect("measured row"));
            }
            drop(player);
        }
    }
    let report = serde_json::json!({"rows": rows});
    if let Some(path) = std::env::var_os("SUMI_WASAPI_CADENCE_REPORT") {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&report).expect("report JSON"),
        )
        .expect("write cadence report");
    }
    println!("{report}");
    assert!(rows.iter().all(|row| row["passed"] == true));
}
