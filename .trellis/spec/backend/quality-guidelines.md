# Quality Guidelines

> Code quality standards for backend development.

---

## Overview

### Project filesystem boundary

Follow the repository-root `AGENTS.md` filesystem rule. Development tools,
language toolchains and assistant memory may live on other drives; Rust build
outputs and caches may not. Keep Cargo home, `target/`, custom target directories,
and Rust build/test temporary files under `D:\AI\AudioPlayer`. Use repository
scripts for process-scoped Cargo paths and do not change global environment
values. Disk exhaustion does not authorize relocating Rust build data. Only
consider known, reproducible outputs owned by this task for local cleanup;
preserve parallel work and report a blocker if the repository boundary prevents
further progress.

This is a real-time audio engine where the audio callback runs on a dedicated thread with strict timing constraints. Code quality directly affects audio stability — a single allocation or lock in the wrong place causes audible glitches.

---

## Forbidden Patterns

### In the audio callback path

These are **hard forbidden** in code that runs inside `audio_callback` (the cpal output callback):

| Pattern | Why | Example of what NOT to do |
|---------|-----|--------------------------|
| Heap allocation | Causes latency spikes | `Vec::new()`, `String::from()`, `Box::new()` |
| Mutex/lock acquisition | Can block the audio thread | `mutex.lock()`, `Mutex::new()` |
| File I/O | Unbounded latency | `File::open()`, `fs::read()` |
| Logging | `log::info!` allocates for formatting | `log::info!("...")` |
| Network I/O | Completely blocks | `reqwest::get()`, `TcpStream` |

Use lock-free atomics (`AtomicF64`, `AtomicBool`) or pre-allocated buffers instead.

### DSP construction format and first playback

Bind every reusable `DspChain` to its construction channel count and sample-rate
domain. Only reuse it for a matching output plan; otherwise construct a new
chain off the callback thread and register its convolver control. Updating
`SharedState.channels` or calling `set_sample_rate`/`reset` does not reconfigure
channel-specific processors. Do not disable channel validation to hide mismatch.

Cold-start contract (2026-11-10): `audio_thread_main` creates only control state
with `LockfreeDspContext::from_params`. `build_requested_output_stream` builds
and registers every stream's chain from the actual playback plan, including the
first stream. Do not retain a chain built from startup defaults. The fallback
path uses converted output channels but the source sample rate, because DSP
precedes resampling. See task `11-09-gpui-practices-resource-audit`, research
`dsp-error-20261110/report.md` for the original failure and
`dsp-fix-20261110/report.md` for repair evidence.

`DspChain::process` errors may stop later stages while the callback still emits
audio. Keep DSP error health separate from underrun/shortfall counts. Capture
exact errors in an off-thread diagnostic or bounded realtime-safe telemetry,
never by adding formatting/logging/allocation to the callback.

### Anywhere in the codebase

| Pattern | Why |
|---------|-----|
| `unwrap()` on `Option`/`Result` in production code | Use `?`, `.unwrap_or()`, or explicit `match` |
| Hardcoded file paths | Use `RuntimePaths` for all paths |
| Hardcoded sample rates | Always derive from device config or file info |
| Duplicate definitions of the same type | Single source of truth (see M-4 fix in config.rs) |
| `unsafe` without `// SAFETY:` comment | Every `unsafe` block must explain why it's safe |
| Re-locking `data.player` while already holding it | `parking_lot::Mutex<AudioPlayer>` is not reentrant; nested helpers can deadlock HTTP handlers while audio keeps playing |

---

## Required Patterns

### Lock-free parameter passing to audio thread

All DSP parameters must use the lock-free atomic pattern:

```rust
// Main thread writes
self.lockfree_saturation_params.set_drive(0.5);

// Audio thread reads (in callback)
let snapshot = lockfree_saturation_params.read();
if snapshot.enabled {
    // Apply DSP with snapshot values
}
```

See `src/processor/lockfree_params.rs` for the pattern.

### Implementation ownership and performance evidence

Before implementing a refactor, trace the existing entry points and invariants.
Choose one owner and the simplest representation that enforces those invariants.
Before editing, describe each responsibility and its data flow; prefer the design
a maintainer can read directly, rather than moving the same coupling into more files.
The integrating agent owns architectural decisions and reviews the combined
result; delegation does not transfer that responsibility.

AudioPlayer is unreleased. Replace obsolete internal contracts outright and
migrate active callers in the same change. Do not leave compatibility shims or
parallel implementations. A derived cache is justified only when it has one
authoritative version, complete invalidation across every writer, and tests for
stale-data races; otherwise do not duplicate existing state.

### Proportionate validation (owner clarification, 2026-11-29)

Use engineering judgment and match verification to a concrete risk. Do not add
new tests, repeat broad suites, or run A/B comparisons by default for every edit.
Reuse current review and passed checks; run a focused check only when it resolves
a material uncertainty. Once that evidence is sufficient, commit and continue.
User time is a constraint. A routine pagination or structural fix does not
require a native before/after experiment. Comparative measurements are warranted
when making a quantitative performance claim or investigating a measured regression.
This clarification takes precedence over blanket validation wording elsewhere
in the specs; it does not permit claiming checks that were not completed.

### Refactoring taste and performance review

Judge maintainability by ownership boundaries and behavior, not by line count.
Extract code when it separates cohesive responsibilities or makes a stable
contract explicit; do not split solely to shorten a file, add layers around a
simple operation, or preserve duplicate paths for compatibility. Keep UI
presentation separate from domain decisions and persistence. Give state one clear
owner, make side effects and failures observable at the owning boundary, and use
named types when they prevent ambiguous values or invalid state combinations.
Prefer one authoritative implementation for repeated business behavior; do not
merge code merely because its syntax looks similar when its invariants differ.
Review names, nesting, magic values, dead paths and comment accuracy alongside
ownership; prefer direct control flow over defensive layers or failures that
only stay hidden because of timing. Keep dependencies and docs aligned with the
current implementation.

Owner clarification (2026-12-01): existing documentation is subject to the same
design review as code. Discard an unsuitable documented rule when a clearer
responsibility boundary warrants it; do not preserve coupling merely because a
spec requires it. Update the owning document with the implementation, and keep
proposed changes distinct from behavior already implemented.

