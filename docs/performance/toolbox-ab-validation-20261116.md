# AB loop validation — 2026-11-16

## Scope and acceptance boundary

This report covers P3 of playback-toolbox: track-scoped AB state, control-side
return seeks, bounded streaming retention, explicit source-seek fallback, and the
native panel/markers. Timer work is separate. Existing EQ, system-integration,
physical-input, audible and performance acceptance remains unchanged.

Resumed on 2026-11-17 from DSH session
`29e3170f-6ff1-4180-8e84-792e73485c18`. Six scoped output cases completed 18 laps;
two failed startup attempts remain recorded. Native point editing and tag reopen
passed bounded functional checks; a seek drag produced a preview/commit mismatch.
Acceptance remains partial. The earlier intermediate executable preflight is not
part of the final-binary matrix.

## Implementation contract

- The application owns one joined supervisor, idle while disabled, with one
  outstanding control job and one pending seek. A lap does not create a user
  transport intent, finalize history, or advance the queue.
- Generation tokens include session and queue-entry identity. Stale panel
  commands and a preload swap that already won its claim cannot alter a new
  track. Single-point clear is one atomic mutation and disables AB while keeping
  the other point.
- Each new PCM window stays within the configured payload ceiling. Replacement
  windows are allocated off the callback, use the existing producer seek path,
  and pin A until release. During handoff old and new windows coexist; the
  configured ceiling is not a process RSS limit.
- Preparing is not Resident until a newer window actually publishes [A,B]. A
  region above the ceiling uses SourceSeek and the panel explains possible
  interruptions. Decode failure is visible in either mode.
- The callback rebinds readers on epoch changes and uses existing deferred
  retirement. Disable releases the pin, supersedes late preparation, and returns
  to baseline geometry bounded by the current ceiling. Same-session entry
  changes release old retention; failed cleanup is retryable and blocks edits.
- A 50 ms tick is a sampling period, not a hard overshoot bound. Scheduling,
  output blocks and source seek latency remain relevant. Paused playback never
  resumes itself; natural EOF gets AB handling before repeat/queue finalization.

Executable contracts and error matrix are recorded in
`.trellis/spec/backend/ab-loop.md`.

## Static and unit verification

Prior-session verification on the then-complete change set (retained results,
not rerun Rust suites during the 2026-11-17 collector resumption):

- `cargo fmt --all -- --check` and `git diff --check`: pass.
- `cargo clippy -p sumi-application -p sumi-desktop-gpui --release --locked --all-targets --all-features -- -D warnings`: pass.
- Full engine release/all-feature library suite: **633 passed, 1 pre-existing ignored**.
- Full desktop release/all-feature suite: **134 passed, 1 device integration test ignored by default**.
- Explicit `integration::embedded_scan_queue_play_pause_seek_and_lyrics` with
  `--ignored --test-threads=1`: **1 passed** on the actual output device.
- Debug `ab_resize_rebinds_same_generation_on_epoch_without_allocating`: **1 passed**.
  This extra invocation is required because the global test allocation guard is
  enabled only under `cfg(all(test, debug_assertions))`; the release result alone
  does not establish absence of allocations.
- Final desktop native-probe executable and AB output example: release builds pass.

The legacy release doctest environment failure recorded during P2 was not changed
or reclassified by this P3 package-library verification.

Collector verification on resumption: all **32 native-tooling tests** and **6
reviewed-input protocol self-tests** pass. Three AB tests cover exact HTTP
Range/HEAD bytes, the local non-server path and conflicting source arguments.
Ruff lint passes. The probe validates actual callback
progress, repeated backward positions, stable track token, one persistent worker,
shortfall/error counters, and post-disable active-window allocation release.
The raw decode-memory ledger distinguishes a smaller current pointer from actual
retirement of old PCM allocations.

## Real-output matrix

Frozen probe SHA-256:
`61db25054005b5b6efc97c345e05069ae24a4259c3e6c279605a7575081a20f2`.
The first five successful cases below were retained from the prior session and
independently rechecked. Public HTTPS was run afresh on 2026-11-17 with the same
binary and pinned source. All successful cases returned exit 0, completed normal
joined shutdown, kept one worker and had deltas `[0,0,0,0]` for underruns, DSP
errors, audio-buffer shortfalls and streaming shortfalls.

| Case | Laps | PCM payload MiB: baseline → enabled → disabled | Source seeks during laps | Maximum observation gap ms |
|---|---:|---|---|---:|
| Local 5 seconds | 3 | 2 → 4 → 2 | 1 → 1 | 72.86 |
| Local 30 seconds | 3 | 2 → 16 → 2 | 1 → 1 | 76.71 |
| Local 180 seconds | 3 | 2 → 128 → 2 | 1 → 1 | 282.56 |
| Explicit 1 MiB fallback | 3 | 1 → 1 → 1 | 1 → 4 | 78.86 |
| B at EOF (7 seconds) | 3 | 2 → 4 → 2 | 1 → 1 | 78.44 |
| Public HTTPS, A=2/B=7 seconds | 3 | 0.5 → 1 → 0.5 | 1 → 1 | 83.31 |

Post-disable active-window allocation accounting equals its original baseline
in every passing case, including metadata: 2,101,311 bytes for ordinary local
cases, 1,050,687 for fallback and 525,375 for public HTTPS. This establishes
retirement of the old windows, not merely replacement of the current pointer.
Observation gaps are polling diagnostics, not seek latency or an overshoot bound.

