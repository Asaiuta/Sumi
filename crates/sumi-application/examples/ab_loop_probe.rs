//! Explicit, silent-fixture real-output AB loop probe. The external collector
//! must bound startup, measurement and joined shutdown for this process.
//! Usage: ab_loop_probe OUT SOURCE A B WINDOW_MIB LAPS resident|source
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    error::Error,
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::Path,
    thread,
    time::{Duration, Instant},
};
use sumi_application::application::{
    AppOptions, AppRuntime, AppServices,
    diagnostics::{DecodedMemoryLedgerDiagnostics, PlaybackDiagnostics},
    jobs::Ticket,
    playback::{AbLoopAction, AbLoopMode, LoadTrack, PlaybackSnapshot},
};
type Result<T> = std::result::Result<T, Box<dyn Error>>;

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

struct Sample {
    state: PlaybackSnapshot,
    diagnostics: PlaybackDiagnostics,
    ledger: DecodedMemoryLedgerDiagnostics,
}

impl Sample {
    fn active_window_bytes(&self) -> usize {
        self.ledger
            .reserved_by_owner
            .iter()
            .filter(|entry| entry.owner == "active window")
            .map(|entry| entry.reserved_bytes)
            .sum()
    }
}

struct Probe {
    services: AppServices,
    wait: tokio::runtime::Runtime,
    samples: BufWriter<File>,
    start: Instant,
    laps: usize,
    max_gap_ms: f64,
    last_sample: Option<Instant>,
}

impl Probe {
    fn ticket<T>(&self, ticket: Ticket<T>) -> Result<T> {
        Ok(self.wait.block_on(async {
            tokio::time::timeout(Duration::from_secs(15), ticket.result()).await
        })??)
    }

    fn sample(&mut self, phase: &str) -> Result<Sample> {
        let state = self.ticket(self.services.playback().snapshot()?)?;
        let diagnostic = self.ticket(self.services.diagnostics().snapshot()?)?;
        let now = Instant::now();
        if let Some(previous) = self.last_sample.replace(now) {
            self.max_gap_ms = self
                .max_gap_ms
                .max(now.duration_since(previous).as_secs_f64() * 1000.0);
        }
        serde_json::to_writer(
            &mut self.samples,
            &json!({
                "phase":phase,"elapsed_secs":self.start.elapsed().as_secs_f64(),
                "laps":self.laps,"state":state,"playback":diagnostic.playback,
                "memory":diagnostic.process.memory,"ledger":diagnostic.decode.memory_ledger
            }),
        )?;
        self.samples.write_all(b"\n")?;
        self.samples.flush()?;
        if diagnostic.playback.has_load_error {
            return Err(format!("load error in {phase}").into());
        }
        if let Some(error) = &state.ab_loop.error {
            return Err(error.clone().into());
        }
        Ok(Sample {
            state,
            diagnostics: diagnostic.playback,
            ledger: diagnostic.decode.memory_ledger,
        })
    }