Review complexity, data movement, and resource bounds alongside correctness:
check nested scans, repeated sorting/serialization, avoidable allocations and copies,
unbounded queues/caches, N+1 access, SQL query shape and batching, and I/O while
holding locks. Keep heavy work off audio and UI/render hot paths. Hold locks only
across the transition they protect; check transaction duration, lock granularity,
work admission, contention, and cache-line sharing where relevant. For GPUI also
check main-thread work, invalidation scope, input cadence, virtualization and
asset loading. Keep the design testable and traceable. Verify production
entry points; add or broaden tests only when risk warrants it.

Use at most five concurrent subagents for the current refactor and keep their
write scopes separate. Continue independent work while subagents or checks run;
wait only when the next step depends on their result.

When reporting a completed task, explain the algorithm and its data flow, name
the measured metrics for performance-sensitive work, and state the validation
that actually passed.

User-visible UI changes also require paired native runtime evidence against the
installed visual authority. Follow the [frontend quality check](../frontend/index.md)
and [GPUI native contracts](../frontend/gpui-native.md); a successful build alone
does not establish visual alignment.

### Config validation with `.clamp()`

All user-facing numeric parameters must be clamped:

```rust
// CORRECT
let target_lufs = env::var("AUDIO_TARGET_LUFS")
    .ok()
    .and_then(|s| s.parse::<f64>().ok())
    .unwrap_or(-12.0)
    .clamp(-30.0, -6.0);
```

### Error context in `.map_err()`

Every error must include what operation failed and relevant context:

```rust
// CORRECT
.map_err(|e| format!("Failed to open loudness database '{}': {}", path, e))?;
```

### Windows native runtime dependency closure

#### 1. Scope / Trigger

Apply this contract whenever a Windows executable or DLL depends on a
non-system native runtime, including sidecars, benches, release bundles, and
new consumers of `libsoxr.dll`. A successful Cargo launch is not proof that the
artifact is self-contained: Cargo may inject `target/<profile>/deps` into the
child environment and hide missing sibling DLLs.

#### 2. Signatures

The canonical implementation is the std-only `windows-runtime-stage` crate:

```rust
pub fn stage_binary_runtime(
    binary: &Path,
    plan: &StagePlan,
) -> Result<StageReport, StageError>;

pub fn stage_named_runtime(
    names: &[&str],
    plan: &StagePlan,
) -> Result<StageReport, StageError>;
```

Its CLI contract is:

```powershell
cargo run --quiet `
  --manifest-path crates/windows-runtime-stage/Cargo.toml `
  --bin stage-windows-runtime -- `
  --target-dir <target-dir> `
  --profile <profile> `
  [--root <linked-pe-file>]
```

`scripts/stage-windows-runtime.ps1` is a thin post-link caller and requires `-Root`.
The CLI defaults to `<target-dir>/<profile>/audio_server.exe` when `--root` is
omitted; it must never assume a named SoXR runtime. There is no root `build.rs`.
`scripts/build-desktop.ps1` verifies `sumi-desktop-gpui.exe` only. Optional
server builds stage `audio_server.exe` explicitly. Each linked PE has its own
closure check; desktop packaging does not include the server.

#### 3. Contracts

| Input / output | Contract |
|------|------|
| `CARGO_TARGET_DIR` / `--target-dir` | Selects the target tree; never assume the repository default when an override is present |
| `SOXR_RUNTIME_DIR` | Optional highest-priority native runtime search directory |
| Search candidates | Resolve imports case-insensitively from the importing file's directory and ordered configured search directories |
| PE imports | Traverse every non-system import transitively; a candidate is valid only when its complete closure resolves |
| Copy behavior | Compare file contents, not only name or length, before deciding a destination is current |
| Development destinations | Stage beside the executable and into the profile `deps` directory |
| Bundle destination | Stage all runtime DLLs in `target/<profile>/sidecar-runtime` |
| Native release resources | The embedded desktop requires `sumi-desktop-gpui.exe`; if non-system imports are introduced, add verified DLLs beside it in the bundle (do not require an empty DLL wildcard) |

The process `PATH` is a discovery input during staging, not a supported runtime
dependency. A directly launched staged executable must load its non-system DLLs
from its own directory.

#### 4. Validation & Error Matrix

| Condition | Required behavior |
|------|------|
| Root PE file does not exist or is not valid PE | Fail with the root path and parsing context |
| Named runtime has several candidates | Try candidates in order until one complete transitive closure resolves |
| A non-system DLL is unresolved | Fail with the importing PE name, missing DLL, and searched directories |
| A staged file has the same length but different content | Replace it |
| Post-link closure verification fails | Fail the sidecar build; do not start the desktop or create a bundle |
| Release DLL is outside the flattened resource directory | Treat bundle layout as invalid even when development launch succeeds |

#### 5. Good/Base/Bad Cases

- Good: `audio_server.exe`, `libsoxr.dll`, `libgomp-1.dll`,
  `libgcc_s_seh-1.dll`, and `libwinpthread-1.dll` are colocated, and the
  executable reaches `/state` with a system-only `PATH`.
- Base: a static native build has no non-system imports; the closure contains
  only the linked root and needs no extra DLL copy.
- Bad: copy only `libsoxr.dll`, then accept a Cargo-launched smoke test that
  silently loads its MinGW dependencies from `target/debug/deps`.

#### 6. Tests Required

- Unit-test recursive import resolution, case-insensitive lookup, complete
  candidate fallback, missing-transitive-import diagnostics, and
  same-size/different-content replacement in `windows-runtime-stage`.
- Run `cargo test -p windows-runtime-stage` and
  `cargo check --workspace --all-targets` after changing staging behavior.
- Run both development and release sidecar builds so the authoritative
  post-link root is checked in each output profile.
- Launch a copied/staged sidecar with a Windows-system-only `PATH`, assert an
  authenticated or expected unauthenticated HTTP response, and verify loaded
  non-system modules resolve beside the executable.
- In a task-local copy, remove one transitive DLL and assert staging fails with
  the importer and missing DLL. Do not mutate the live profile to create this
  negative test.

#### 7. Wrong vs Correct

#### Wrong

```powershell
Copy-Item libsoxr.dll target/audio-dev
# Assume success because `cargo run` happened to launch the sidecar.
```

#### Correct

```powershell
cargo run --quiet `
  --manifest-path crates/windows-runtime-stage/Cargo.toml `
  --bin stage-windows-runtime -- `
  --target-dir target `
  --profile audio-dev `
  --root target/audio-dev/audio_server.exe
```

