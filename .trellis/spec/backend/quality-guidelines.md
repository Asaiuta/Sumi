# Quality Guidelines

Current implementation and verification rules. Detailed service, persistence,
settings and publication contracts live in their [owning documents](index.md).
Do not append dated repair narratives or copies of API definitions here.

## Implementation ownership and performance evidence

Before editing, trace real entry points and invariants, identify each responsibility
and its data flow, then choose the simplest representation with one clear owner.
Reuse existing implementations when they already own the required behavior. Fix
root causes at the owning responsibility and boundary. Do not stack patches or
duplicate behavior. Performance/memory fixes and local-lyrics latency work need
clear responsibility boundaries, readable maintainable ownership, and a root-cause
fix by the actual owner.
When a reported defect names one page, treat that page as an observed example,
not proof that the defect is confined to it. Trace the shared mechanism, audit
its active callers, and fix all affected paths at the responsible boundary.
For reference-parity defects, recheck SPlayer-Next when needed before choosing
the shared behavior. The owner reaffirmed this scope rule on 2026-12-04.
Judge a refactor by ownership and behavior, not field counts or file lengths.
Extract shared behavior only when its invariants match; do not create wrappers
for speculative reuse or move unchanged coupling behind cosmetic field groups.

Keep one current runtime format. AppDatabase may automatically upgrade the
[documented input versions](database-guidelines.md) once at open. Keep that
conversion isolated from runtime queries and avoid chains of historical schemas.
Update active callers and delete obsolete code together. Do not retain media-identity
repair paths, configuration aliases, field/struct defaults for older documents, or
parallel implementations. Current optional inputs and
partial-update semantics are not old-version compatibility. A derived cache
requires one authoritative version, complete invalidation and stale-race coverage.
Keep side effects/failures with their owner and domain decisions out of UI/persistence.
Validate external inputs once into typed values. Do not add defenses against
unreachable states, swallow errors, or recover panics into apparently valid state.

Owner confirmations retained from this document: 2026-12-04 reaffirmed reuse,
clear responsibilities and boundaries, root-cause fixes, and removal of replaced
implementations without compatibility layers or stacked patches. 2026-12-03 reaffirmed clean
ownership before the shared-state/settings refactor and this NCM client migration,
direct caller migration, removal of replaced dependencies, and no compatibility or
duplicate transport layers. On 2026-12-15 the owner preferred automatic database
upgrade without ongoing compatibility. This supersedes the v6-to-v7-only
exception from 2026-12-14. Unsuitable documented rules remain subject to design
review. Update the owning spec with code; a confirmed future policy is not implemented
behavior. These are constraints, not completion claims.

Review algorithmic cost, data movement, allocation/copying, nested scans, repeated
sorting/serialization, N+1 queries, transaction time, bounded admission/caches and
lock contention. Keep heavy work off callbacks and UI/render paths. For GPUI,
review invalidation, input cadence, virtualization and asset ownership too.
Explain changed data flow, measured metrics and actual validation in the result.
The integrating author remains responsible for the combined design. Parallel
work, when authorized, needs disjoint write scopes and preservation of other work.

## Proportionate validation

Owner clarification (2026-11-29): use the smallest check that resolves a concrete
risk. Do not add tests, repeat broad suites or run A/B experiments for every edit.
Reuse passed evidence; broaden only for new uncertainty. Structural/pagination
fixes alone do not require native before/after experiments. Quantitative performance
claims and measured regressions need representative comparisons. This clarification
supersedes blanket testing language elsewhere; never claim unexecuted checks.

Owner clarification (2026-12-19): a merge alone does not invalidate previous
checks. Target changed paths and concrete integration risks, not unrelated
modules or whole crates by default. When delivering a Release, use the requested
build for compile coverage instead of a redundant `cargo check`. Serialize Cargo
jobs sharing `target/`. When the owner handles acceptance, deliver the normal
binary without building probes or launching the app.

