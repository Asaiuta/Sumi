# Native performance fixtures

## 1. Scope / Trigger

Use `tools/performance/native/` for Windows GPUI process measurements and owned
real-audio validation. It is optional tooling, not a runtime dependency. Read
this contract when changing collectors, workload definitions or reports.

## 2. Signatures

```text
python tools/performance/native/run.py --mode audio --binary PATH
  [--presentmon PATH] --out FRESH_DIRECTORY
  [--seconds 30] [--repeat 3] [--interval .5] [--input-trials 20]
  [--soak-seconds 600] [--require frames gpu input audio]
  [--enforce-audio-health] [--no-gpu] [--source-manifest PATH]
```

Exit 0 means successful collection of explicitly required metrics, not budget
acceptance. Exit 1 is a workload/runner error; 2 is unavailable required metrics;
3 is the opt-in audio health gate. Missing platform capabilities stay explicit.

## 3. Contracts

- Fresh directories and owned child process handles only. Freeze binary copies
  and SHA-256 hashes before launching; preserve collector sources/raw samples.
  Inherited source manifests are provenance attachments, not automatically
  verified assertions about an executable. Do not infer source identity from
  the current dirty checkout.
- Prefer separate Cargo target directories for frozen baseline and candidate.
  Different packages with the same binary name can overwrite the un-hashed
  `release/deps/<name>.exe` as well as the root output; a successful fresh Cargo
  invocation may still reuse that collision. If disk limits force serial cache
  reuse, preserve independent binaries, verify hashes, and restore both owned
  colliding outputs through a real rebuild before exposing developer artifacts.
- Collection measures the embedded GPUI desktop and requires the explicit
  non-default `native-probe` build.
  The owned worker waits on named kernel events; JSON files carry bounded requests
  and completed responses with validated IDs. There is no socket or fake player.
  Normal builds reject probe arguments. GPUI uses the `SumiProbe` event prefix and
  reads `SUMI_DATA_DIR`; set that variable to a fresh directory inside the project
  for every native-probe process. Do not attach to an existing user profile.
- Visual requests pass through the feature-gated UI action, with a reply after
  the main-window update. Use `Inspect` to wait for settled rendering or route
  content. Validate settings category indices before opening a category and
  discard pending replies on timeout or send failure. Both visual collectors use
  `project_paths.py` for drive checks and fresh in-project output directories.
- For cache UI fixtures, `isolated_desktop.py`
  starts the collector suspended with Win32 `STARTUPINFO.lpDesktop`, attaches it
  to a kill-on-close job, then resumes it. An attribute assigned to Python's
  `subprocess.STARTUPINFO` did not select the desktop on the tested interpreter.
  The native host defers tray registration when the desktop has no shell;
  TaskbarCreated retries it. Monitored `--background` with a no-activate probe
  remains available. The installed Electron reference can use the inactive desktop.
  Each mode samples foreground ownership and requires an empty job after exit.
  See `tools/performance/native/README.md` for commands and dependencies.
- Explicit interactive lifecycle acceptance may use `isolated_desktop.py
  --foreground` after announcing the short owned foreground run. It records the
  mode and foreground history, permits owned foreground activation, and rejects
  input-desktop changes. Timeout, kill-on-close job and orphan checks still apply.
  It is mutually exclusive with `--background`; background/default collectors
  retain their existing foreground rejection. This mode does not turn directed
  HWND messages or PrintWindow captures into physical-input or Explorer proof.
- Background functional capture may opt into `--probe-no-activate` together with
  `--native-probe <fresh-directory>`. Native-probe builds parse these arguments
  before instance admission; normal builds reject all measurement arguments.
  The option sets initial window `focus=false`, skips application activation and
  suppresses an activating startup-error MessageBox. Its ready receipt records
  `no_activate=true`. It only controls a new instance: collectors must create a
  fresh `SUMI_DATA_DIR` because existing-instance admission can still wake a primary.
- A background collector must not call global input/cursor/foreground activation
  APIs or reuse the restoring `NativeWindow.__init__`. Reuse capture alone, resize
  with NOACTIVATE/NOZORDER, and bind owned-HWND messages to current PID, geometry,
  executable hash and a reviewed capture. Record foreground before/after actions;
  stop if the owned child becomes foreground during startup or a command that
  began in the background. Idle user window selection is permitted and recorded
  without inferring its cause. Commands beginning with an already selected owned
  window prove targeted function only, not continuous background residence.
  These messages and PrintWindow prove bounded functional rendering only, not
  physical hit testing, focus recovery, compositor visibility or reference parity.
  GPUI itself can use pointer capture/cursor styling while processing messages;
  the collector restriction is not a claim that its entire dependency graph
  never invokes those APIs.

- Playback runtime and control fixtures use generated PCM16 silence plus plain LRC
  and word-timed YRC through the embedded application's typed service channel.
  Record the GPUI process and any collector overhead separately. Request normal
  UI shutdown through native-probe Quit and await the owned process. If graceful
  shutdown fails, terminate only that owned child and retain exit records.
- PresentMon uses UUID session names and QPC milliseconds. No automatic UAC,
  group-membership changes, global/default ETW session stops, or dropped-row
  exclusion. DisplayedTime=NA is a not-displayed present; blank is unknown.
  Preserve PID/swapchain boundaries and known outcome denominators.
- CPU busy fields are presentation proxies, not instrumented GPUI layout/paint.
  Integer mode refresh is nominal, not measured VRR. Apply the declared 1.5
  refresh-period gap diagnostic only to continuous timed lyrics; idle/minimized
  non-rendering is not dropped frames.
- Query an owned window's monitor with
  `MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)` before `GetMonitorInfo`,
  including while minimized/offscreen. Retain DPI, bounds, device and refresh
  metadata; a successful fallback does not make trials across a display-mode
  change comparable.