This verifies the imports of the linked executable and stages the complete
non-system closure before runtime.

### Path validation for user-provided paths

Use `validate_path()` from `server/mod.rs` for all file paths from HTTP requests:

```rust
let safe_path = validate_path(&request.path)?;
```

### Local library disk delete contract

#### 1. Scope / Trigger

Use this contract for any user-facing action that deletes a media file from local disk. It is stricter than playback path validation because the operation is destructive.

#### 2. Signatures

```http
POST /domain/media_items/delete_file
{ "media_id": "<media_items.media_id>" }
```

The frontend must call the authenticated sidecar API by `media_id`. Do not expose a desktop callback that accepts an arbitrary filesystem path for deletion.

#### 3. Contracts

| Boundary | Contract |
|------|------|
| Frontend input | Send the selected library item's `media_id`, not `source_path` |
| DB lookup | Resolve the media row server-side and require `source_kind == "local"` |
| Root authority | Load configured `library_roots` and use only roots with `source_kind == "local"` |
| Filesystem check | Canonicalize the target and containing root before deletion |
| Successful delete | Delete the disk file, then remove the media row from the library index |

#### 4. Validation & Error Matrix

| Condition | Response |
|------|------|
| Empty `media_id` | 400 |
| Media item not found | 404 |
| Remote/WebDAV media item | 400 |
| Relative path, URL, UNC path, directory, or symbolic link | 400 |
| File outside configured local library roots | 400 |
| Filesystem or database failure | 500 with context |

#### 5. Good/Base/Bad Cases

- Good: A local media row under a configured music root is deleted from disk and removed from `media_items`.
- Base: "Delete from library" continues to use `/domain/media_items/delete` and does not touch disk.
- Bad: A desktop callback accepts `{ path: "C:\\..." }` and calls `remove_file` directly.

#### 6. Tests Required

- Unit-test canonical root containment for allowed files and outside-root files.
- Unit-test rejection of directories, remote URLs, and non-local roots.
- Test symlink rejection where the platform can create symlinks without elevated privileges.
- Run the affected application library deletion tests and the HTTP route
  registration tests through `scripts/cargo.ps1`; HTTP catalog handlers live in
  `server::library`, and their application service owns deletion policy.

#### 7. Wrong vs Correct

#### Wrong

```rust
fn delete_file(path: String) -> Result<(), String> {
    std::fs::remove_file(path).map_err(|e| e.to_string())
}
```

#### Correct

```rust
let item = app_db.media_metadata_for_path(&media_id)?.ok_or("not found")?;
ensure_local_library_delete_target(&item.source_path, &app_db.list_library_roots()?)?;
std::fs::remove_file(canonical_target)?;
app_db.delete_media_items(&[item.media_id])?;
```

### Player mutex lock boundary

HTTP handlers that need `AudioPlayer` state must keep the `data.player.lock()` scope small. If a helper needs queue snapshot/event state after touching the player, capture `Arc<SharedState>` inside the lock and call a `_from_shared` helper after the lock drops:

```rust
let (state_response, shared_state) = {
    let mut player = data.player.lock();
    player.load_with_credentials_and_autoplay(&path, credentials.as_ref())?;
    (get_player_state(&player), player.shared_state())
};

sync_queue_snapshot_from_shared(&data, &shared_state);
```

Do not call helpers that acquire `data.player.lock()` from inside an existing player lock scope. This can make `/domain/queue/play` or `/load` never return even though the audio thread already received the play command, which in turn blocks seek, volume, skip, and state refresh requests behind the same mutex.

### Async playback generation guards

#### windowed to full-buffer load ownership

`StreamingSessions` owns active/pending sessions, delayed publication and producer
retirement. Its `retire_for_new_load()` unpublishes RT views, disables windowed
dispatch and clears autoplay readiness after `StopForLoad` has stopped output.
At thread shutdown, `OutputController::quiesce()` first joins output callbacks;
then `shutdown_after_output_stopped()` clears publications and retires producers.
An ordinary `Stop` retains the loaded session for stopped seeks/resume.

`reset_streaming_state()` only resets progress flags; it does not retire session
ownership. A subsequent `LoadComplete` may publish a different sample rate.
Leaving the previous session alive makes seek address old PCM with its old rate
while `current_time_secs()` divides by the replacement buffer rate.

Validation: stream 16 kHz, replace with a 48 kHz full buffer, pause and seek.
Assert windowed disabled, RT slot empty, old producer reaped, exact 48 kHz position and
no old-window seek requests. Also assert ordinary Stop preserves the session.
See `full_buffer_load_retires_previous_stream_before_seeking_at_new_rate` and
`continuation-qa/seek-retirement-runtime.json` (20, 12, 3 seconds exact).
The earlier paused-callback seek fix remains necessary but does not establish
cross-load ownership; same-rate callback tests cannot detect this defect.

Wrong: route seek whenever `streaming_session.is_some()` while replacing only
the shared buffer/rate. Correct: retire the session at the track replacement
boundary before any replacement publication. Never compensate in the UI clock.

Explicit track loads and gapless preloads run on background threads. A newer user action can supersede an older background job before that older job finishes. Older jobs must not be allowed to replace `audio_buffer`, `file_path`, `track_metadata`, `current_track_path`, pending gapless state, or playback error state.

#### Signatures

```rust
pub enum AudioCommand {
    LoadComplete { generation: u64, result: LoadResult },
    LoadError { generation: u64, message: String },
}

pub struct SharedState {
    pub load_generation: AtomicU64,
    pub preload_generation: AtomicU64,
}
```

#### Contracts

| Case | Expected behavior |
|------|-------------------|
| Starting `load_with_credentials_inner()` | Increment `load_generation`, capture the returned generation in the decode thread |
| Decode thread completes | Send `AudioCommand::LoadComplete { generation, result }` |
| Audio thread receives load result | Apply it only when `shared_state.load_generation == generation`; otherwise log and ignore |
| Decode thread fails | Update `load_error` and send `LoadError` only for the current generation |
| Starting gapless preload | Increment `preload_generation`, capture it in the preload thread |
| Cancelling preload | Increment `preload_generation`, set `cancel_preload_signal`, clear pending buffer/path/metadata/readiness and `gapless_swap_pending` |
| Preload thread completes after cancellation or newer preload | Discard without touching pending state |
| Audio callback performs gapless swap | Set `gapless_swap_pending=true` before publishing `EVENT_TRACK_CHANGED` so WebSocket handlers never observe a half-swapped track |

