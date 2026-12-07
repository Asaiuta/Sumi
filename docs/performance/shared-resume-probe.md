# Shared-output pause/resume probe

`crates/sumi-application/examples/shared_resume_probe.rs` exercises the real embedded
application and default shared output without starting a GUI, HTTP listener or
changing the user's profile. It is an explicit device acceptance tool, not a
unit test or callback performance benchmark. It does not close the entire engine
reliability task.

## Build and runtime closure

```powershell
cargo clippy -p sumi-application --example shared_resume_probe --locked -- -D warnings
cargo build -p sumi-application --example shared_resume_probe --release --locked
pwsh -NoProfile -File scripts/stage-windows-runtime.ps1 `
  -Root target/release/examples/shared_resume_probe.exe -Profile release
```

## Prepare a local silent fixture

Reuse the existing generator from the repository root. The fixture directory must
not exist; its parent must exist. This produces 600 seconds of mono 48 kHz signed
16-bit PCM silence and local lyrics. No encoder or network source is needed.

```powershell
python -B -c "import sys; from pathlib import Path; sys.path.insert(0,'tools/performance/native'); from fixture import generate_silence; print(generate_silence(Path('resume-fixture'),600))"
```

This PCM fixture is deliberately separate from the pending FLAC/remote-source
matrix. The tool will play the supplied file through the real output device;
use the generated silence for unattended collection.

## Run

```text
shared_resume_probe OUT SILENT_WAV WINDOW_MIB CYCLES HOLD_MS [--paused-seek]
```

The output directory must not exist. Window size must be 64 or 128 MiB, cycles
1–1000, and hold duration 1–30000 ms. A fresh application profile is created under
OUT. Runtime defaults explicitly select shared output and V2 streaming with the
requested window. No environment variables or existing settings are changed.

Use the owning collector for acceptance runs. Direct invocation of the binary is
only a diagnostic interface: embedded startup/shutdown can block and require the
collector's independent process deadline.

```powershell
$probeSource = git rev-parse HEAD
python -B tools/performance/native/shared_resume.py `
  --binary target/release/examples/shared_resume_probe.exe `
  --audio resume-fixture/silence.wav --out resume-64 `
  --source-commit $probeSource --window-mib 64 --cycles 200 --hold-ms 100
```

Repeat with `--window-mib 128` and a fresh output directory. Add `--paused-seek`
for the out-of-window seek case. The collector freezes the binary, records source
identity and separately bounds startup (30 seconds), measurement (derived from the
requested cycle count) and joined shutdown (30 seconds). A deadline kills and
reaps only the owned child, preserves the failing phase, and cannot count as a
normal exit. Four process-level tests cover all three deadline phases and normal
exit: `python -B -m unittest discover -s tools/performance/native -p test_shared_resume.py`.

Use another fresh OUT for 2000/30000 ms holds or the 128 MiB seek case. Long-hold
matrices are intentionally explicit: 200 × 30 seconds alone exceeds 100 minutes.
Never run probes concurrently against the same host when interpreting timings.

## Evidence and failure criteria

The collector root contains `collector.json`, `process.log`, the frozen `bin/`,
and `timeout.json` if a deadline expired. The following probe files are under
its `run/` directory. Acceptance requires both the collector and probe to pass.

- `manifest.json`: executable, probe-source and audio SHA-256; exact parameters
  and coverage limitations. Record the production Git commit and compiler next
  to the manifest when collecting a campaign; the executable hash alone is not
  a source-build attestation.
- `samples.jsonl`: raw playback diagnostics bracketed by monotonic observation
  timestamps. Samples include the V2 identity, retained window, source seeks,
  heartbeat, stream generations, intentional-silence counters and output errors.
  Each completed cycle includes observed resume latency and counter deltas.
- `initial.json`: desired settings and confirmed V2/shared output at the start
  of the measurement interval. Startup is recorded separately from health deltas.
- `health.json`: final diagnostics and deltas after all requested cycles.
- `started.json` / `run-result.json`: lifecycle markers for the independent
  collector. The measurement result is flushed before potentially blocking joined
  shutdown; it alone never establishes a pass.
- `result.json`: scoped result, completed/requested cycles, maximum observed
  resume latency, maximum observation gap, failure and joined-shutdown result.

Resume requires both position and callback heartbeat to advance on a current,
running shared stream with an active V2 identity, before three seconds elapse.
The seek variant alternates 450 and 5 seconds while paused, requires the target
to be outside the recorded retained window, and confirms a new source-seek
request and application before resuming: same generation, increased epoch,
exact target origin, active identity and source request/applied counters each
increased by one. Source-seek serials are independent of the public window-seek
serials, so the latter cannot certify a source seek. A retained target is a
coverage failure, not a source seek pass.

A successful run also requires zero new underrun, DSP, whole-buffer shortfall and
streaming-shortfall counts, and no observation gap above 250 ms after startup.
Failures retain raw data; incomplete runs must not be reported as passing the
full requested cycle count. The real application owner is joined before the
terminal report is written.

The 50 ms interval is a target cadence plus diagnostics/service latency. These
numbers are state-observation timings, not hardware/DAC latency. Silence does not
prove audible quality, actual output sample contents, FLAC/HTTP behavior, forced
callback-death recovery, device switching, rapid paired seeks, consecutive track
changes or natural gapless handoff. Those remain independent acceptance cases.

## Recorded local-device subset — 2026-11-16

Production source was `d009a2909409208eaa946889ca19842731654cc4`; probe source
SHA-256 was `9ff4dfbb4c505e88b6656a754b611149dfa46d86d0e9711cbde81da3b50f6cd9`.
Frozen release EXE SHA-256 was
`28548e84168de3e87a74371d7c8abfe38f9c06a21c18fbd887284352cb122880`.
The 600-second PCM fixture SHA-256 was
`cae4fc6fb52c74d61c96e482a9893b35d791b92e53d242ab0c8fcf9a543dd6d6`.

| Window | Pause | Paused source seek | Cycles | Maximum resume observation |
| --- | --- | --- | --- | --- |
| 64 MiB | 100 ms | No | 200/200 | 84.9507 ms |
| 128 MiB | 100 ms | No | 200/200 | 68.4384 ms |
| 64 MiB | 100 ms | Alternating 450/5 s | 200/200 | 71.1004 ms |
| 128 MiB | 100 ms | Alternating 450/5 s | 200/200 | 69.2796 ms |

All four cases exited normally with joined shutdown, zero new health-error counts,
positive callback and position deltas in each cycle, and no observed stream-play
generation changes across resume. The maximum sample gap was 137.2257 ms. Raw
samples were independently read back to check exact cycle counts, source-seek
application evidence, hashes and terminal results.

The original issue was not reproduced in these scoped cases. FLAC/HTTP, 2/30 s
holds, rapid paired seeks, switched devices, forced callback death, continuous
track changes, natural handoff and listening remain open. This report neither
closes the engine reliability task nor changes the production watchdog policy.
