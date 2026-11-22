# Windows native performance fixtures

This suite launches the embedded GPUI measurement build with fresh data.
`--architecture sidecar` explicitly selects a frozen older desktop plus server. It
does not use Electron, your running player, your music library or upstream
provider accounts. Python is a benchmark dependency, not a product dependency.

## Run from the repository root

Use 64-bit Python 3.11 or newer on Windows:

```powershell
python -m pip install -r tools/performance/native/requirements.txt
python -m unittest discover -s tools/performance/native -p 'test_*.py' -v

# Explicit instrumentation; normal desktop builds omit this feature.
cargo build -p lyne-desktop-gpui --release --locked --features native-probe

# Short collection smoke test (not a performance acceptance run).
python tools/performance/native/run.py --architecture embedded --mode audio `
  --binary target/release/lyne-desktop-gpui.exe `
  --out tools/performance/output/native-smoke-001 `
  --seconds 5 --repeat 1 --input-trials 4 --require gpu input audio
```

Every output path must be new. Binaries are copied and SHA-256 checked before
launch, so another build cannot replace the executable being measured. The
runner saves its own source files, arguments, dependency versions and hashes.
Pass `--source-manifest path/to/build-manifest.json` to attach an existing
build-source record. A current checkout is not proof of an older binary's source.

### DSP cold-start regression

```powershell
python tools/performance/native/dsp_formats.py --server target/release/audio_server.exe `
  --out tools/performance/output/dsp-formats-001
```

Starts six fresh services (mono/stereo at 44.1/48/96 kHz), each followed by two
format transitions. Every case requires active callback/position progress and
zero reported steady-playback errors. DSP error deltas also cover the load and
first callbacks, before steady sampling. Exit 0 passes all 18 cases; 3 means a
health failure, 2 means incomplete collection. This needs a working output
device and uses generated silent PCM, without proving acoustic output quality.

### Presentation capture