#### Wrong

```rust
let _ = cmd_tx.send(AudioCommand::LoadComplete(load_result));
shared.pending_buffer.store(Some(Arc::new(samples)));
```

#### Correct

```rust
let generation = shared.load_generation.fetch_add(1, Ordering::AcqRel) + 1;
if cmd_tx
    .send(AudioCommand::LoadComplete { generation, result })
    .is_err()
{
    log::debug!("Audio command loop ended before load completion was delivered");
}

if shared.preload_generation.load(Ordering::Acquire) != generation {
    return;
}
shared.pending_buffer.store(Some(Arc::new(samples)));
```

#### Tests required

- Cancelling preload invalidates the generation and clears all pending playback metadata/state.
- `cargo check` must pass after changing `AudioCommand`, because both normal and WASAPI audio loops must handle every command shape.

### Streaming PCM-window contract

Use one preallocated absolute-frame PCM window for every streaming-first-buffer
session. The window is the only production streaming PCM transport; do not add
an allocated chunk queue, retention ring, replay prefix, or duplicate full
buffer promotion path.

- The active session owns one persistent producer, decoder, opened source,
  memory reservation, window, realtime view, and cold telemetry plane.
- The producer writes directly from reused decode/resample scratch into claimed
  window slots. Steady-state slot publication must not allocate.
- The callback may only claim bounded slot spans, copy into preallocated scratch,
  run DSP/output conversion, and publish atomics. It must not allocate, lock,
  log, perform I/O, wake the producer, or destroy PCM ownership.
- Resident forward and backward seeks only change the callback cursor after exact
  epoch/sequence validation. They must not issue decoder, file, or network work.
- Out-of-window seeks use the existing producer and decoder through the
  latest-wins source-seek mailbox. Ordinary seeks must not spawn a worker or
  reopen/probe the source.
- EOF parks the producer so a later source seek can reuse the same session.
  Ready/EOF publication must recheck cancellation and newer seek serials before
  activating an epoch.
- All decoded PCM capacity, slot metadata, staging, resampler carry, current and
  pending buffers must hold an RAII reservation from the process-wide decoded
  memory ledger before allocation.
- Streaming diagnostics live under the nested `windowed_streaming` object and report
  window geometry/residency, seek outcomes/latency, source seeks, worker
  lifecycle, shortfalls, and memory ownership. Do not expose queue-era fields.
- Gapless buffered PCM results are used for buffered-load cases, but they use
  the same memory ledger and must not become a second streaming transport.

Required validation includes exact first audible frame after resident and source
seeks, paused backward protection, latest-wins races, Ready/EOF reuse, remote
resident zero-request behavior, allocation-free callback checks, and callback,
window-seek, and source-seek performance benchmarks.

### CPAL output stream recovery contract

#### 1. Scope / Trigger

Use this contract when changing shared-mode CPAL stream reuse, stop-for-load,
or playback recovery after a missing first callback/progress watchdog.

#### 2. Signatures

```rust
pub enum AudioCommand {
    EnsurePlaybackProgress { generation: u64, replay_attempted: bool },
}

pub(crate) const PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS: u64 = 300;
pub(crate) const PLAYBACK_PROGRESS_REPLAY_GRACE_MS: u64 = 150;
pub(crate) const PLAYBACK_PROGRESS_REPLAY_COMMAND_GRACE_MS: u64 = 250;

pub struct SharedState {
    pub active_stream_source_sample_rate: AtomicU64,
    pub active_stream_output_sample_rate: AtomicU64,
    pub active_stream_channels: AtomicU64,
    pub active_stream_running: AtomicBool,
    pub parked_output_stream_count: AtomicU64,
    pub parked_output_stream_release_count: AtomicU64,
    pub output_callback_after_play_ms: AtomicU64,
    pub playback_progress_generation: AtomicU64,
}
```

#### 3. Contracts

| Field / path | Contract |
|------|------|
| Active stream key | Must match current source sample rate, channels, device, exclusive mode, and default-config preference before warm reuse |
| `StopForLoad` in compatible shared mode | Keeps the stream warm and lets callback output silence while the next track becomes ready |
| Streaming progress watchdog | Should observe generation/progress state before sending `EnsurePlaybackProgress`; do not send the command while stream play has not returned or while the post-play callback grace window is still open |
| First missing-progress check | Sends `EnsurePlaybackProgress { replay_attempted: false }` after the normal grace. If the active stream is already marked running and still produced no heartbeat, rebuild immediately; otherwise replay the warm output stream once before rebuilding |
| Replay confirmation check | Sends `EnsurePlaybackProgress { replay_attempted: true }` only after the replay command has had a bounded chance to reset `stream_play_returned_ms`, then waits `PLAYBACK_PROGRESS_REPLAY_GRACE_MS` for callback/progress |
| `playback_progress_generation` | Records that the current load generation has produced callback or position progress; unlike one-shot first-play timestamps, it must survive later resume/play marker resets |
| `output_callback_after_play_ms` | Records current-generation callback heartbeat before audio gates. It is not playback progress, but it proves the output callback is alive, so output-stream recovery must not rebuild solely because position has not advanced yet |
| `EnsurePlaybackProgress` | Must ignore stale generations, non-playing states, already-progressed playback by timestamp or `playback_progress_generation`, missing `stream_play_returned_ms`, and play-returned states still inside `PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS` |
| Recovery rebuild | Must remove the old stream from the active slot before building a replacement |
| Parked streams | May be held by the audio thread during active playback; expose count through diagnostics |
| Parked stream release | Release only after playback is not active or when the audio thread exits |

#### 4. Validation & Error Matrix

