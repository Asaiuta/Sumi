# Windows desktop and audio measurements

This suite launches the embedded GPUI measurement build with fresh data. Default
workloads do not use Electron, a running player, a user's music library or upstream
provider accounts. The optional `--library-root` scan only reads the explicitly
provided local directory. Python is a benchmark dependency, not a product
dependency.

## Run from the repository root

Use 64-bit Python 3.11 or newer on Windows:

```powershell
python -m pip install -r tools/performance/native/requirements.txt ruff==0.14.4
pwsh -NoProfile -File tools/performance/run.ps1 validate

# Explicit instrumentation; normal desktop builds omit this feature.
pwsh -NoProfile -File scripts/cargo.ps1 build -p sumi-desktop-gpui --release --locked --features native-probe

# Short collection smoke test (not a performance acceptance run).
python tools/performance/native/run.py --mode audio `
  --binary target/release/sumi-desktop-gpui.exe `
  --out tools/performance/output/native-smoke-001 `
  --seconds 5 --repeat 1 --input-trials 4 --require gpu input audio
```

Every output path must be new. Binaries are copied and SHA-256 checked before
launch, so another build cannot replace the executable being measured. The
runner saves its own source files, arguments, dependency versions and hashes.
Pass `--source-manifest path/to/build-manifest.json` to attach an existing
build-source record. A current checkout is not proof of an older binary's source.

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
session. Every trace has its own `SumiPerf-<uuid>` name. The suite preserves the
help output, exact command, log and exit status. Supported CSV semantics follow
the [versioned upstream schema](https://github.com/GameTechDev/PresentMon/blob/v2.6.0/README-ConsoleApplication.md#csv-columns).

```powershell
# Three 30-second windows per scene, six scenes with actual audio.
python tools/performance/native/run.py --mode audio `
  --binary target/release/sumi-desktop-gpui.exe `
  --presentmon C:/Tools/PresentMon-2.6.0-x64.exe `
  --out tools/performance/output/native-full-001 `
  --seconds 30 --repeat 3 --input-trials 20 --require frames gpu input audio

# Ten-minute uninterrupted real lyric stress, including resource sampling.
python tools/performance/native/run.py --mode audio `
  --binary target/release/sumi-desktop-gpui.exe `
  --presentmon C:/Tools/PresentMon-2.6.0-x64.exe `
  --scenarios playing-timed-full --seconds 600 --repeat 1 `
  --input-trials 0 --out tools/performance/output/native-soak-001

# Ten-minute real audio playback with ordinary LRC.
python tools/performance/native/run.py --mode audio `
  --binary target/release/sumi-desktop-gpui.exe `
  --scenarios playing-normal-full --seconds 600 --repeat 1 --input-trials 0 `
  --out tools/performance/output/native-audio-soak-001 --require audio

# Six isolated GPUI processes and 18 source-rate/channel transitions.
python tools/performance/native/run.py --mode dsp-format-matrix `
  --binary target/release/sumi-desktop-gpui.exe `
  --out tools/performance/output/native-dsp-formats-001 `
  --seconds 2 --require dsp_formats
```

`--mode audio` requires the explicit `native-probe` build. An owned worker waits
on named Windows events, calls typed services and
returns completed results through bounded files. It does not bind sockets, create
an audio child or fake playback. Request IDs and PID/event names are validated;
a timeout poisons the collector session. Normal builds reject the measurement CLI.

The real mode scans two generated 48 kHz mono PCM16 tracks, one with ordinary LRC
and one with 1,000 lines of 51 timed YRC words. The collector verifies the actual
lyric response before measuring. Each trial resets position; paused scenes remain
explicit paused workloads, not callback-health proof. No DSP/device preferences
are modified to manufacture better results.

The DSP format mode creates six generated PCM16 WAV fixtures at 44.1, 48 and
96 kHz in mono and stereo. Each of the six base-format cases starts a fresh GPUI
process and data profile, then measures the initial format, a rate/channel change
and a return to the initial format. It records the active source format, callback
health and DSP error deltas. Its subject is the embedded GPUI whole application,
so its numbers are not comparable to the retired `audio_server` format matrix.
Silent samples establish callback/DSP health, not audible output or DAC latency.

To opt into scanning an existing local library, provide its root explicitly. The
runner uses a separate fresh GPUI profile for this scan, records elapsed time,
aggregate scan/catalog counts, the GPUI process CPU delta and sampled working-set
values, then removes that profile, its logs and probe exchange. CPU/RSS describe
the whole GPUI process, including idle UI work. The JSON report omits the selected
path, track names and metadata.

```powershell
python tools/performance/native/run.py --mode audio `
  --binary target/release/sumi-desktop-gpui.exe `
  --library-root D:/Music --library-scan-timeout 900 `
  --scenarios playing-library --seconds 5 --repeat 1 --input-trials 0 `
  --out tools/performance/output/native-library-scan-001