- For before/after UI comparisons, match foreground/occlusion state and cursor
  location as well as client bounds. Sample those states during an interval;
  an interval-start display snapshot alone cannot rule out later changes.
  `comparison_eligible` rejects build activity, low available RAM and changes in
  foreground/minimized state, bounds, DPI, monitor/refresh or cursor position
  during an interval. Paired runs must also match these values across intervals;
  stable but different starting values are not comparable. This does not detect
  every possible occlusion or unrelated host workload.
- PDH English counters retain per-engine/per-adapter identity. GPU memory is
  allocation accounting, not proven residency. QueryWorkingSet Shared=0 is
  private residency; Private Bytes is commit; Shared=1 does not prove sharing.
  Do not replace the 70 MiB RSS target with private working set.
- Input latency here is PostMessage → calibrated icon in PrintWindow capture.
  Mask central icon differences, retain capture brackets and overhead, confirm
  application state. Run separately from resource measurements. This is a forced
  client-capture proxy, not hardware input or display scanout latency.
  Real playback exercises both bottom-bar and full-player controls, including
  five rapid pause/seek/play bursts per surface. Require every exercised surface
  and burst; success on one surface cannot hide failure on another.
- Real audio requires active matching streams, advancing positions and callback
  activity, increasing frames and stable stream generation/format. Paused scenes
  verify paused state and error deltas without claiming active callback health.
  Report counter deltas and reset/missing states. `status=collected`
  and `health=errors_observed` can both be true. Never call increasing DSP errors
  healthy merely because underruns are zero. No callback deadline histogram or
  DAC-latency claim from current diagnostics.

### Probe implementation boundary

View-specific observation and offline fixture injection live in `probe.rs` child
modules gated by `all(windows, feature = "native-probe")`. Child-module privacy
permits access to the owner's state without widening fields or adding methods to
the production view API. Adapters call real operations for user actions; they do
not implement another service, renderer or content-state cache. Shared fixtures
live in `native_probe/fixtures.rs`. Inspect must remain read-only.

Startup returns the optional receiver alongside readiness; the probe UI driver
owns its task. Client and Desktop store no measurement transport state. The
existing owned workers still join at shutdown. Only bootstrap/action dispatch,
gated module declarations and observational render hooks cross the production
boundary. Platform installation follows shell availability, with no acceptance
environment check. Normal builds reject measurement arguments and exclude adapters.

Visual source manifests enumerate native Rust sources, including nested adapters,
rather than maintaining a second list of view/probe files. Boundary tests reject
fixture methods or feature branches reintroduced into product implementations.

## 4. Validation & Error Matrix

| Condition | Required behavior |
|---|---|
| Existing output | Refuse; never reuse stale measurements |
| ETW access denied | Retain tool log/exit; frames unavailable; other collectors run |
| Unsupported/empty CSV | Unavailable, never zeros or fake quantiles |
| Counter decreases / field absent | Invalid reset / unavailable delta |
| No valid PID GPU instances | Unavailable, not zero utilization |
| Icon calibration or final state fails | Invalid trial remains in denominator |
| Missing required collector | Exit 2 |
| Positive audio error delta with enforcement | Exit 3, preserve successful collection |
| Build process / <2 GiB available RAM | Exclude interval from comparisons; retain samples |
| Native process disappears | Save failure and close owned collectors/children |

Always await each owned process for the bounded grace period, including after a
request error. Record the actual exit and any forced cleanup separately; a
successful collection requires clean process exits. Decode UTF-16 BOM tool logs
before classifying ETW access-denied/lost-event failures.

## 5. Good / Base / Bad Cases

Good: a long, repeated, frozen paired run with raw presents, matching workloads,
clean host samples, known refresh/DPI, actual callbacks and no error deltas.
Base: a short smoke run proves that collectors and cleanup work; limited sample
count and unavailable ETW remain visible. Bad: compare mixed-source snapshots,
declare p99 from no frames, or advertise an RSS reduction using Private Bytes.

## 6. Required Tests

`python -m unittest discover -s tools/performance/native -p 'test_*.py' -v`
covers quantiles, nonfinite/missing values, PID/swapchain filtering, display
denominators, idle handling, counter resets, real callback progress, DSP error
health, finite WAVs, output reuse, child cleanup, ETW failure and icon-mask
rejection. Run Ruff and compileall on the tooling, plus owned desktop smoke paths
when changing collectors. No Rust rebuild is required for tool-only changes.
Preserve binary hashes and distinguish unavailable live ETW validation from
successful offline parser tests.

## 7. Wrong vs Correct

### Reviewed playback gestures and bounded AB receipts

Native seek probe payloads use `position`, not `seconds`. Read the actual client
minimum before resize (currently 960x640); use 1000x700 for the compact case.
For a drag, review start/target on one current PNG and dispatch a bounded held
sequence. Retain stage PNGs, position/seek revisions, binary hash, PID/HWND,
geometry and read-only cursor/foreground samples. Reject interference during
the sequence. Long per-message gaps across model turns cannot isolate a drag.
No-button hover and deactivation must cancel, with no late release commit.

AB memory evidence separates window payload capacity, retired allocations and
process RSS. Preserve failed startup attempts in the denominator. Silence with
stable callbacks/seeks establishes control behavior, not audibility. Fresh source
changes require fresh binary identities; old receipts validate only their hashes.

Wrong: `dsp_stage_error_count += 498`, underruns unchanged → “audio passed”.
Correct: collection passed; error health failed; identify the tested desktop
hash and report the aggregate counter without inventing the failing stage.

Wrong: 30 ms PrintWindow observation → “30 ms physical input-to-photon”.
Correct: report injected-message-to-client-capture latency and capture overhead.
