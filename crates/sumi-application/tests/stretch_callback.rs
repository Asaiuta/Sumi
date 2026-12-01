//! Opt-in paced production callback matrix; records every row before enforcing.
#[path = "support/stretch_candidate/allocations.rs"]
#[allow(dead_code)] // This matrix records allocation failures before enforcing them.
mod allocations;
use std::{
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant},
};
use sumi_application::{
    player::{
        audio_callback_lockfree,
        bench_support::{spectrum_channel_for_bench, stretch},
        CallbackScratch, LockfreeDspContext, PlaybackSpeed, PlayerState, SharedState,
    },
    processor::*,
};

#[global_allocator]
static ALLOCATOR: allocations::Observer = allocations::Observer;

#[test]
#[ignore = "paced production callback matrix; set SUMI_STRETCH_REPORT to a fresh JSON path"]
fn production_callback_matrix() {
    use std::io::{Seek, Write};
    let path = std::env::var("SUMI_STRETCH_REPORT").expect("fresh report path");
    let mut report = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .unwrap();
    let mut rows = Vec::new();
    let mut save = |rows: &[serde_json::Value], complete: bool| {
        report.rewind().unwrap();
        serde_json::to_writer_pretty(&mut report, &serde_json::json!({"rows":rows,"complete":complete,
            "expected_rows":90,
            "limits":"one second per row, software pacing, full default DSP chain, no device or audibility claim"})).unwrap();
        let end = report.stream_position().unwrap();
        report.set_len(end).unwrap();
        report.flush().unwrap();
    };
    save(&rows, false);
    for rate in [44_100u32, 48_000, 96_000] {
        for speed in [0.5, 1., 1.25, 2.] {
            for semitones in [-12, 0, 12] {
                if speed == 1. && semitones != 0 {
                    continue;
                }
                for frames in [64usize, 256, 1024] {
                    let controls = PlaybackSpeed {
                        speed,
                        semitones,
                        preserve_pitch: true,
                    };
                    let shared = Arc::new(SharedState::new());
                    shared.sample_rate.store(u64::from(rate), Ordering::Release);
                    shared.channels.store(2, Ordering::Release);
                    shared.next_load_generation();
                    let source_frames = rate as usize * 5;
                    let samples = (0..source_frames * 2)
                        .map(|i| {
                            ((i / 2) as f64 * std::f64::consts::TAU * 440. / f64::from(rate)).sin()
                                * 0.1
                        })
                        .collect::<Vec<_>>();
                    sumi_application::player::bench_support::install_pcm_window_for_bench(
                        &shared, &samples, 2, rate,
                    );
                    shared
                        .total_frames
                        .store(source_frames as u64, Ordering::Release);
                    let mut scratch = CallbackScratch::new(2);
                    let setup_start = Instant::now();
                    if let Err(error) =
                        stretch::attach_playback_for_bench(&shared, &mut scratch, rate, 2, controls)
                    {
                        rows.push(serde_json::json!({"rate":rate,"speed":speed,"semitones":semitones,"frames":frames,
                            "setup_error":error,"setup_ms":setup_start.elapsed().as_secs_f64()*1000.}));
                        drop(scratch);
                        stretch::join_playback_for_bench(&shared);
                        save(&rows, false);
                        continue;
                    }
                    let setup_ms = setup_start.elapsed().as_secs_f64() * 1000.;
                    let (_context, mut chain) = LockfreeDspContext::new(
                        sumi_application::player::DspContextParameters::default(),
                        2,
                        rate,
                    )
                    .unwrap();
                    let loudness = Arc::new(AtomicLoudnessState::default());
                    let spectrum = spectrum_channel_for_bench(1).0;
                    let mut resampler = None;
                    let mut output = vec![0f32; frames * 2];
                    let count = (rate as usize).div_ceil(frames);
                    let mut timings = Vec::with_capacity(count);
                    std::thread::sleep(Duration::from_millis(200));
                    shared.state.store(PlayerState::Playing);
                    let anchor = Instant::now();
                    let mut allocation_count = 0;
                    let mut deallocation_count = 0;
                    for index in 0..count {
                        let before = allocations::snapshot();
                        let start = Instant::now();
                        audio_callback_lockfree(
                            &mut output,
                            sumi_application::player::CallbackContext {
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
                        let elapsed = start.elapsed().as_nanos() as u64;
                        let after = allocations::snapshot();
                        allocation_count += after.allocations - before.allocations;
                        deallocation_count += after.deallocations - before.deallocations;
                        timings.push(elapsed);
                        let deadline = anchor
                            + Duration::from_secs_f64(
                                (index + 1) as f64 * frames as f64 / f64::from(rate),
                            );
                        if let Some(left) = deadline.checked_duration_since(Instant::now()) {
                            if left > Duration::from_micros(200) {
                                std::thread::sleep(left - Duration::from_micros(200));
                            }
                            while Instant::now() < deadline {
                                std::hint::spin_loop();
                            }
                        }
                    }
                    timings.sort_unstable();
                    let deadline_ns = frames as u64 * 1_000_000_000 / u64::from(rate);
                    rows.push(serde_json::json!({"rate":rate,"speed":speed,"semitones":semitones,"frames":frames,
                        "setup_ms":setup_ms,
                        "callbacks":count,"p99_ns":timings[(count-1)*99/100],"max_ns":timings[count-1],
                        "deadline_misses":timings.iter().filter(|ns| **ns > deadline_ns).count(),
                        "underruns":shared.audio_underrun_count(),
                        "dsp_errors":shared.dsp_stage_error_count(),
                        "allocations":allocation_count,"deallocations":deallocation_count,
                        "source_frames":shared.position_frames(),"wall_seconds":anchor.elapsed().as_secs_f64()}));
                    drop(scratch);
                    stretch::join_playback_for_bench(&shared);
                    save(&rows, false);
                }
            }
        }
    }
    let passed = rows.iter().all(|row| {
        row["setup_error"].is_null()
            && [
                "deadline_misses",
                "underruns",
                "dsp_errors",
                "allocations",
                "deallocations",
            ]
            .iter()
            .all(|key| row[key] == 0)
    });
    save(&rows, true);
    assert!(
        passed,
        "production callback matrix failed; all rows retained"
    );
}

#[test]
#[ignore = "render user-selected music; SUMI_STRETCH_MUSIC and a fresh SUMI_STRETCH_LISTEN directory"]
fn render_listening_samples() {
    use std::io::Write;
    use stretch::{Source, SourceRead, Stream};
    struct Clip {
        samples: Vec<f64>,
        channels: usize,
    }
    impl Source for Clip {
        fn read(&self, frame: u64, output: &mut [f64]) -> SourceRead {
            let end = self.samples.len() / self.channels;
            let start = (frame as usize).min(end);
            let frames = (output.len() / self.channels).min(end - start);
            output[..frames * self.channels].copy_from_slice(
                &self.samples[start * self.channels..(start + frames) * self.channels],
            );
            SourceRead {
                frames,
                eof: start + frames == end,
            }
        }
    }
    let path = std::env::var("SUMI_STRETCH_MUSIC").unwrap();
    let directory = std::path::PathBuf::from(std::env::var("SUMI_STRETCH_LISTEN").unwrap());
    std::fs::create_dir(&directory).unwrap();
    let mut decoder = sumi_application::StreamingDecoder::open(
        sumi_application::decoder::MediaLocation::local(&path),
    )
    .unwrap();
    let info = decoder.info().clone();
    assert!([44100, 48000, 96000].contains(&info.sample_rate) && (1..=2).contains(&info.channels));
    decoder.seek(30.).unwrap();
    let target = info.sample_rate as usize * info.channels * 12;
    let mut samples = Vec::with_capacity(target);
    while samples.len() < target {
        let Some(block) = decoder.decode_next_borrowed().unwrap() else {
            break;
        };
        samples.extend_from_slice(&block[..block.len().min(target - samples.len())]);
    }
    let clip = Clip {
        samples,
        channels: info.channels,
    };
    let mut rows = Vec::new();
    for (name, speed, semitones, preserve_pitch) in [
        ("original", 1., 0, true),
        ("slow-0.5x", 0.5, 0, true),
        ("fast-2x", 2., 0, true),
        ("pitch-up-12", 1., 12, true),
        ("pitch-down-12", 1., -12, true),
        ("tape-0.75x", 0.75, 0, false),
    ] {
        let controls = PlaybackSpeed {
            speed,
            semitones,
            preserve_pitch,
        };
        let mut stream = Stream::new(info.sample_rate, info.channels, controls, 0).unwrap();
        let mut output = Vec::new();
        loop {
            let mut block = [0.; 2048];
            let rendered = stream.render(&clip, &mut block).unwrap();
            output.extend_from_slice(&block[..rendered.frames * info.channels]);
            if rendered.eof {
                break;
            }
        }
        assert!(output.iter().all(|value| value.is_finite()));
        let peak = output.iter().map(|value| value.abs()).fold(0f64, f64::max);
        let clipped = output.iter().filter(|value| value.abs() * 0.5 > 1.).count();
        let bytes = (output.len() * 2) as u32;
        let file_path = directory.join(format!("{name}.wav"));
        let mut file = std::io::BufWriter::new(std::fs::File::create(&file_path).unwrap());
        file.write_all(b"RIFF").unwrap();
        file.write_all(&(36 + bytes).to_le_bytes()).unwrap();
        file.write_all(b"WAVEfmt ").unwrap();
        file.write_all(&16u32.to_le_bytes()).unwrap();
        file.write_all(&1u16.to_le_bytes()).unwrap();
        file.write_all(&(info.channels as u16).to_le_bytes())
            .unwrap();
        file.write_all(&info.sample_rate.to_le_bytes()).unwrap();
        file.write_all(&(info.sample_rate * info.channels as u32 * 2).to_le_bytes())
            .unwrap();
        file.write_all(&(info.channels as u16 * 2).to_le_bytes())
            .unwrap();
        file.write_all(&16u16.to_le_bytes()).unwrap();
        file.write_all(b"data").unwrap();
        file.write_all(&bytes.to_le_bytes()).unwrap();
        for value in &output {
            let sample = ((value * 0.5).clamp(-1., 1.) * 32767.).round() as i16;
            file.write_all(&sample.to_le_bytes()).unwrap();
        }
        file.flush().unwrap();
        rows.push(serde_json::json!({"file":file_path,"controls":controls,"frames":output.len()/info.channels,"peak_before_common_gain":peak,"clipped_samples":clipped}));
    }
    std::fs::write(
        directory.join("manifest.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
        "source":path,"rate":info.sample_rate,"channels":info.channels,"source_seek_seconds":30,
        "source_frames":clip.samples.len()/info.channels,"common_gain":0.5,"rows":rows,
        "status":"rendered; human listening acceptance pending"}))
        .unwrap(),
    )
    .unwrap();
}