Projection tests use explicit snapshots without starting AppRuntime. Runtime,
subscription and device tests own their integration prerequisites. Schema tests
own layout; database entry-point tests own behavior. Classify failures before
changing code or expectations; do not repeat a suite merely to obtain a flaky pass.
See [test execution](../../../docs/testing.md) for ordinary, Loom, fixture, device
and performance suites. Ignored acceptance tests need explicit invocation.
User-visible UI changes require [native evidence](../frontend/gpui-native.md#validation);
a successful build establishes no visual parity.

## Project filesystem boundary

Toolchains, assistant memory, shared `CARGO_HOME` (`D:\Rust\.cargo`) and
optional `sccache` (`D:\Rust\.sccache`) stay off the system drive.
Rust `target/`, custom `CARGO_TARGET_DIR`, and
temporary build files (`.tmp/cargo-temp`) stay under `D:\AI\AudioPlayer`.
Main checkout and linked worktrees share the main checkout `target/` and unified
`CARGO_HOME`; use `scripts/cargo.ps1` for worktrees, scoped `TEMP`, and
automatic `sccache` activation without splitting dependency fingerprints from
direct main-checkout `cargo` runs. Use process-scoped repository scripts, never
global environment changes. On disk exhaustion, use `scripts/prune-cargo-cache.ps1`
or remove only known task-owned reproducible outputs; preserve parallel work and
report a blocker rather than moving `target/` to another drive. Remove
task-specific build directories after validation; never clear shared `target/`
while parallel builds are active.

## Realtime and error boundaries

- Audio callbacks must not allocate, lock, log/format, perform file/network I/O,
  wake workers or destroy PCM/kernel ownership. Use preallocated storage,
  lock-free parameter snapshots and bounded atomics/telemetry.
- Derive format from the device/file plan, not hardcoded startup defaults. Use
  RuntimePaths for files. Explain every unsafe block with a SAFETY comment.
  Propagate fallible production operations instead of unwrapping them.
- Validate/clamp user numeric controls at their owning boundary. Preserve typed
  errors and operation context; log once where the failure is owned.
- Never reacquire `data.player` from inside its guard. Capture needed handles,
  release the guard, then perform queue/event work. A live audio thread does not
  prove a control-side lock is free.
- Settings and track publication follow [audio settings](audio-settings-control-plane.md)
  and [playback publication](playback-publication.md). Old decode/preload jobs may
  publish neither success nor errors after replacement; normal and WASAPI loops
  must handle the same typed command contract.

## Realtime DSP chain construction contract

Build chains off the callback after the output plan is known, using actual
callback channels and source sample rate (DSP precedes output resampling).
`LockfreeDspContext::from_params` creates format-independent control state only.
Reuse a chain solely for matching construction geometry. Updating channel/rate
atomics or resetting a processor does not change its construction channel count.

After adding every stage, call `chain.set_sample_rate(rate)` and propagate failure.
`DspChain::add` validates 1:1 behavior but does not publish rate into a stage; a
stage/kernel mismatch can silently pass audio through. Never install a partial chain.
Wrappers forward all overridden trait methods, marker traits and stage names.

Convolver registration returns control and liveness together. Prune by owning
chain lifetime, never `is_quiescent()` (also true for a live idle chain). Drain
`reclaim_retired()` before removing a dead registration. Publish a kernel in every
live chain's rate domain before enabling; disable before dropping. IR/FIR published
before first playback must seed the first registration. Reclamation stays on the
control thread; the audio thread retires only.

Callback rate/reset/process failures retain previous state and increment a
consumed diagnostics counter (`mark_dsp_stage_error`); underrun counts alone do
not establish DSP health. Exact error diagnostics must also stay realtime-safe.

Tests cover actual effect at 44.1/48/96 kHz mono/stereo, first-chain pre-play
controls, live-idle registration, dead-registration pruning and retirement
backpressure. Compare a nonidentity kernel against no-kernel passthrough, not
silence or a unit impulse. Changes here require callback tests and the relevant
chain/output-path gates; choose validation under the proportionate rule above.

Original format/rate failure and repair evidence remain in the
[DSP failure report](../../research/11-09-gpui-practices-resource-audit/research/dsp-error-20261110/report.md)
and [repair report](../../research/11-09-gpui-practices-resource-audit/research/dsp-fix-20261110/report.md).
Those historical results do not validate a newer executable.

## Streaming PCM-window contract

Use one preallocated absolute-frame window per streaming-first-buffer session,
with one persistent producer/decoder/opened source/reservation/realtime view and
cold telemetry plane. No duplicate chunk transport, retention ring, replay prefix
or full-buffer promotion path. Write reused decode/resample scratch into claimed
slots without steady-state allocation.

Resident seeks change only the callback cursor after exact epoch/sequence checks;
no decode/file/network work. Out-of-window seeks reuse the producer/decoder through
a latest-wins mailbox, without ordinary-seek worker spawn or source reopen/probe.
EOF parks the producer for reuse. Ready/EOF recheck cancellation and newer seek
serials before epoch activation. Every PCM capacity, metadata/staging/resampler
carry and current/pending buffer needs an RAII decoded-memory reservation before
allocation. Decode-side resample output scratch is charged under producer
scratch, including capacity retained at EOF for seek reuse. Growth retires the
old scratch before reserving its replacement. Gapless buffered results share
the same ledger.

`StreamingSessions` owns active/pending sessions and retirement. After
StopForLoad stops output, `retire_for_new_load` unpublishes RT views, disables
windowed dispatch and clears autoplay readiness. Ordinary Stop retains the loaded
session. Setup hands cancellation for the opened source and decoder to the
persistent producer before it sends the install command. Once handed off,
cancelling setup leaves that producer to the session owner. Each player admits
up to eight producers across setup, active and pending sessions, and retirement.
Retirement signals source cancellation and wakes the producer. The reaper joins
finished workers while a stalled worker retains its slot. Shutdown quiesces
output, clears publications, and waits for the retired producers to exit.

Validate cross-rate streaming-to-full-buffer replacement (including paused seek),
exact first audible frames, resident/source seek races, paused backward protection,
Ready/EOF reuse, remote resident zero-request behavior and callback allocations.
Diagnostics use nested `windowed_streaming` geometry/residency/seek/lifecycle/
shortfall/memory fields. Do not restore removed queue-era fields.

## CPAL output stream recovery contract

Warm reuse requires matching source rate, channels, device, exclusive mode and
default-config preference. Compatible shared-mode StopForLoad keeps output warm
with silence; exclusive WASAPI owns its distinct backend lifecycle.

The watchdog waits for stream play to return and for the 300 ms post-play grace.
Ignore stale generations, paused/stopped/already-progressed loads and absent
play-return receipts. `playback_progress_generation` survives later play-marker
resets. Current-generation callback heartbeat proves stream liveness even without
position progress: diagnose buffering/state instead of rebuilding that live stream.

On a genuine stall, an already-running stream rebuilds immediately; otherwise
replay once, allow a bounded 250 ms replay-command acknowledgement then a 150 ms
callback grace before confirming failure. Remove the old active stream before
replacement; park it while playback is active, releasing only when inactive or
on audio-thread exit. Command recovery and the mid-track heartbeat watchdog both
use `park_output_stream_for_recovery`; the watchdog must not directly destroy a
shared endpoint during active playback. Expose active key, recovery, heartbeat and parked/released
counts. Tests cover each decision, generation race, replay/reset and resumed progress;
real-format/stress evidence uses the [native runner](../../../tools/performance/native/README.md).

## Shared resample driver contract

`player/resample_stream.rs` alone drives `StreamingResampler` through
`StreamingProcessor` and returned `ProcessProgress`. Callback, WASAPI, streaming,
preload, offline decode and benches share it. No inline frame-accounting loop.

- Callers provide preallocated storage. Size it through
  `max_output_samples_for_input` (exact rational ceiling plus backend burst bound).
  Demand sizing is only an estimate; returned progress is authoritative.
- Reserve off-thread against the render input cap. Shared output initializes
  resample storage on the output owner and tracks the unread range from
  returned progress. A new rate domain needs a new off-thread reserve. Capacity exhaustion/overflow returns an error,
  never partial silent frame loss or duplication. Terminal drain stops the caller.
- Core 2.1 defaults to pure-Rust CoreSinc via rubato; assert backend name `rust`
  and no resolved soxr/libsoxr-sys. No application resampled-PCM disk cache remains.
- `working_buffer_bytes` covers adapter PCM scratch only (zero for this Rust
  backend), not kernel/history or total resampler memory. Check ledger seek/teardown deltas.

Tests cover worst-ratio bounded capacity (e.g. 8 kHz to 384 kHz), exhaustion,
leftover/drain accounting, complete tail equivalence across chunk/phase variations
and repeated terminal drain. Keep debug `assert_no_alloc` on output; run callback,
streaming-resampler and output-path checks when changing this boundary.

## Local library disk delete contract

Desktop submits a media ID to `LibraryService::delete_file`, never an arbitrary
path callback. The service requires an existing local media row and configured
local roots, canonicalizes target/root and checks containment. Reject empty IDs,
relative/remote/UNC paths, directories, symbolic links and outside-root files.
Filesystem failures carry path context; database failures remain `AppError::Database`.
Delete the disk file before removing its index row. `delete_media` only removes
index membership. Test containment, rejected target kinds, symlinks where supported,
and service/UI destructive-action behavior with the repository Cargo wrapper.

## Windows native runtime dependency closure

`windows-runtime-stage` owns transitive PE closure resolution and staging.
`scripts/stage-windows-runtime.ps1 -Root <linked PE> -TargetDir <repository target>`
is its post-link caller. Desktop builds verify the actual executable, not a named
SoXR assumption; a static build may require no extra DLLs. Each linked PE has its
own closure check. Default CLI root is the selected profile's desktop executable.

Resolve imports case-insensitively from importer and ordered search directories;
`SOXR_RUNTIME_DIR` is an optional search input. Accept a candidate only when its
complete non-system closure resolves. Compare contents, not size alone, before copy.
Stage beside the executable and into profile deps. A bundle colocates every
required non-system DLL with its executable; no retired sidecar staging directory.
PATH is staging discovery only, not a supported deployed runtime dependency.
Windows ICU (`icuuc.dll!u_strlen`) is an OS dependency: do not shadow it with a
version-suffixed DLL from an unrelated tool installation.

Fail missing/invalid roots and unresolved imports with importer/path/search context.
Verify recursion, candidate fallback, same-size replacement and failure behavior;
launch copied artifacts under a system-only PATH for runtime closure evidence.
A negative missing-DLL test uses a task-owned copy, never the live profile.
Cargo-injected PATH and a successful build alone cannot establish deployability.

## Realtime benchmark gate contract

The canonical gate is `crates/sumi-bench/src/bench_gate.rs`.
Public `evaluate_gate` and `check_environment` sample the actual process through
`current_environment()`. The private evaluator and environment matcher receive
an explicit `EnvironmentSpec`; `gate_self_test` supplies canned environments
without changing process-global environment variables. Self-test fixtures do not
replace the real environment check at the public gate entry point.

| Mode | Meaning / exits |
|---|---|
| Report (default) | Measurements only, no timing verdict |
| --check | Deterministic finite/positive/nonempty integrity; failure 3 |
| --gate | Spec budgets: pass 0, budget failure 1, unsupported/misconfigured 2, integrity failure 3 |
| --gate-self-test | Canned pass/fail/unsupported verdicts, no measurements |

Reject removed `--enforce`. Gate specs in `benches/gate-specs` require nonempty
metrics and budget provenance; `--gate-spec` selects an override. Environment
class must match `BENCH_GATE_ENV_CLASS`. Unsupported hosts never pass. Retain
machine verdict/reason/exit fields. `source_seek_perf` additionally checks
persistent p50 <= reopen p50 + 2 ms; its absolute budgets are separate and its
local-only results prove neither remote fetching nor audible device latency.

Windows release benches use `scripts/run-release-bench.ps1`, which scopes/restores
panic policy and builds the final bench with abort after matching dependency
unwind policy. Use the repository benchmark target, separate from production
binaries; never overwrite desktop artifacts or hide duplicate crate identities
with duplicated DTOs. Restore absent environment overrides as absent, not empty.
Report-only runs are not regression gates.

## Performance artifact provenance contract (PERF-005)

Rust `bench_provenance.rs` and Node `provenance-utils.cjs` share schema/version
and semantics. Reports attach provenance before writing: source head/branch/dirty
fingerprint; build profile/toolchain/binary path+SHA-256; host OS/arch/CPU class;
fixtures with hashes; runtime, workload and attribution. Schema v1 fields retain
their meaning; new fields may be additive. Legacy generated_at remains unchanged.

Hash sorted, CRLF-normalized porcelain lines for dirtyFingerprint; do not embed
that path list or credentials/unrestricted user paths. Artifact paths are relative.
Use shared comparison helpers: schema/head/dirty fingerprint must match, plus
available host/binary/same-named fixture identities. Matching HEAD with differing
dirty fingerprints is incomparable. Native source manifests are evidence, not
an inference that the current dirty checkout produced an old executable.

## Release allocation evidence

The workspace's `assert_no_alloc` dependency enables its default
`disable_release` feature. A release test wrapped only in
`assert_no_alloc::assert_no_alloc` does **not** prove allocation freedom.
For release DSP qualification, install a benchmark/test-only allocator observer
and verify its positive control (one allocation and one free) in that build.
Compare both allocation and deallocation counters across startup, processing,
parameter changes and restart. Production allocation policy stays unchanged.
See `crates/sumi-application/tests/support/stretch_candidate/allocations.rs` and
`cargo test -p sumi-application --test stretch_candidate --release --locked`.

Keep a candidate DSP dependency in dev-dependencies while it is used only by
isolated screens. If a reusable kernel moves into shared worker code, expose it
through an opt-in engine feature; that extraction does not clear its format,
memory, timing or quality gates. Record actual achieved speed/pitch and compare
worst indivisible processing steps against the callback period; average
throughput alone cannot qualify a callback. Keep constructor heap, owned buffer
bytes (which can exclude FFT plans) and process RSS distinct.

For worker-based DSP experiments, qualify readiness and output with the same
epoch. A raw ready-queue length can still count the old seek after a replacement
is admitted. Exercise a partially consumed old block, paused/full-queue
backpressure, source starvation without EOF, finite tails and joined shutdown.
Keep source read-ahead separate from the callback's audible cursor, and observe
allocation/free on both threads (thread-local observers do not aggregate them).


Record the scheduler policy and concurrent build activity with paced delivery
results. If the harness moves its next deadline after a late wake, it can consume
slower than a real device; zero queue shortfalls does not qualify a continuously
clocked output. Keep output seconds, measured wall time and invocation lateness
distinct. Reuse `runtime::audio_thread_init` when testing the app's audio policy;
do not silently compare ordinary-priority workers with registered output threads.
Keep failed scheduling configurations and change the experiment identity before
changing scheduling or queue capacity. The worker screen lives in
`benches/time_stretch_delivery_perf.rs`; production handoff/clock gates are separate.

To close the paced-consumption limitation, use a separately frozen actual-device
cadence probe (`benches/time_stretch_device_perf.rs`). Record the accepted device,
rate/channels/sample format and actual callback-size range. A muted final output
can exercise the full kernel and delivery work without audible test tones, but
does not establish listening quality, production DSP-chain behavior, other
devices or exclusive-mode deadlines. Record thread initialization separately,
stop/drop the stream before reading final counters, then join its worker.