The public source is `anars/blank-audio` at commit
`92f06aaa1f1f4cae365af4a256b04cf9014de564`, `1-minute-of-silence.mp3`, SHA-256
`7a946a702fbf098bec540c5f2f48e1f3ac8a3d8f73e0e1a8efc9c0693da99345`.
The live run used 8 kHz mono input and actual shared 48 kHz mono output; elapsed
time was 20.459 seconds. It proves remote decoding and resident looping, without
claiming a captured server-side HTTP Range trace.

Failure denominator: **6/8 final-binary attempts passed**. Loopback HTTP failed
before making any request (0 laps, exit 1), consistent with the core's public-only
URL policy. The first public attempt timed out during startup (0 laps, exit 1);
its cause remains unestablished. Neither result was overwritten or reclassified.
Raw evidence: task `research/p3-output-final`, `p3-output-public-http/5s`, and
`p3-output-public-http-resume`. Policy was not relaxed.

The intermediate 5-second local preflight completed three laps with unchanged
identity and zero deltas for underruns, DSP errors and both shortfall counters.
It expanded active payload from 2 MiB to 4 MiB. That artifact is retained under
`.trellis/research/11-12-playback-toolbox/research/p3-output-preliminary`.

Silent PCM establishes control/data-path behavior and counters only. It cannot
establish audible continuity, absence of clicks, or a complete performance
non-regression result.

## Native/reference evidence

Installed SPlayer reference: owned isolated session, 1280×800 / 96 DPI / light.
The AB panel is 440×370 in the ordinary state; it has independent A/B clear,
±0.1 second steps and `m:ss.d` flooring. Empty and enabled screenshots are under
`.trellis/research/11-12-playback-toolbox/research/p3-reference-20261116/captures`.
The instance exited normally with code 0, no forced termination and no remaining
owned window or known descendant.

Frozen native SHA-256:
`049f50d9d8622da2c12e79dc9c884996e85867f7a9f4720cb8de2d7442c4d724`.
The executable successfully rendered the ordered icon menu and the
ordinary empty 440×370 AB panel at 1280×800 / 96 DPI / light; see
`research/p3-native-final/captures/000001.png` and `000002.png` under the task.
The first collector stopped after its HWND disappeared. Its child log contains
no panic, but does record a window-active-status error at teardown; the trigger
is unestablished. The cleanup receipt says code 0 and
`terminated_by_harness: true`, so this is not normal-quit evidence.

The second isolated attempt stopped before launch because the protected
foreground HWND changed. A third captured startup, then stopped because the
owned window geometry changed outside an explicit resize. These attempts are
retained as `p3-native-final-02` and `p3-native-final-03`. No automatic input replay
or relaxation of geometry/foreground guards was used.

Resumption evidence (all fresh profiles, 96 DPI/light, unchanged native binary):

| Run | PNGs / chained responses | Result |
|---|---|---|
| `p3-native-resume-01` | 4 / 4 | Collector used `seconds` instead of typed seek field `position`; parser failure and forced cleanup retained |
| `p3-native-resume-02` | 0 / 0 | Owned foreground acquisition rejected at startup; forced cleanup |
| `p3-native-resume-03` | 20 / 20 | Normal-layout edits passed; later 900×700 resize was below the app's 960×640 minimum and failed; forced cleanup |
| `p3-native-resume-04` | 27 / 28 | Compact/full checks and normal production Quit, exit 0, no harness termination; drag mismatch remains a failed check |

Normal 1280×800 captures 5–15 in run 03 verify A=120/B=300, A +0.1, B −0.1,
enable while paused, tag reopen, and independent clears. Clear A preserves B;
clear B preserves A; either disables looping. Run 04 captures 5–11 verify the
1000×700 compact panel, resident interval and tag reopen. Captures 14–15 verify
the full-player tag reopens the shared panel. Capture 24 verifies ordinary rail
click seek to 201.6 seconds with A=120/B=300 preserved and playback paused.

**Drag is not accepted:** run 04 capture 22 displays a 4:12 preview, but release
capture 23 reports 1413.00004 seconds (23:33), despite a reviewed release point
of (515,762). The response-to-response gap was about 19 seconds. Source review
shows release commits the current slider value; the evidence does not establish
whether intervening native pointer events or product behavior changed it. Retain
both captures and command 23; normal process exit does not turn this into a pass.

The installed-reference empty/enabled images were compared with native run 03
captures 4/10. The ordinary frame is 440×370 at the same position and the controls
have the same structure. Card horizontal insets, border tone and switch tones
differ; the enabled points and underlying page also differ. This is a structural
comparison, not complete paired visual acceptance. Unscaled panel crops and
verification are in `research/p3-resume-audit-20261117`.

All 51 resumption PNG hashes, 52 response receipts, their command SHA links and
three reference PNG hashes were verified. No executable under the owned research
directory remained running. Directed messages do not establish physical mouse,
touch, accessibility or focus acceptance. Ordinary panel height may grow for
Preparing, SourceSeek or errors.

## Outstanding gates

- Seek drag preview/commit mismatch; remaining paired visual states and observed
  ordinary-panel styling differences.
- Physical input/focus/accessibility and other DPI/theme/motion states.
- Audible transition quality and full performance non-regression.
- Previous EQ-specific acceptance remains open; timer P4 is unimplemented.