| Condition | Expected behavior |
|------|------|
| Warm stream matches current output key and is running | Reuse it and mark playback started |
| Warm stream matches but is paused | Call `play()`, mark it running, and reuse it |
| Warm stream does not match current output key | Release it before building a new stream |
| Watchdog observes no `stream_play_returned_ms` | Keep observing until the bounded observe window expires; do not rebuild before play has returned |
| Watchdog observes `stream_play_returned_ms` but callback grace has not elapsed | Keep observing; do not rebuild inside the grace window |
| Watchdog first fires after play returned, callback grace elapsed, no callback/progress exists, and the stream is already marked running | Park the old active stream, clear active stream diagnostics, increment recovery, then rebuild without replay |
| Watchdog first fires after play returned, callback grace elapsed, no callback/progress exists, and the stream is not marked running | Replay the compatible warm stream once, reset play timing, and do not increment recovery if progress resumes |
| Watchdog confirmation fires after replay and still no callback/progress exists | Park the old active stream, clear active stream diagnostics, increment recovery, then rebuild |
| Watchdog wakes after later resume/play reset first-callback timestamps but `playback_progress_generation` matches | Do nothing; the load generation already proved progress |
| Watchdog observes current-generation `output_callback_after_play_ms` but no position progress | Do not rebuild the output stream; the callback is alive, so the stall belongs to buffering/state/progress diagnostics instead of CPAL recovery |
| Watchdog fires for stale generation, paused/stopped playback, or after progress | Do nothing |
| Parked stream exists while playback is active | Keep it parked; do not drop it in the active command window |
| Playback becomes inactive or thread exits | Release parked streams and increment release diagnostics |

#### 5. Good/Base/Bad Cases

- Good: A streaming load starts on a warm compatible shared stream without
  rebuilding CPAL output.
- Good: A delayed watchdog for an already-progressed load does not rebuild just
  because a later resume/play command reset `first_callback_after_play` and
  `first_position_advanced`.
- Good: If the warm stream stops producing callbacks, recovery parks the old
  stream and starts a fresh output stream without blocking the command thread on
  CPAL drop.
- Base: Exclusive WASAPI remains owned by the WASAPI backend and does not use
  the CPAL parked-stream path.
- Bad: Dropping or pausing old CPAL streams while active playback commands are
  still running can reintroduce seek/load progress timeouts.

#### 6. Tests Required

- Command handler tests must cover recovery flow and warm stream matching.
- Command handler tests must cover stale, progressed, waiting-for-play,
  waiting-for-callback-grace, and real-stuck recovery decisions.
- Command handler tests must cover already-running stalled streams rebuilding
  without replay while non-running streams still replay first.
- Loading tests must cover the streaming watchdog observer stopping for stale,
  paused, and progressed loads, waiting while stream play has not returned, and
  sending only after the post-play grace window elapses.
- State, command handler, and loading tests must cover generation-level progress
  surviving a later `mark_stream_play_returned()` reset.
- Command handler and loading tests must cover current-generation output callback
  heartbeat suppressing output-stream recovery without marking playback progress.
- Runtime diagnostics must expose active stream key, recovery counters, and
  parked stream counters, including `playback_progress_generation` and callback
  heartbeat/silence counters.
- Real-file stress should cover repeated load/resume/seek with
  `AUDIO_STREAMING_FIRST_BUFFER=true` and memory-mode streaming.
- `cargo check -p sumi-api-server --bin audio_server`, `cargo test --lib`, and a release real-file
  benchmark must pass after changing this path.

#### 7. Wrong vs Correct

#### Wrong

```rust
fn recover_playback(&mut self, shared_state: &SharedState) -> AudioCommandFlow {
    release_output_stream(self.stream, shared_state);
    AudioCommandFlow::StartPlayback
}
```

This can block the command thread on CPAL stream drop before the replacement
stream reaches `output_prepare_started`.

#### Correct

```rust
fn recover_playback(&mut self, shared_state: &SharedState) -> AudioCommandFlow {
    park_output_stream_for_recovery(self.stream, self.parked_streams, shared_state);
    AudioCommandFlow::StartPlayback
}
```

The replacement stream is built first; parked streams are released only after
playback is inactive or the audio thread exits.

---

## Realtime DSP chain construction contract

### 1. Scope / Trigger

Apply this contract when building, rebuilding, or replacing a `DspChain` for the
realtime callback, when adding a stage that carries its own sample-rate or
kernel state, or when changing convolver kernel publication.

This boundary exists because `audio-engine-core` owns stage behavior while the
application owns chain assembly, chain lifetime, and control-plane publication.
A mistake here is silent: audio keeps flowing, but a stage stops contributing.

### 2. Signatures

```rust
pub fn build_dsp_chain(/* ... */) -> Result<(DspChain, ConvolverChainRegistration), String>;

pub fn register_convolver_control(
    &self,
    registration: ConvolverChainRegistration,
    sample_rate_hz: u32,
);
```

### 3. Contracts

| Boundary | Contract |
| --- | --- |
| Chain rate publication | After adding every stage, call `chain.set_sample_rate(rate)` and propagate the error. `DspChain::add` validates that a stage is 1:1 at the chain rate but does **not** push that rate into the stage. |
| Stage-local rate state | Assume any stage may carry its own rate field initialized to a core-internal default (`ConvolverProcessor::new` hardcodes 44_100 Hz). A stage whose rate disagrees with its published kernel may pass audio through untouched instead of failing. |
| Registration lifetime | Track a convolver registration by the owning chain's actual lifetime, using an application-owned liveness flag dropped with the chain. Never prune by `ConvolverControl::is_quiescent()`: it is core's teardown check for a *stopped* publisher set and is also true for a live-but-idle chain that has no kernel yet. |
| Registration coupling | A control handle must not be registrable without its liveness signal. Return them together from chain construction. |
| Pruning a dead entry | Drain `reclaim_retired()` before dropping the registration so the consumer's last parked kernel is freed on the control thread. |
| Publication ordering | Publish the kernel into every live registration before enabling, and disable before dropping, so a consumer never observes `enabled == true` with no kernel or the inverse. |
| Kernel domain | Publish one kernel instance per live chain in that chain's own rate domain. |
| Before first playback | `from_params(...) -> Self` creates format-independent control state without a chain. IR/FIR may be published before registration; the first registered chain must adopt the merged kernel. |
| Requested/fallback stream | Build a fresh chain after the playback plan is known. Use the callback's channel geometry and the source rate, before output resampling. Never consume a default-format startup chain. |
| Disposal thread | Kernels are reclaimed only on the control thread. The audio thread may retire, never free. |
| Wrapping a core processor | A wrapper must forward every trait method the wrapped type overrides. An unforwarded override silently degrades to the trait default. Re-claim marker traits such as `FixedInPlaceProcessor` explicitly, and preserve `name()` so stage identity and canonical order are unchanged. |
| Construction failure | `DspChain` construction is fallible. Every call site must propagate without panicking and without installing a partially built chain. |
| Realtime stage failure | The callback cannot log or propagate. Count a rejected rate change, failed reset, or failed process through `SharedState::mark_dsp_stage_error()` and surface that counter in the diagnostics plane. A counter no reader consumes is not observability. |