    fn until(
        &mut self,
        phase: &str,
        seconds: f64,
        check: impl Fn(&Sample) -> bool,
    ) -> Result<Sample> {
        let deadline = Instant::now() + Duration::from_secs_f64(seconds);
        loop {
            let sample = self.sample(phase)?;
            if check(&sample) {
                return Ok(sample);
            }
            if Instant::now() >= deadline {
                return Err(format!("timeout in {phase}").into());
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn update(&self, generation: u64, action: AbLoopAction) -> Result<PlaybackSnapshot> {
        self.ticket(
            self.services
                .playback()
                .update_ab_loop(generation, action)?,
        )
    }

    fn run(
        &mut self,
        out: &Path,
        source: &str,
        a: f64,
        b: f64,
        laps: usize,
        mode: AbLoopMode,
    ) -> Result<()> {
        let source_key = if source.starts_with("http://127.0.0.1:") {
            let source_key = "owned-ab-http-fixture".to_string();
            let base_url = reqwest::Url::parse(source)?.join(".")?.to_string();
            self.ticket(self.services.webdav().save(
                sumi_application::application::webdav::SaveSource {
                    source_key: source_key.clone(),
                    display_name: Some("Owned AB HTTP fixture".into()),
                    base_url,
                    username: None,
                    password: None,
                    make_default: false,
                },
            )?)?;
            Some(source_key)
        } else {
            None
        };
        self.ticket(self.services.playback().load(LoadTrack {
            path: source.into(),
            source_key,
            autoplay: true,
        })?)?;
        let initial = self.until("startup", 25.0, |s| {
            ready(&s.diagnostics) && s.state.current_time > 0.0
        })?;
        let generation = initial.state.ab_loop.generation;
        let baseline_reserved = initial.active_window_bytes();
        let baseline_bytes = initial
            .diagnostics
            .windowed_streaming
            .as_ref()
            .ok_or("expected windowed streaming")?
            .payload_bytes;
        self.ticket(self.services.playback().pause()?)?;
        self.update(generation, AbLoopAction::SetA(a))?;
        self.update(generation, AbLoopAction::SetB(b))?;
        let enabled = self.update(generation, AbLoopAction::SetEnabled(true))?;
        if !enabled.ab_loop.enabled {
            return Err("AB admission did not enable loop".into());
        }
        self.ticket(self.services.playback().play()?)?;
        // Initialization may deliberately source-seek once to resize/refill at A.
        // Establish health after that adoption, not before a documented transition.
        let prepared = self.until("prepare", 25.0, |s| {
            ready(&s.diagnostics)
                && s.state.current_time >= a
                && s.state.current_time < b
                && s.diagnostics
                    .windowed_streaming
                    .as_ref()
                    .is_some_and(|v| v.active && v.source_seek_applied >= 1)
        })?;
        let source_seeks = prepared
            .diagnostics
            .windowed_streaming
            .as_ref()
            .ok_or("expected windowed streaming")?
            .source_seek_applied;
        let initial_health = health(&prepared.diagnostics);
        let initial_callback = prepared.diagnostics.output_callback_activity_count;
        let mut previous = prepared;
        let mut max_window_bytes = baseline_bytes;
        let deadline =
            Instant::now() + Duration::from_secs_f64((b - a + 10.0) * laps as f64 + 30.0);
        self.max_gap_ms = 0.0;
        self.last_sample = None;
        while self.laps < laps {
            thread::sleep(Duration::from_millis(50));
            let current = self.sample("loop")?;
            if !current.state.ab_loop.enabled || current.state.ab_loop.generation != generation {
                return Err("AB loop disabled or changed track during measurement".into());
            }
            let v2 = current
                .diagnostics
                .windowed_streaming
                .as_ref()
                .ok_or("windowed streaming session disappeared")?;
            max_window_bytes = max_window_bytes.max(v2.payload_bytes);
            if current.state.current_time + (b - a) / 2.0 < previous.state.current_time
                && previous.state.current_time >= b - 0.5
                && current.state.current_time >= a - 0.1
                && current.state.seek_revision > previous.state.seek_revision
            {
                self.laps += 1;
                if current.state.ab_loop.mode != mode {
                    return Err(format!(
                        "lap {} used {:?}, expected {mode:?}",
                        self.laps, current.state.ab_loop.mode
                    )
                    .into());
                }
            }
            if Instant::now() >= deadline {
                return Err("AB laps deadline exceeded".into());
            }
            previous = current;
        }
        let final_source_seeks = previous
            .diagnostics
            .windowed_streaming
            .as_ref()
            .ok_or("expected windowed streaming")?
            .source_seek_applied;
        let final_health = health(&previous.diagnostics);
        let deltas: Vec<_> = initial_health
            .iter()
            .zip(final_health.iter())
            .map(|(a, b)| b.checked_sub(*a))
            .collect();
        write_json(
            &out.join("loop-health.json"),
            &json!({
                "initial":initial_health,"final":final_health,"deltas":deltas,
                "source_seeks_before":source_seeks,"source_seeks_after":final_source_seeks,
                "baseline_window_bytes":baseline_bytes,"loop_window_bytes":max_window_bytes,
                "baseline_active_window_reserved_bytes":baseline_reserved,
                "final_ledger":previous.ledger,
                "final_state":previous.state,"final_playback":previous.diagnostics,
                "max_observation_gap_ms":self.max_gap_ms
            }),
        )?;
        if mode == AbLoopMode::Resident
            && (deltas.iter().any(|v| *v != Some(0)) || final_source_seeks != source_seeks)
        {
            return Err("resident loops added output errors or source seeks".into());
        }
        if mode == AbLoopMode::SourceSeek && final_source_seeks < source_seeks + laps as u64 {
            return Err("source fallback laps lack source-seek completion evidence".into());
        }
        if previous.diagnostics.output_callback_activity_count <= initial_callback
            || self.max_gap_ms > 500.0
        {
            return Err("callback progress or observation cadence failed".into());
        }
        self.update(generation, AbLoopAction::SetEnabled(false))?;
        let disabled = self.until("disable", 15.0, |s| {
            ready(&s.diagnostics)
                && !s.state.ab_loop.enabled
                && s.active_window_bytes() <= baseline_reserved
                && s.diagnostics
                    .windowed_streaming
                    .as_ref()
                    .is_some_and(|v| v.payload_bytes <= baseline_bytes)
        })?;
        write_json(
            &out.join("disabled.json"),
            &json!({"state":disabled.state,"playback":disabled.diagnostics,"ledger":disabled.ledger}),
        )?;
        self.ticket(self.services.playback().stop()?)?;
        Ok(())
    }
}

fn health(value: &PlaybackDiagnostics) -> [u64; 3] {
    [
        value.underrun_count,
        value.dsp_stage_error_count,
        value.streaming_output_shortfall_count,
    ]
}

fn ready(value: &PlaybackDiagnostics) -> bool {
    value.is_playing
        && !value.is_loading
        && !value.has_load_error
        && value.active_stream_running
        && value.active_stream_matches_current
        && !value.active_stream_exclusive_mode
        && value.windowed_streaming.as_ref().is_some_and(|v| v.active)
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 7 {
        return Err("usage: ab_loop_probe OUT SOURCE A B WINDOW_MIB LAPS resident|source".into());
    }
    let out = Path::new(&args[0]);
    let (a, b, window, laps) = (
        args[2].parse::<f64>()?,
        args[3].parse::<f64>()?,
        args[4].parse::<u64>()?,
        args[5].parse::<usize>()?,
    );
    let mode = match args[6].as_str() {
        "resident" => AbLoopMode::Resident,
        "source" => AbLoopMode::SourceSeek,
        _ => return Err("invalid expected mode".into()),
    };
    if !a.is_finite()
        || !b.is_finite()
        || a < 0.0
        || b <= a
        || b - a < 1.0
        || !(1..=10).contains(&laps)
        || !(1..=128).contains(&window)
    {
        return Err("expected finite nonnegative A, B-A >=1s, 1..10 laps, 1..128 MiB".into());
    }
    fs::create_dir(out)?;
    write_json(
        &out.join("manifest.json"),
        &json!({
            "binary_sha256":sha(&std::env::current_exe()?)?,
            "probe_source_sha256":format!("{:x}",Sha256::digest(include_bytes!("ab_loop_probe.rs"))),
            "source":args[1],"a":a,"b":b,"window_mib":window,"laps":laps,"expected_mode":mode,
            "limitations":["silent PCM fixture is not listening acceptance","50ms control/diagnostic observations are not DAC latency","single-window payload limit is not total process RSS ceiling"]
        }),
    )?;
    let mut options = AppOptions::in_directory(out.join("profile"));
    options.engine_defaults.exclusive_mode = false;
    options.engine_defaults.streaming_pcm_window_limit_mib = window;
    let (runtime, services) = AppRuntime::start(options)?;
    write_json(&out.join("started.json"), &json!({"started":true}))?;
    let mut probe = Probe {
        services,
        wait: tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?,
        samples: BufWriter::new(
            File::options()
                .write(true)
                .create_new(true)
                .open(out.join("samples.jsonl"))?,
        ),
        start: Instant::now(),
        laps: 0,
        max_gap_ms: 0.0,
        last_sample: None,
    };
    let result = probe.run(out, &args[1], a, b, laps, mode);
    write_json(
        &out.join("run-result.json"),
        &json!({"laps":probe.laps,"error":result.as_ref().err().map(ToString::to_string)}),
    )?;
    let shutdown = runtime.shutdown();
    let report = json!({"status":if result.is_ok() && shutdown.is_ok() {"scoped_pass"} else {"failed"},
        "laps":probe.laps,"requested_laps":laps,"error":result.as_ref().err().map(ToString::to_string),
        "shutdown_error":shutdown.as_ref().err().map(ToString::to_string)});
    write_json(&out.join("result.json"), &report)?;
    println!("{report}");
    shutdown?;
    result
}
