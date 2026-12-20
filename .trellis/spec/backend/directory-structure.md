# Directory Structure

> How backend code is organized in this project.

---

## Overview

The root is a virtual Cargo workspace with Rust 1.100.1, one workspace lockfile and shared
release settings (thin LTO, 16 codegen units, unwind). The default member is the
single-process GPUI desktop. The product is an end-user player client, not a
general HTTP/WebSocket audio server. The retired API host, raw proxy and its
exclusive build/measurement entrypoints are removed. Tool or smoke references
do not establish a separate product requirement. See the root README for the
current product boundary. Core remains a separate pinned Git dependency.

Shared direct dependency versions and default-feature policy live in the root
`[workspace.dependencies]`; members select their own features. All first-party
workspace members use edition 2024, declared in each crate's manifest.
GPUI patches retain stable source paths for offline builds;
their provenance, omitted publication files and verification command are owned
by [vendor/README.md](../../../vendor/README.md). The separate `gpui-base` lockfile
only supports its documented standalone regressions, not workspace resolution.

## Directory Layout

```text
Cargo.toml / Cargo.lock / rust-toolchain.toml
apps/
  desktop-gpui/src/       # GPUI views, typed projection, owned desktop runtime
crates/
  sumi-application/
    src/application/     # Typed application services, jobs, events, lifecycle
    src/player/          # AudioPlayer, callback, decoder/output worker ownership
    src/app_database/    # SQLite application state
    src/audio_settings.rs # Single-writer settings coordinator
    src/download/        # Download models shared by services and persistence
    src/app_database/schema.sql # Canonical current SQLite schema
  sumi-bench/            # Rust benchmark targets and shared reporting support
  sumi-ncm-api/          # NetEase protocol and transport
  sumi-qq-api/           # QQ Music endpoints and response envelopes
  sumi-kugou-api/        # Kugou endpoints and response envelopes
  sumi-provider-http/    # Bounded HTTP response decoding and error types
  sumi-mcp/              # Streamable HTTP adapter over AppServices
  windows-runtime-stage/ # Windows PE dependency closure verification
scripts/                 # Workspace build and staging entrypoints
tools/performance/       # Optional measurement tooling
```

`app_database.rs` owns connection/schema initialization and declares focused SQL
domains. Startup cleanup lives in `app_database/maintenance.rs`. WebDAV
source CRUD stays in `application/webdav.rs`; remote browse orchestration and
path validation live in `application/webdav/browse.rs`.

The GPUI desktop depends on `sumi-application`, which provides typed application
services, persistence and playback runtime rather than the desktop executable
or generic DSP primitives. The desktop owns the process runtime and passes
explicit options to `AppRuntime`. The optional MCP adapter exposes only its
declared tool surface; it is not a general HTTP/WS application API.

`audio-engine-core` is not in this tree. It is pinned in `[dependencies]`:

```toml
audio-engine-core = { git = "https://github.com/Asaiuta/audio-engine-core", rev = "dbe2ed9d676f3220a5d7743dbd151ca46b552442" }
```

A local checkout may exist for reading. Do not replace the pinned Git dependency
with a local path override or edit cached Core sources.

---

## Module Organization

For the current refactor, prefer modules within the existing crates. If a new
workspace crate would enforce a meaningful ownership or dependency boundary,
propose that boundary and get the user's approval before changing the workspace.

### Top-level modules in `crates/sumi-application/src/`

- **Single-responsibility files**: Each `.rs` file at the top level handles one domain concern (config, settings, database, etc.)
- **Submodule directories**: Application and playback domains use directory modules (`application/`, `player/`) for larger responsibilities
- **Conditional compilation**: `wasapi_output.rs` uses `#[cfg(windows)]`
- **Workflow submodules**: keep stable domain entry points in `application/diagnostics.rs` and `application/ncm/resolution.rs`; place substantial playback projections, phase timing, or resolution stages in private child modules. Database cleanup orchestration belongs under `app_database/library_memberships/cleanup/`, where its staged SQL remains inside the caller's transaction.
- **Application workflows**: `application/bootstrap.rs` assembles runtime state; `application/restoration.rs` restores persisted domain state into that runtime. Provider payload mapping belongs under `application/catalog/parsers/`, with `common.rs` limited to parsing behavior shared across providers. `application/queue.rs` owns shared queue service types and coordination; `queue/persistence.rs` owns durable queue reads and edits, while `queue/playback.rs` owns play/previous/next and preload promotion.
- **Player preload**: `player/preload.rs` owns player-side gapless setup, cancellation and readiness; `application/playback/queue_preload.rs` owns persistent queue selection, source resolution, row status and retry policy. Configuration application remains in `player/playback_config.rs`.

### Core dependency boundary