### 4. Validation & Error Matrix

| Condition | Required behavior |
| --- | --- |
| Chain built at a rate other than a stage's internal default | The stage still applies its effect; a rate mismatch must not silently become passthrough |
| `chain.set_sample_rate` rejects the rate | Propagate the error; do not install the chain |
| A second chain registers while the first is alive but idle | Both registrations survive |
| A chain is genuinely dropped | Its registration is pruned and drained on the next registration, not retained forever |
| A kernel is published after a later chain registered | Every live chain, including the original, receives it |
| Realtime `set_sample_rate` / `reset` / `process` fails | Previous chain state stays in place and `mark_dsp_stage_error()` is called |
| First track differs from startup defaults | Mono/stereo at 44.1/48/96 kHz all process without channel mismatch, including the first callback |
| IR/FIR loaded before a chain exists | First-chain registration seeds the merged kernel and preserves control parameters |

### 5. Good/Base/Bad Cases

- Good: the builder adds stages, publishes the chain rate, and returns the chain
  with its convolver registration; a 48 kHz chain convolves.
- Base: a chain built at the stage's internal default rate also works, and must
  not be used as evidence that rate publication is unnecessary.
- Bad: relying on `DspChain::add` to propagate the rate. Convolution then works
  at 44.1 kHz and is silently inaudible at 48/96 kHz.
- Bad: pruning registrations by `is_quiescent()`. A track load registers a new
  chain, evicts the live one, and a later IR load publishes into nothing.
- Bad: reusing a startup stereo chain for first mono playback, even with EQ
  disabled; channel validation still rejects it and later stages are skipped.

### 6. Tests Required

- A chain built at each supported rate (44.1/48/96 kHz) actually applies a
  published kernel.
- Registering a second chain keeps a live-but-idle chain registered, and a kernel
  published afterwards reaches it.
- A dropped chain's registration is pruned.
- Pre-play volume plus non-identity IR/FIR must produce the expected signal on
  the first stream chain, with unrelated effects disabled for a known gain.
- `tools/performance/native/dsp_formats.py --server <candidate> --out <fresh>`
  covers six cold formats and twelve warm transitions on actual output streams.
  Require nonzero callback/position progress and zero DSP errors, including the
  interval from before load to first steady sample. Direct-chain tests alone
  do not cover runtime selection. Preserve the failing-binary control.
- Retired kernels are reclaimed off the audio thread and adoption does not stall
  on retirement backpressure.
- Realtime tests must baseline against the **no-kernel passthrough** output, never
  against silence, and must use a non-identity kernel. A convolver with no kernel
  is a passthrough, and a single-frame unit impulse is the identity filter, so
  either choice makes the assertion tautological.
- Run `cargo test --lib player::callback`, `cargo clippy --workspace
  --all-targets --locked`, and the callback chain/output-path benchmark gates
  after changing this path.

### 7. Wrong vs Correct

#### Wrong

```rust
chain.add(ConvolverProcessor::new(control.clone())?)?;
// Stage keeps its internal 44_100 Hz default; a 48 kHz kernel never matches.
Ok((chain, control))
```

```rust
// `is_quiescent()` is true for a live chain that has no kernel yet.
controls.retain(|(existing, _)| !existing.is_quiescent());
```

#### Correct

```rust
chain.add(TrackedConvolverProcessor { inner, alive })?;
chain
    .set_sample_rate(sample_rate)
    .map_err(|error| format!("Failed to set DSP chain sample rate: {error}"))?;
```

```rust
controls.retain(|existing| {
    if existing.chain_is_alive() {
        return true;
    }
    while existing.control.reclaim_retired() {}
    false
});
```

---

## Shared resample driver contract

### 1. Scope / Trigger

Apply this contract when a path needs to resample PCM: the realtime callback, the
WASAPI loop, the streaming worker, gapless preload, offline decode, or a
benchmark. `audio-engine-core` 2.1 exposes `StreamingResampler` through the
unified `StreamingProcessor` contract, where the caller owns input and output
storage and must advance from the returned `ProcessProgress`.

### 2. Signatures

All resampling goes through `crates/sumi-application/src/player/resample_stream.rs`:

```rust
pub(crate) fn max_output_samples_for_input(
    resampler: &StreamingResampler,
    input_frames: usize,
    channels: usize,
) -> Result<usize, String>;

pub(crate) fn input_frames_for_output_frames(
    resampler: &StreamingResampler,
    output_frames: usize,
) -> usize;

pub(crate) fn resample_into(/* caller-owned output */) -> Result<usize, String>;
pub(crate) fn drain_into(/* caller-owned output */) -> Result<(usize, bool), String>;
pub(crate) fn resample_append(/* reused scratch + owned buffer */) -> Result<(), String>;
pub(crate) fn flush_append(/* reused scratch + owned buffer */) -> Result<(), String>;
```

### 3. Contracts

| Boundary | Contract |
| --- | --- |
| Single driver | This module is the only place that drives the resampler loop. No path may re-derive frame accounting inline. |
| Allocation | Nothing in the driver allocates. Callers supply preallocated storage, which is what keeps the audio callback allocation-free. |
| Output sizing | Size caller storage with `max_output_samples_for_input`, which mirrors the core's exact rational ceiling plus its fixed backend burst allowance. Do not hand-derive a ratio. |
| Demand sizing | `input_frames_for_output_frames` is an estimate only. The authoritative accounting is each call's returned progress; never treat the estimate as exact. |
| Realtime reserve | Reserve callback output storage off-thread against the same input bound the render loop caps input to, so the reserve cannot go stale. |
| Realtime reuse | In the callback, reuse the reserved buffer via `clear()` + `resize(capacity)` + `truncate(produced)`. `resize` to exactly the current capacity does not reallocate, and `truncate` on a non-`Drop` element type only sets the length. |
| Capacity exhaustion | Return an error rather than silently dropping or duplicating input frames. |
| Resampler replacement | Never swap the resampler inside the callback; a new rate domain requires a new reserve computed off-thread. |
| Default backend | Core defaults select `rubato` (pure Rust CoreSinc in 2.1). Test `RESAMPLER_BACKEND_NAME == "rust"` and verify that neither `soxr` nor `libsoxr-sys` appears in the resolved dependency graph. |
| Resampled PCM cache | No application-owned disk cache is active. Keep cache policy with the component that owns any future cache; do not retain readers for removed pre-release formats. |
| Adapter memory | `working_buffer_bytes` counts reusable adapter PCM scratch only; core 2.1's Rust backend returns zero. Test exact ledger deltas across seek and teardown; do not infer zero total resampler memory (kernel/history setup storage is separate). |