```

If the private scan profile cannot be removed, the run fails and marks its output
as unsafe to share. A failed scan records only the failure type, never the private
application error text.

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
| Audio stability | Embedded application diagnostic counter deltas | Underrun/silence/shortfall/recovery/error counts; confirms advancing playback and active callbacks |
| Audio commands | Typed command receipts and state-poll brackets for pause/seek/play | Not DAC latency |
| Library scan | Typed scan task completion, scanned/indexed/removed counts, process CPU delta and sampled RSS | Whole GPUI process measure; not directly comparable with the retired service process |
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
capture duration, classification error and final application state. A failure or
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
before terminating an owned process. Retain the actual exit and any forced
cleanup separately.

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

Tray focus, second-instance restore, and normal Quit can require an owned window
on the interactive desktop. For those explicitly announced runs, use
`isolated_desktop.py --foreground --receipt <fresh-receipt.json> -- <collector>`.
This mode records `mode=foreground`, sets `CODEX_ACCEPTANCE_FOREGROUND=1`, permits
owned foreground windows, and rejects input-desktop changes. It retains the
timeout, kill-on-close job, orphan checks and foreground history. It is mutually
exclusive with `--background`; default isolation and background mode still reject
owned foreground activation. Directed window messages and PrintWindow captures
prove bounded behavior, not physical input or Explorer hit testing.

## AudioPlayer GPUI visual matrix

`gpui_visual_probe.py list` maps every scene in
`splayer_visual_scenarios.json` to a GPUI page or an explicit unsupported entry.
It also lists GPUI-only local details, media sources, queue and full player.
`capture` launches an isolated GPUI process with a fresh data directory and a
local fixture matching the reference's nine tracks, three artists and four albums.
Before capture it checks the actual route, account state, selected settings
category, dialog state or owned desktop-lyrics HWND. Captures require three
settled frames. `manifest.json` records those checks, reference readiness labels,
fixture and source hashes, unsupported reasons, client dimensions, screenshots
and the owned process exit. Provider traffic uses an unreachable loopback proxy
with proxy bypass disabled. Network-backed pages can therefore show their offline
error state, which the manifest keeps separate from a populated reference state.

Build the explicitly instrumented executable through the repository Cargo
wrapper, then run the probe from the repository root:

```powershell
pwsh -NoProfile -File scripts/cargo.ps1 build -p sumi-desktop-gpui --release --locked --features native-probe
python tools/performance/native/gpui_visual_probe.py list
python tools/performance/native/gpui_visual_probe.py capture `
  --binary target/release/sumi-desktop-gpui.exe `
  --out tools/performance/output/gpui-visual-001
```

Use reference scene IDs such as `home library settings-general` to capture a
subset, or pass `--width` and `--height` to compare another supported viewport.
Every output directory must be new and remain inside AudioPlayer. The probe uses
the owned native-probe command channel and a no-activate window. Unsupported
reference scenes remain visible in the manifest without fabricated screenshots.
Captured images document the current GPUI state and do not by themselves establish
visual parity.

For transition middle frames, run the dedicated capture with
an already-built `native-probe` executable:

```powershell
python tools/performance/native/transition_capture.py capture `
  --binary target/release/sumi-desktop-gpui.exe `
  --out .tmp/shared-cover-transition-001
