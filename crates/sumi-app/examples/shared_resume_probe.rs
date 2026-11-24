//! Explicit real-device pause/resume probe. No GUI or network listener is started.
//! Usage: shared_resume_probe OUT SILENT_WAV WINDOW_MIB CYCLES HOLD_MS [--paused-seek]
//! OUT must be absent. Supply a silent local track of at least 600 seconds.
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    error::Error,
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use sumi_app::application::{
    diagnostics::PlaybackDiagnostics, jobs::Ticket, playback::LoadTrack, AppOptions, AppRuntime,
    AppServices,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const INTERVAL: Duration = Duration::from_millis(50);
const RESUME_LIMIT: Duration = Duration::from_secs(3);

struct Args {
    out: PathBuf,
    audio: PathBuf,
    window_mib: u64,
    cycles: usize,
    hold: Duration,
    seek: bool,
}

impl Args {
    fn parse() -> Result<Self> {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if !(5..=6).contains(&args.len()) {
            return Err("usage: shared_resume_probe OUT SILENT_WAV WINDOW_MIB CYCLES HOLD_MS [--paused-seek]".into());
        }
        let number = |index: usize| -> Result<u64> {
            Ok(args[index]
                .to_str()
                .ok_or("non-UTF8 numeric argument")?
                .parse()?)
        };
        let window_mib = number(2)?;
        let cycles = number(3)?;
        let hold_ms = number(4)?;
        let seek = args.get(5).is_some_and(|arg| arg == "--paused-seek");
        if !matches!(window_mib, 64 | 128)
            || !(1..=1000).contains(&cycles)
            || !(1..=30_000).contains(&hold_ms)
            || (args.len() == 6 && !seek)
        {
            return Err("expected window 64/128 MiB, 1..1000 cycles, 1..30000 ms hold".into());
        }
        let audio = PathBuf::from(&args[1]).canonicalize()?;
        if !audio.is_file() {
            return Err("audio fixture must be a regular local file".into());
        }
        Ok(Self {
            out: PathBuf::from(&args[0]),
            audio,
            window_mib,
            cycles: cycles as usize,
            hold: Duration::from_millis(hold_ms),
            seek,
        })
    }
}

fn sha(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    let mut file = File::open(path)?;
    let mut block = [0; 65_536];
    loop {
        let size = file.read(&mut block)?;
        if size == 0 {
            break;
        }
        digest.update(&block[..size]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn write_json(path: &Path, value: &serde_json::Value) -> Result<()> {
    let mut file = File::options().write(true).create_new(true).open(path)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

struct Probe {
    services: AppServices,
    wait: tokio::runtime::Runtime,
    samples: BufWriter<File>,
    clock: Instant,
    completed: usize,
    max_resume_ms: f64,
    max_observation_gap_ms: f64,
    last_observation: Option<Instant>,
}

impl Probe {
    fn ticket<T>(&self, ticket: Ticket<T>) -> Result<T> {
        Ok(self.wait.block_on(async {
            tokio::time::timeout(Duration::from_secs(10), ticket.result()).await
        })??)
    }

    fn sample(&mut self, phase: &str, cycle: usize) -> Result<PlaybackDiagnostics> {
        let started = self.clock.elapsed().as_secs_f64();
        let value = self
            .ticket(self.services.diagnostics().snapshot()?)?
            .playback;
        let now = Instant::now();
        if let Some(previous) = self.last_observation.replace(now) {
            self.max_observation_gap_ms = self
                .max_observation_gap_ms
                .max(now.duration_since(previous).as_secs_f64() * 1000.);
        }
        serde_json::to_writer(
            &mut self.samples,
            &json!({"phase":phase,"cycle":cycle,"start_secs":started,
                "end_secs":self.clock.elapsed().as_secs_f64(),"playback":value}),
        )?;
        self.samples.write_all(b"\n")?;
        self.samples.flush()?;
        Ok(value)
    }

    fn until(
        &mut self,
        phase: &str,
        cycle: usize,
        limit: Duration,
        check: impl Fn(&PlaybackDiagnostics) -> bool,
    ) -> Result<PlaybackDiagnostics> {
        let deadline = Instant::now() + limit;
        loop {
            let value = self.sample(phase, cycle)?;
            if value.has_load_error {
                return Err(format!("load error during {phase}, cycle {cycle}").into());
            }
            if check(&value) {
                return Ok(value);
            }
            if Instant::now() >= deadline {
                return Err(format!("timeout during {phase}, cycle {cycle}").into());
            }
            thread::sleep(INTERVAL);
        }
    }

    fn run(&mut self, args: &Args) -> Result<()> {
        self.ticket(
            self.services.playback().load(LoadTrack {
                path: args
                    .audio
                    .to_str()
                    .ok_or("audio path must be UTF8")?
                    .to_owned(),
                source_key: None,
                autoplay: true,
            })?,
        )?;
        let initial = self.until("startup", 0, Duration::from_secs(20), |value| {
            ready(value) && value.position_frames > 0 && value.output_callback_activity_count > 0
        })?;
        if initial.duration_secs < 600.
            || initial.legacy_decode_scheme_fallback_count != 0
            || initial.legacy_decode_disabled_count != 0
        {
            return Err("expected a >=600-second V2 local fixture without legacy fallback".into());
        }
        let settings = self.ticket(self.services.settings().snapshot()?)?;
        if settings.desired.streaming_pcm_window_limit_mib != args.window_mib {
            return Err("effective window configuration does not match requested size".into());
        }
        write_json(
            &args.out.join("initial.json"),
            &json!({"settings":settings,"playback":initial}),
        )?;
        // Startup is recorded separately; compare health only after valid output exists.
        self.last_observation = None;
        self.max_observation_gap_ms = 0.;
        for cycle in 0..args.cycles {
            self.ticket(self.services.playback().pause()?)?;
            self.until("pause", cycle, RESUME_LIMIT, |value| {
                value.is_paused && !value.is_playing
            })?;
            let hold_until = Instant::now() + args.hold;
            while Instant::now() < hold_until {
                let held = self.sample("hold", cycle)?;
                if !held.is_paused || held.is_playing || held.has_load_error {
                    return Err(format!("pause state was lost during hold, cycle {cycle}").into());
                }
                thread::sleep(INTERVAL.min(hold_until.saturating_duration_since(Instant::now())));
            }
            if args.seek {
                let before_seek = self.sample("before_seek", cycle)?;
                let window = before_seek
                    .streaming_v2
                    .as_ref()
                    .ok_or("V2 session disappeared")?;
                // Alternate widely separated targets; require an actual out-of-window request.
                let target = if cycle % 2 == 0 { 450. } else { 5. };
                let frame = (target * before_seek.sample_rate as f64) as u64;
                if (window.retained_start_frame..window.produced_end_frame).contains(&frame) {
                    return Err(format!(
                        "seek target is retained at cycle {cycle}; coverage invalid"
                    )
                    .into());
                }
                let source_requests = window.source_seek_requests;
                let source_applied = window.source_seek_applied;
                let generation = window.generation;
                let epoch = window.epoch;
                self.ticket(self.services.playback().seek(target)?)?;
                self.until("paused_seek", cycle, Duration::from_secs(10), |value| {
                    value.is_paused
                        && (value.current_time_secs - target).abs() <= 0.15
                        && value.streaming_v2.as_ref().is_some_and(|v| {
                            v.source_seek_requests == source_requests + 1
                                && v.source_seek_applied == source_applied + 1
                                && v.generation == generation
                                && v.epoch > epoch
                                && v.origin_frame == frame
                                && v.active
                        })
                })?;
            }
            let before = self.sample("before_resume", cycle)?;
            if !before.is_paused || before.is_playing || before.has_load_error {
                return Err(format!("resume baseline is not paused, cycle {cycle}").into());
            }
            let started = Instant::now();
            self.ticket(self.services.playback().play()?)?;
            let deadline = started + RESUME_LIMIT;
            let after = loop {
                let value = self.sample("resume", cycle)?;
                if resumed(&before, &value) && Instant::now() < deadline {
                    break value;
                }
                if value.has_load_error || Instant::now() >= deadline {
                    return Err(format!(
                        "resume cycle {cycle}: {}",
                        if resumed(&before, &value) {
                            "late_progress_observation"
                        } else {
                            stalled_class(&before, &value)
                        }
                    )
                    .into());
                }
                thread::sleep(INTERVAL);
            };
            let elapsed = started.elapsed().as_secs_f64() * 1000.;
            self.max_resume_ms = self.max_resume_ms.max(elapsed);
            self.completed += 1;
            serde_json::to_writer(
                &mut self.samples,
                &json!({
                    "phase":"cycle_result","cycle":cycle,"resume_observed_ms":elapsed,
                    "stream_generation_before":before.stream_play_generation,
                    "stream_generation_after":after.stream_play_generation,
                    "callback_delta":after.output_callback_activity_count.saturating_sub(before.output_callback_activity_count),
                    "position_delta_frames":after.position_frames.saturating_sub(before.position_frames)
                }),
            )?;
            self.samples.write_all(b"\n")?;
            self.samples.flush()?;
        }
        let final_state = self.sample("final", args.cycles)?;
        let deltas = json!({
            "underrun": final_state.underrun_count.saturating_sub(initial.underrun_count),
            "dsp_error": final_state.dsp_stage_error_count.saturating_sub(initial.dsp_stage_error_count),
            "buffer_shortfall": final_state.audio_buffer_output_shortfall_count.saturating_sub(initial.audio_buffer_output_shortfall_count),
            "streaming_shortfall": final_state.streaming_output_shortfall_count.saturating_sub(initial.streaming_output_shortfall_count)
        });
        write_json(
            &args.out.join("health.json"),
            &json!({"deltas":deltas,"playback":final_state}),
        )?;
        if deltas
            .as_object()
            .is_none_or(|map| map.values().any(|v| v.as_u64() != Some(0)))
        {
            return Err("nonzero output-health delta; see health.json".into());
        }
        if self.max_observation_gap_ms > 250. {
            return Err("observation gap exceeded 250 ms; timing coverage is insufficient".into());
        }
        Ok(())
    }
}

fn ready(value: &PlaybackDiagnostics) -> bool {
    value.is_playing
        && !value.is_loading
        && !value.has_load_error
        && value.active_stream_running
        && value.active_stream_matches_current
        && !value.active_stream_exclusive_mode
        && value.streaming_v2.as_ref().is_some_and(|v| v.active)
}

fn resumed(before: &PlaybackDiagnostics, after: &PlaybackDiagnostics) -> bool {
    ready(after)
        && after.position_frames > before.position_frames
        && after.output_callback_activity_count > before.output_callback_activity_count
}

fn stalled_class(before: &PlaybackDiagnostics, after: &PlaybackDiagnostics) -> &'static str {
    if after.has_load_error {
        "load_error"
    } else if !after.is_playing || after.is_loading {
        "not_steady_playing"
    } else if after.output_callback_activity_count == before.output_callback_activity_count {
        "dead_callback"
    } else if after.output_callback_silenced_stream_mismatch_count
        > before.output_callback_silenced_stream_mismatch_count
    {
        "alive_stream_mismatch"
    } else if after.underrun_count > before.underrun_count
        || after.streaming_output_shortfall_count > before.streaming_output_shortfall_count
    {
        "alive_shortfall"
    } else {
        "alive_without_confirmed_progress"
    }
}

fn main() -> Result<()> {
    let args = Args::parse()?;
    fs::create_dir(&args.out)?;
    write_json(
        &args.out.join("manifest.json"),
        &json!({
            "binary_sha256":sha(&std::env::current_exe()?)?,
            "probe_source_sha256":format!("{:x}",Sha256::digest(include_bytes!("shared_resume_probe.rs"))),
            "audio_sha256":sha(&args.audio)?,"audio":args.audio,"window_mib":args.window_mib,
            "cycles":args.cycles,"hold_ms":args.hold.as_millis(),"paused_source_seek":args.seek,
            "sample_interval_ms":50,"resume_limit_ms":3000,
            "limitations":["silent local PCM is not FLAC/remote coverage or listening evidence",
                "polling includes diagnostics queue and collection cost; not DAC latency",
                "no device switching, forced callback death, or continuous-track handoff"]
        }),
    )?;
    let mut options = AppOptions::in_directory(args.out.join("profile"));
    options.engine_defaults.exclusive_mode = false;
    options.engine_defaults.streaming_first_buffer = true;
    options.engine_defaults.streaming_pcm_window_limit_mib = args.window_mib;
    let (runtime, services) = AppRuntime::start(options)?;
    write_json(&args.out.join("started.json"), &json!({"started":true}))?;
    let mut probe = Probe {
        services,
        wait: tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?,
        samples: BufWriter::new(
            File::options()
                .write(true)
                .create_new(true)
                .open(args.out.join("samples.jsonl"))?,
        ),
        clock: Instant::now(),
        completed: 0,
        max_resume_ms: 0.,
        max_observation_gap_ms: 0.,
        last_observation: None,
    };
    let result = probe.run(&args);
    write_json(
        &args.out.join("run-result.json"),
        &json!({
            "completed_cycles":probe.completed,
            "error":result.as_ref().err().map(ToString::to_string),
            "shutdown_confirmed":false
        }),
    )?;
    // The external collector bounds startup and this blocking joined shutdown.
    let shutdown = runtime.shutdown();
    let report = json!({"status":if result.is_ok() && shutdown.is_ok() {"scoped_pass"} else {"failed"},
        "completed_cycles":probe.completed,"requested_cycles":args.cycles,
        "max_resume_observed_ms":probe.max_resume_ms,"max_observation_gap_ms":probe.max_observation_gap_ms,
        "error":result.as_ref().err().map(ToString::to_string),
        "shutdown_error":shutdown.as_ref().err().map(ToString::to_string)});
    write_json(&args.out.join("result.json"), &report)?;
    println!("{report}");
    shutdown?;
    result
}