Download the standalone official
[PresentMon 2.6.0 x64 executable](https://github.com/GameTechDev/PresentMon/releases/download/v2.6.0/PresentMon-2.6.0-x64.exe).
Expected SHA-256, verified against the release asset digest:

```text
b2a706bc6ad475749e3b7e3409263aa1e6906d45bdcf993f6dbc0f660188f1af
```

Use `Get-FileHash -Algorithm SHA256 <path>` to verify it. No installer is needed.
ETW requires an administrator token or suitable Performance Log Users rights.
If unavailable, the collector records the error and all other collectors still
run. It never elevates itself, changes group membership, or stops a global ETW
session. Every trace has its own `LynePerf-<uuid>` name. The suite preserves the
help output, exact command, log and exit status. Supported CSV semantics follow
the [versioned upstream schema](https://github.com/GameTechDev/PresentMon/blob/v2.6.0/README-ConsoleApplication.md#csv-columns).

```powershell
# Three 30-second windows per scene, six scenes with actual audio.
python tools/performance/native/run.py --architecture embedded --mode audio `
  --binary target/release/lyne-desktop-gpui.exe `
  --presentmon C:/Tools/PresentMon-2.6.0-x64.exe `
  --out tools/performance/output/native-full-001 `
  --seconds 30 --repeat 3 --input-trials 20 --require frames gpu input audio

# Ten-minute uninterrupted real lyric stress, including resource sampling.
python tools/performance/native/run.py --architecture embedded --mode audio `
  --binary target/release/lyne-desktop-gpui.exe `
  --presentmon C:/Tools/PresentMon-2.6.0-x64.exe `
  --scenarios playing-timed-full --seconds 600 --repeat 1 `
  --input-trials 0 --out tools/performance/output/native-soak-001

# Ten-minute real audio playback with ordinary LRC.
python tools/performance/native/run.py --mode audio `
  --binary target/release/lyne-desktop-gpui.exe `
  --scenarios playing-normal-full --seconds 600 --repeat 1 --input-trials 0 `
  --out tools/performance/output/native-audio-soak-001 --require audio
```

`--architecture embedded --mode audio` requires the explicit `native-probe`
build. An owned worker waits on named Windows events, calls typed services and
returns completed results through bounded files. It does not bind sockets, create
an audio child or fake playback. Request IDs and PID/event names are validated;
a timeout poisons the collector session. Normal builds reject the measurement CLI.

Both architectures' real mode scans two generated 48 kHz mono PCM16 tracks, one
with ordinary LRC and one with 1,000 lines of 51 timed YRC words. The collector
verifies the actual lyric response before measuring. Each trial resets position;
paused scenes remain explicit paused workloads, not callback-health proof.

For a frozen baseline, use `--architecture sidecar --server PATH --binary PATH`.
Only that architecture supports the older `--mode ui|all` synthetic clock fixture
(200 tracks, 32 covers). Never compare its fake audio clock with embedded playback.
No DSP/device preferences are modified to manufacture better results.

Six UI scenes: library paused/playing, minimized playing, full player paused,
full player with ordinary lyrics playing, full player with timed stress lyrics.
`--scenarios` selects a subset. Client area is 1280 × 800 logical pixels, with
actual physical dimensions, DPI, monitor and nominal refresh recorded. The
current wide-layout transport coordinates are validated by image calibration;
future layout changes must update the fixture if calibration fails.

Aggregate Private Bytes and private working set include all owned app processes.
The separately labelled sum of RSS can double-count shared pages. Paired runs
must match fixture hashes, output/configuration, client bounds, foreground state,
DPI and build profiles. Instrumented and production EXEs retain distinct hashes.

## Metrics and boundaries

| Metric | Evidence | Interpretation |
|---|---|---|
| CPU | Process CPU seconds / monotonic wall seconds × 100 | Per-process and total CPU seconds; include both baseline processes |
| RSS | Windows process working set, sampled every 0.5 s | Original 70 MiB target still uses RSS |
| Private working set | QueryWorkingSet Shared=0, before/after | Includes private copy-on-write pages; not MEM_PRIVATE region size |
| Private Bytes | Private committed bytes | Not resident RAM |
| Shareable working set | QueryWorkingSet Shared=1 | Not proof of pages shared with another live process; no exact PSS claim |
| Presentation | PresentMon per PID/swapchain CSV | p50/p95/p99/max, counts, present/display intervals and known outcomes |
| CPU busy proxy | PresentMon CPU frame/busy fields | Not instrumented GPUI layout, paint or shaping duration |
| GPU time | PresentMon GPU busy/elapsed fields when available | Busy and elapsed durations are different |
| GPU engines | PDH English per-process engine counters | Each engine/adapter kept separate; never sum into whole-GPU percent |
| GPU memory | PDH dedicated/shared process allocations | Not proven physical residency; separate from RSS |
| Input feedback | PostMessage to calibrated play/pause icon → PrintWindow capture | Injected-message-to-client-capture proxy, not physical input-to-photon |
| Audio stability | Real service diagnostic counter deltas | Underrun/silence/shortfall/recovery/error counts; confirms advancing playback and active callbacks |
| Audio commands | Request/response and state-poll brackets for pause/seek/play | Includes HTTP/polling; not DAC latency |
| Sustained memory | Samples, endpoint retained delta/slope and maxima | One run cannot prove absence of leaks |

All distributions use linear interpolation at `(n - 1) * percentile`. Missing,
NA and nonfinite samples are excluded from numeric quantiles, with valid counts
preserved. Zero remains a measured zero. PresentMon 2.6 renamed the QPC stamp to
`CPUStartQPCTimeInMs`, `DisplayLatency` to `MsUntilDisplayed`, and dropped
`DisplayedTime`; both the 2.6 `--qpc_time_ms` schema and the older column names
are accepted. A display outcome of `NA` means a
present was not displayed; blanks are unknown. Known outcome denominator includes
both displayed and not-displayed presents. Swapchains are never mixed. A p99
above one refresh budget does not establish a dropped-frame percentage.

The continuous cadence rule counts display intervals longer than 1.5 nominal
refresh periods **only** for declared timed-lyric playback. It is a diagnostic
gap count, not a universal pass/fail gate or physical dropped-frame count. Idle
and minimized rendering are intentionally sparse. `--require frames` evaluates
visible playing intervals, not paused/minimized intervals. The Windows mode
refresh is integer-valued, not a VRR measurement or exact fractional frequency.

Input feedback runs after resource measurements, because PrintWindow can force
rendering and adds capture overhead. Stable references at the same hover state
select only differing central icon pixels; ripple/background changes cannot
pass calibration alone. Each trial records injection and capture brackets,
capture duration, classification error and final service state. A failure or
timeout remains in the denominator. This is useful for regressions in command
feedback, but must not be quoted as physical input-to-display latency.

Real-audio runs exercise both the bottom transport bar and full-player controls.
Each surface also receives five rapid pause/seek/play bursts; every resulting
icon must match actual playing state. A failed burst or either incomplete input
surface makes required input coverage fail, even if the other surface passes.
Each surface also receives a real progress-rail click to quarter-track position,
verified against paused application state and a retained screenshot.

Real audio evidence is valid only when diagnostics show active matching output
streams, advancing positions and increasing callback activity. Counter resets
invalidate their delta; absent fields are unavailable, not zero. Diagnostics
are sampled at one-second intervals and can themselves cost time (the endpoint
also reads database/storage state). Callback execution/deadline histograms,
physical DAC/acoustic latency, GPUI layout/paint spans, draw calls and atlas
occupancy are **not collected** by this suite.

## Reports, interference and overhead

`report.md` is the brief inventory; `report.json` retains all scenario summaries.
Each scenario contains `samples.jsonl`, `audio.jsonl`, `summary.json`, and, when
ETW succeeds, `presents.csv`. Input retains per-capture observations and reference
images. Logs, exit records, binary copies and fixture sources remain in the run.
Failure still writes a report and exception trace. Normal UI close is attempted
before terminating an owned process; the owned service is terminated explicitly.

Host cargo/rustc/link/cl activity and available RAM are sampled alongside each
process sample. Any such build or available RAM below 2 GiB excludes that entire
interval from comparisons. The runner does not wait indefinitely, delete samples
or interrupt other sessions. A clean flag only means these sampled checks passed;
it does not prove that no other application, display overlay or brief interference
affected the run. Keep the window visible/unobscured for presentation testing.

Observer CPU, sampling intervals and collector duration are reported. PresentMon
runs separately; its total effect is not subtracted from results. Compare a
separate fresh run with `--no-gpu` and without `--presentmon` to estimate observer
effects under the same workload. Input capture is a separate perturbing phase.
Do not compare these results directly with older 3 × 5 s snapshots that had
different collectors, warmup, source, hardware load or scenario ordering.

Exit codes: `0` means the run finished and every explicitly required collector
has evidence; `1` is a runner/workload failure; `2` means missing required
collectors; optional `--enforce-audio-health` exits `3` for positive audio error
deltas or unverifiable audio health. The audio `health` object always reports
these anomalies, even without enforcement. A completed run is not a performance-budget pass. `--require` checks
availability, not numerical thresholds. Inspect all `coverage` and per-metric
status fields even when no collectors were required.

## Cache settings acceptance on Windows

Use a fresh receipt and output directory for each invocation. The installed reference
uses a private Windows desktop and a temporary user profile under the output directory.
Use the `native-probe` build for native captures on the same kind of private desktop.
It launches with `--probe-no-activate`, checks the readiness receipt, and tolerates the
missing shell tray on the private desktop. Both collectors use fresh profiles.

```powershell
$tools = 'tools/performance/native'
$out = 'tools/performance/output/cache-001'
$python = (Get-Command python.exe).Source
& $python "$tools/isolated_desktop.py" --receipt "$out/reference.json" -- $python "$tools/cache_usage.py" reference --binary 'F:/Splayer-Next/SPlayer-Next.exe' --out "$out/reference"
if ($LASTEXITCODE) { throw 'Reference capture failed' }
& $python "$tools/isolated_desktop.py" --receipt "$out/native.json" -- $python "$tools/cache_usage.py" native --binary $probeBinary --out "$out/native"
if ($LASTEXITCODE) { throw 'Native capture failed' }
& $python apps/desktop-gpui/scripts/compare-images.py "$out/reference/usage.png" "$out/native/usage.png" "$out/comparison"
```

Set `$probeBinary` to the measurement executable with its runtime DLLs alongside it.
The reference collector additionally uses Python `playwright` (tested with 1.58.0) over
the owned Electron loopback debugger. The native collector uses `rapidocr-onnxruntime`
(tested with 1.2.3). Both use the base native fixture dependencies.

Check both outer receipts for `status=completed` before comparing captures. The runner
keeps stdout/stderr in `<receipt>.log`, records the collector exit, samples foreground
ownership, and reaps the Windows job on failure or timeout. It gives helpers two seconds
to exit after the collector finishes. The PNG comparison reports pixel differences.

## Development checks

```powershell
python -m unittest discover -s tools/performance/native -p 'test_*.py' -v
python -m compileall -q tools/performance/native
# Optional: pip install ruff==0.14.4
python -m ruff check tools/performance/native
python -m ruff format --check tools/performance/native
```

Metric reductions/auth/lifecycle tests require no running app or upstream access.
Actual collection requires a desktop session and, for audio, an output device.
Keep generated artifacts in ignored `tools/performance/output/` directories.