```

It uses the local artist-albums and album-detail fixtures in both directions and
the Classic/Apple full-player open/close surfaces. The default twelve-scenario
matrix covers seamless+zoom, zoom-only, reduced motion and disabled transitions
on those three surfaces. Route frames sample the 260 ms shared-cover interval
at 0/35/70/105/140/175/210/245/290 ms after each action acknowledgement.
Player captures continue at 360/420/500/550 ms to cover the full-player surface.
Pass `--scenarios route-shared-zoom` for the focused route sequence or select any
scenario IDs shown by `capture --help`.
The manifest retains actual capture offsets, sampled GPUI animation elapsed time,
route inspections, binary/source and fixture hashes, viewport, process tree and
exit status. Frame capture and route inspection perturb this short animation.
Route zoom checks use each frame's GPUI elapsed time and leaving/entering phase.
Shared-cover sampling continues through target wait and animation completion,
within the one-second target deadline. Action acknowledgement offsets describe
capture timing and do not define the animation start. Full-player Presence
samples retain their observed phase, progress and elapsed time, so each player
phase verifies its 500 ms entry or exit reaches the expected terminal state.
When the shell clears a completed shared-cover overlay before Inspect, the
collector derives elapsed motion from the route or Presence clock and the
recorded target-wait interval, and stores that derived value on the frame.
Output must be a new directory under `.tmp`.

## SPlayer-Next visual matrix

`splayer_visual_probe.py list` prints the built-in scene catalog. It covers the
main routes, 14 settings categories, account and upload dialogs, and lyric
surfaces. Additional JSON catalogs can add local scenes with route paths,
account constraints and locator actions. `capture` writes a fresh directory
containing screenshots and `manifest.json`, including status, URL, viewport,
DPI where available, source hashes, blocked requests and page errors.

Renderer mode runs an extracted SPlayer-Next renderer with a supplied preload
fixture and local sample data. It captures signed-out and signed-in states
without logging in to a real provider. The fixture seeds a local music library,
play history, playlists, downloads, cloud storage, streaming media, artwork and
lyrics, local window settings and sample contributor profiles for the About
page. The lyric windows use their normal desktop dimensions and display seeded
two-line playback. The contributor request uses a deterministic local response.
Other requests outside the renderer origin are blocked.

Before saving each image, the probe checks the app shell, the scene's visible
content, fixture IPC activity, loaded fonts and decoded images. It then requires
three identical consecutive frames. A scene that misses a check is recorded as
failed and has no screenshot.

For the renderer artifacts currently kept in this checkout:

```powershell
$pythonExe = 'D:\conda3\python.exe'
$pythonTools = 'tmp\download-manager-20261120\python-tools'
$rendererDir = 'tmp\daily-completion-20261119\reference-renderer'
$browserExe = 'tmp\download-manager-20261120\browser-runtime\chrome-headless-shell-win64\chrome-headless-shell.exe'
$tempDir = '.tmp\splayer-visual-probe-temp'
New-Item -ItemType Directory -Force -Path $tempDir | Out-Null
$env:PYTHONPATH = $pythonTools
$env:TEMP = $tempDir
$env:TMP = $tempDir
$outDir = 'tools\performance\output\splayer-visual-002'
& $pythonExe 'tools\performance\native\splayer_visual_probe.py' capture `
  --mode renderer `
  --renderer $rendererDir `
  --browser $browserExe `
  --fixture (Join-Path $rendererDir 'fixture.js') `
  --account both `
  --timeout 15 `
  --out $outDir
if ($LASTEXITCODE) { throw 'SPlayer-Next renderer capture failed' }
```

The installed mode uses a fresh profile and the isolated desktop. Pass an
SPlayer-Next executable stored on the project drive:

```powershell
$binary = 'D:\AI\SPlayer-Next\path\to\SPlayer-Next.exe'
$outDir = 'tools\performance\output\splayer-visual-installed-001'
$receipt = 'tools\performance\output\splayer-visual-installed-001-receipt.json'
& $pythonExe 'tools\performance\native\isolated_desktop.py' `
  --receipt $receipt -- `
  $pythonExe 'tools\performance\native\splayer_visual_probe.py' capture `
    --mode installed --binary $binary --out $outDir
if ($LASTEXITCODE) { throw 'SPlayer-Next installed capture failed' }
```

This captures the signed-out runtime without using a user's profile. For a
visible installed window that has been signed in manually,
`capture-window --hwnd 0x... --binary <exe> --account signed-in --out
<fresh-directory>` saves its client area and records that the account state was
supplied by the operator. `capture-window` requires the Windows dependencies
listed by `requirements.txt`.

`manifest.json` keeps `captured`, `failed`, `unavailable`, `manual` and
`not_applicable` outcomes explicit. It records fixture and renderer hashes,
probe and fixture hashes, scene readiness and image hashes. Check these results
before using captures.
Installed captures use a clean local profile and do not have the renderer's
sample-data fixture. Use renderer mode for repeatable populated screenshots.
Use `compare-images.py` for pixel comparisons against another capture.

## Local lyric library acceptance

`local_lyrics.py` creates its own single-track WAV/sidecar corpus so changes to
the general visual fixture cannot change lyric matching identities. Run it through
`isolated_desktop.py` with a frozen native-probe binary and a fresh `--out` path:

```powershell
python tools/performance/native/isolated_desktop.py --receipt <fresh-receipt.json> --timeout 360 -- `
  python tools/performance/native/local_lyrics.py --binary <frozen-probe.exe> `
  --out <fresh-output> --mode Light --preferences-template <owned-complete-preferences.json>
```

Repeat with `--mode Dark` and separate output/receipt paths. The preferences
template must be a complete document emitted by the tested application version
in an owned fixture profile. Partial JSON is rejected by the current schema and
would silently invalidate the intended language/theme setup after the logged
load error. The collector records the template hash, resets lyric directories and
offsets, and writes a separate profile. Never use a user's running profile.

The stages verify folder selection, precedence, live refresh, artwork stability,
format display and restart persistence. Idle counters are observations; CPU/RSS
samples collected alongside other workloads do not establish performance budgets.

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

### Probe code ownership

View observation and offline fixtures are feature-gated `probe.rs` child adapters;
product views expose no test-only mutation methods. Bootstrap/action dispatch and
observational render counters are the only executable hooks in product modules.
The visual manifest includes all native Rust sources, including those adapters.
Normal builds reject probe arguments. `Inspect` remains read-only, and fixture
captures still require isolated data and blocked upstream traffic. Native tray
registration now checks shell availability and retries on `TaskbarCreated`, without
`CODEX_ACCEPTANCE_DESKTOP` handling inside platform installation.