### 4. Validation & Error Matrix

| Condition | Required behavior |
| --- | --- |
| Output storage smaller than the per-call bound | Return an error; do not partially consume input |
| Zero `from_rate` or `to_rate` | Demand sizing degrades to the requested frame count instead of dividing by zero |
| Capacity arithmetic overflows | Return an error before allocating or indexing |
| Tail drain reaches the terminal state | Report it so the caller stops calling |

### 5. Good/Base/Bad Cases

- Good: the callback holds one reserve sized for the worst supported ratio and
  resamples with no allocation across thousands of blocks.
- Base: an offline decode path uses the `*_append` helpers with reused scratch, so
  it allocates once rather than per chunk.
- Bad: computing `input * to_rate / from_rate` inline at a call site. It drifts
  from the core's ceiling plus burst allowance and eventually truncates audio.

### 6. Tests Required

- A no-realloc test that drives the callback path for many iterations at a
  worst-case ratio (for example 8 kHz to 384 kHz) and asserts capacity never grows.
- A capacity-exhaustion test asserting an error rather than silent frame loss.
- Leftover parking/draining must preserve exact frame accounting across block
  boundaries.
- Compare complete output including tail across input chunk boundaries for
  up/downsampling and supported phase modes; repeated final drain is empty.
- Keep the `assert_no_alloc` debug wrapper active on the output stream path.
- Run `cargo test --lib player::callback` and the
  `audio_resampler_streaming_perf` and `audio_callback_output_path_perf` gates
  after changing this driver.

### 7. Wrong vs Correct

#### Wrong

```rust
let out_frames = input_frames * to_rate as usize / from_rate as usize;
let mut output = vec![0.0f64; out_frames * channels]; // allocates in the callback
```

#### Correct

```rust
let capacity = resample_stream::max_output_samples_for_input(resampler, input_frames, channels)?;
// reserved off-thread; reused here without allocating
scratch.clear();
scratch.resize(scratch.capacity(), 0.0);
let produced = resample_stream::resample_into(resampler, input, &mut scratch[..capacity], channels)?;
scratch.truncate(produced);
```

---

## Testing Requirements

### Unit tests

- Each `processor/` module should have `#[cfg(test)] mod tests`
- Use `AppDatabase::in_memory()` for database tests
- Use `assert!((value - expected).abs() < 1e-10)` for floating-point comparisons

Projection/model tests construct explicit input snapshots without starting an
`AppRuntime`. Runtime startup, service subscriptions and device interaction stay
in their integration tests. Schema layout assertions live in `app_database::schema::tests`;
database entry-point tests exercise connection behavior and domain operations.
See [test execution guide](../../../docs/testing.md) for ordinary, Loom, fixture,
device and performance suites. Ignored acceptance tests keep explicit entrypoints
and prerequisites; a normal workspace test run does not execute them.

Use the smallest verification that covers the changed behavior and its risks.
Run focused checks after a local fix; use the workspace suite for broad changes.
Classify failures before changing production code or test expectations. Do not
repeat an unchanged broad suite just to make a flaky test pass.

### What to test

- DSP processor enable/disable/bypass behavior
- Database CRUD operations (create, read, update, delete)
- Config parsing and validation (clamping, defaults)
- Path security validation

### Test structure

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_feature_name() {
        // Arrange
        let mut proc = MyProcessor::new();

        // Act
        let result = proc.process(&mut buffer, 2);

        // Assert
        assert_eq!(result, ProcessResult::Ok);
    }
}
```

---

## Code Review Checklist

- [ ] No allocations in audio callback path
- [ ] No mutex/lock in audio callback path
- [ ] A newly built `DspChain` publishes its sample rate to its stages
- [ ] Convolver registrations are pruned by chain liveness, not `is_quiescent()`
- [ ] New realtime diagnostic counters have an actual reader
- [ ] All numeric user inputs are clamped
- [ ] All errors have context (`.map_err()` with description)
- [ ] Lock-free params used for audio thread communication
- [ ] Server handlers do not re-enter `data.player.lock()` via helper calls
- [ ] No duplicate type definitions (check `config.rs` and `processor/` for conflicts)
- [ ] `#[cfg(windows)]` used for Windows-specific code
- [ ] Tests exist for new DSP processors or database operations
- [ ] `validate_path()` used for any user-provided file paths

---

## Concurrency Model

| Component | Thread | Synchronization |
|-----------|--------|-----------------|
| Server handlers | actix-web async workers | `Mutex<AudioPlayer>` (parking_lot) |
| Audio callback | Dedicated cpal thread | Lock-free atomics only |
| Spectrum analyzer | Dedicated thread | `crossbeam::channel` |
| Background analysis | Tokio `spawn_blocking` | `Semaphore` for concurrency limit |
| Shared state | Any | `Arc<T>` for sharing, `Mutex<T>` for mutation |

---

## Realtime benchmark gate contract

Canonical real benches (`audio_callback_chain_perf`, `audio_callback_output_path_perf`,
`audio_resampler_streaming_perf`, `audio_spectrum_handoff_perf`, `source_seek_perf`)
follow the shared gate contract in `crates/sumi-bench/src/bench_gate.rs` (PERF-001 remediation):

For Windows release benches, use `scripts/run-release-bench.ps1`. Cargo forces
bench dependencies to unwind; the wrapper temporarily aligns the selected
profile's normal library with that policy, then passes `-C panic=abort` only to
the final bench executable and restores the environment. Otherwise the root's
`cdylib` + `rlib` outputs collide across panic variants and can produce distinct
`serde_core` identities even at the same package version. Do not mask this with
duplicate DTOs or custom serialization. Production release profile settings stay
in Cargo.toml; the wrapper override is scoped to its bench build.
The default target is `<CARGO_TARGET_DIR or target>/benchmarks`, because Cargo
also emits companion binaries for benches. Explicit `-TargetDir` must point to
an isolated bench directory. Do not overwrite a production server with a bench
profile artifact. An originally absent panic override must be removed from the
process environment, not restored as an empty string (new PowerShell/.NET can
preserve that empty value and Cargo rejects it).