- **Core crate**: App-agnostic decoder, DSP, resampler, loudness, pipeline, and audio-thread helpers belong in the `audio-engine-core` repository, behind its pinned revision. Changing them is a separate task in that repository followed by a deliberate revision bump here.
- **Application crate**: Keep playback, database, provider policy, settings and runtime ownership in `crates/sumi-application`. Native views belong in `apps/desktop-gpui`; protocol-specific behavior belongs to an explicitly supported adapter such as `crates/sumi-mcp`.
- **Adapters**: Application code adapts to the core's current API. Do not add a local shim that re-creates a removed core API; migrate the call sites instead.
- **Re-exports**: The app library, config, diagnostics and runtime modules re-export core types to preserve the app-facing API. Do not add new compatibility layers unless a current compile boundary requires them.
- **Canonical owners (core 2.1)**: Analysis types live in `analysis`, loudness persistence in `loudness_db`, block views in `audio_block`, scalar DSP helpers in `dsp`, and decode diagnostics in `decode_budget`. The unused AutoMix application service/cache and `audio-automix` dependency are removed; the unconnected settings UI remains. The Apple and Linux task-poll patches are retained as archived source records, excluded from the Windows workspace patch set, and are not in its target dependency graph.
- **Resampling**: Keep core default features (`http`, `loudness-db`, `rubato`). In v2.1, `rubato` selects the pure Rust CoreSinc implementation (`RESAMPLER_BACKEND_NAME == "rust"`). Do not enable `soxr` transitively; it would take precedence over the default backend.
- **Build scripts**: The root has no native-link `build.rs`. Verify the linked PE with `windows-runtime-stage`; no unconditional SoXR installation or DLL staging.
- **Revision bumps**: Migrate call sites and lockfile together, then verify all targets and the resolved feature graph. Keep dependency changes scoped to the upgrade; do not edit cached core sources.

### Library scan workers

`application/analysis/library_worker.rs` coordinates local scan threads, backpressure,
cancellation, progress and final publication. Its `discovery`, `probe`, `cue` and
`writer` children own path discovery, metadata preparation, read-only CUE preparation
and version-checked database commits respectively. The private `library_worker/webdav.rs` owns WebDAV
traversal, remote probing and remote scan policy; both publish through the same
scan scheduler and finalization boundary. Local sidecar cover discovery, reads,
scan-cache writes and cover metadata enrichment belong to
`application/assets/local_cover.rs`, shared by scanning and asset refresh; the
scan worker does not own cover I/O.

### Audio thread output watchdog

`player/audio_thread/output.rs` owns endpoints, negotiation, parked streams and
output health. Its watchdog owns heartbeat and stall retry policy.
`audio_thread/sessions.rs` independently owns active/pending streaming sessions,
deferred publication, seek preparation and producer retirement. The runtime
coordinates both owners and joins output callbacks before clearing session
publications at shutdown. Neither owner absorbs the other's resource lifetime.

### Playback callback ownership

`player/callback/mod.rs` is the realtime entry and constructs per-output storage
off the callback thread. `CallbackScratch` composes four owners; it does not
expose a flat shared bag of streaming and output fields.

| Owner | Responsibility |
|------|------|
| `callback/source.rs` | PCM-window reader, generation and resident-seek identity, prepared stretch delivery and source-rate PCM buffer |
| `callback/output.rs` and `output/clock.rs` | Output-rate leftover cursor, preallocated final buffer, resampling, finite-tail drain, consumed-output clock and final noise shaping |
| `callback/transport.rs` | Seek position publication, preload claim/activation, manual next outcome and bounded EOF wait |
| `callback/spectrum.rs` | Post-output batches, demand flag and sequence continuity |
| `callback/stages.rs` | Realtime adoption/retirement and reset of prebuilt stages |
| `callback/render.rs` | Coordinates source read, loudness gain, source-rate DSP and output delivery |
| `dsp/` | Control-side chain construction, live convolver registration and EQ/kernel publication; its EQ stage adapter only performs bounded atomic handoff on the callback |

Keep control-side allocation and mutexes out of callback ownership. Resampler
storage is reserved when constructing the output stream; source and output
buffers are reused during rendering. Retired chains/windows remain queued for
off-thread reclamation. A same-format gapless activation replaces the source
reader while preserving running DSP, resampler history and output-clock spans.
Seek/generation changes clear the output owner's leftovers and clock together.

Tests live under the owner or `callback/tests/`; test helpers are not alternate
production render entry points. Changes to these boundaries update the active
CPAL, WASAPI and benchmark callers directly.
The unused offline `normalize_channels` export and the duplicate
`build_dsp_chain_with_eq_preamp` builder are removed. `build_dsp_chain` receives
the EQ preamp explicitly and has no unused output-noise-shaper parameter.

### Naming conventions

- **Files**: `snake_case.rs` (e.g., `audio_thread.rs`, `lockfree_params.rs`)
- **Modules**: Match file names, declared in parent `mod.rs`
- **Re-exports**: `lib.rs` re-exports key types for external consumers; submodule `mod.rs` re-exports for internal convenience

### Adding a new module

1. Create a module under its owning package; domain services belong in `sumi-application/src/application`
2. Add `pub mod new_module;` to `crates/sumi-application/src/lib.rs`
3. Add re-exports to `crates/sumi-application/src/lib.rs` if the type is part of the public API
4. If it is a reusable DSP processor, it belongs in the `audio-engine-core` repository, not here. Add it there, release a revision, then bump the pin.

---

## Key Patterns

### DSP Processor Structure

Each processor in the core repository's `src/processor/` follows this pattern:
1. Core struct with state (e.g., `Saturation`, `Crossfeed`)
2. `mod.rs` re-exports it
3. A corresponding lock-free params struct in `lockfree_params.rs` (e.g., `AtomicSaturationParams`)
4. A `StreamingProcessor` adapter in `adapters.rs` (e.g., `SaturationProcessor`). Stages valid for fixed in-place 1:1 execution also implement `FixedInPlaceProcessor`, which `DspChain::add` requires.

---

## Examples

- **Well-organized processor**: the core repository's `src/processor/saturation.rs` (core logic) + `lockfree_params.rs` (atomic params) + `adapters.rs` (trait impl)
- **Clean module re-exports**: the core repository's `src/processor/mod.rs` (core processor types) and `crates/sumi-application/src/lib.rs` (root app-facing API)