- **Report** (no flag): complete measurements, no verdict, never fails on timing.
- **`--check`**: deterministic integrity (finite/positive/non-empty); failure = exit 3.
  `bench_gate` accepts only `--check` for deterministic integrity or `--gate` for timing budgets. Rejecting `--enforce` prevents a removed alias from silently falling back to Report. Standalone benches may define unrelated measurement-specific flags.
- **`--gate`**: budget gate against `crates/sumi-bench/benches/gate-specs/<bench>.gate.json`
  (override with `--gate-spec <path>`). Exit 0 passed, 1 budget failed,
  2 unsupported env / misconfigured spec, 3 integrity failed.
- Budget verdicts are host-sensitive: the spec's `environment.class` must match
  `BENCH_GATE_ENV_CLASS`; a mismatched host is `unsupported` (exit 2), never passed.
- `--gate-self-test` runs canned pass/fail/unsupported verdicts without measuring.
- Machine-readable verdicts: stdout line `bench_gate verdict=<v> bench=.. mode=.. reason=..`;
  `audio_callback_output_path_perf --report <path>` embeds a `gate` object
  `{mode, verdict, reason, exit_code}` in the JSON report.
- Sumi latency benchmark folds enabled stability/control sub-gates into
  `summary.pass` with `failure_reasons`; `pipeline-v2-playback-matrix.cjs`
  classifies sub-gate failures as failed rows.
- `source_seek_perf` (PERF-002) adds a deterministic **relative guard** inside
  Check/Gate: `persistent p50 <= reopen p50 + 2 ms` — a structural invariant,
  not a budget. `--gate` also evaluates absolute `budget_ns` for
  `persistent_seek_p99_ns` / `reopen_probe_p99_ns` from its gate spec.
  Local-only scope: never claim remote-fetch or device-audible latency
  evidence from this bench.

Gate specs must declare measurable budgets (`metrics`) and a budget provenance;
specs with empty metrics are rejected. Do not label report-only runs as gates:
"the command proves reachability, not regression protection" unless run with
an approved-env gate spec.

## Performance artifact provenance contract (PERF-005)

Every machine-readable performance artifact (Rust bench JSON, Electron/Sumi
report JSON, native launch metadata) carries a versioned provenance block:

- **Location**: Rust `crates/sumi-bench/src/bench_provenance.rs` · Node
  `tools/performance/scripts/shared/provenance-utils.cjs` — implementations MUST stay field-
  and semantics-identical; cross-family fingerprints are computed over the
  same normalized `git status --porcelain` lines (CRLF-stripped, sorted).
- **Schema**: `schemaVersion: 1` with `source {gitHead, dirty, dirtyFingerprint,
  branch}`, `build {profile, toolchain, binary{path, sha256}}`, `host {os, arch,
  cpuClass}`, `fixtures[{name, sha256}]`, `runtime` (Node-only, null in Rust),
  `workload`, `attribution`. Additive evolution only: new fields may be added;
  existing field VALUES must not change meaning within a schema version.
- **Privacy**: `dirtyFingerprint` is a SHA-256 over normalized porcelain lines —
  a hash, never an embedded path list. File paths are recorded repo-relative
  only. No tokens, credentials, or unrestricted user paths in artifacts.
- **Comparability**: two artifacts are comparable only when schemaVersion,
  `gitHead`, and `dirtyFingerprint` all match (plus, when present, host
  os/arch, binary SHA-256, and same-named fixture hashes). Same `gitHead` but
  different `dirtyFingerprint` → `dirty-tree-differs` → incomparable.
  `compareProvenance` (Rust + Node) implements this; do not hand-roll.
- **Writing**: every report writer calls `attachReportProvenance(report,
  {...})` (or `bench_provenance::collect` in Rust) before writing; native
  launcher merges `provenance-utils.cjs --emit-git-fields` output into
  `launch-meta.json`.
- Legacy `generated_at` fields are frozen and left untouched.

---

## Dependencies

### Release allocation evidence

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

### Dependency selection

| Crate | Purpose | When to use |
|-------|---------|-------------|
| `parking_lot` | Mutex/RwLock | All mutex needs (faster than std, no poisoning) |
| `crossbeam` | Channels, scoped threads | Thread communication |
| `atomic_float` | Atomic f64/f32 | Lock-free float sharing |
| `arc-swap` | Lock-free Arc swapping | Large buffer swapping |
| `thiserror` | Error enums | When structured error variants needed |
| `serde` / `serde_json` | Serialization | All JSON handling |
| `rusqlite` | SQLite | All database operations |
| `log` | Logging facade | All logging (use `log::info!`, `log::warn!`, etc.) |

## Refactor Defaults

Refactor along business ownership and actual caller boundaries, not file size alone. Prefer the smallest direct design that makes state ownership, validation, and side effects explicit. Extract shared logic only when its behavior and invariants are genuinely the same; do not add generic layers or wrappers for hypothetical reuse. For this unreleased product, update active in-repository callers and delete superseded code rather than preserving old-version shims. A file split counts as a refactor only when it clarifies or changes responsibility ownership, not when it merely relocates code.

When reviewing or refactoring, distinguish maintainability issues from hypothetical failures. Do not add defenses for states no real producer or caller can reach, especially when those branches change supported behavior or prevent a valid workflow.

Validate external input once at the boundary and convert it into typed domain values. Keep state transitions testable apart from I/O. Use guard clauses, named constants, enums, bounded workers, and event-driven waits where they clarify the contract; do not replace an unnecessary wait with a polling loop or introduce locks in the real-time callback. Log errors once at the owning boundary with enough operation context to trace them; never swallow failures or recover panics into apparently valid state.

Use characterization tests for behavior-changing cuts and add regression tests for demonstrated failures. Enforce the project's formatter, Clippy, and Python linter in CI. Measure performance changes with representative workloads; use batching, paging, bounded caches, and allocation profiling where observations show repeated work or resource pressure, rather than adding speculative caches.
