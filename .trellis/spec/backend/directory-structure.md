# Directory Structure

> How backend code is organized in this project.

---

## Overview

The root is a virtual Cargo workspace with Rust 1.99.1, one lockfile and shared
release settings (thin LTO, 16 codegen units, unwind). The default member is the
single-process GPUI desktop. Core remains a separate pinned Git dependency.

## Directory Layout

```text
Cargo.toml / Cargo.lock / rust-toolchain.toml
apps/
  desktop-gpui/src/       # GPUI views, typed projection, owned desktop runtime
  audio-server/src/      # Optional authenticated Actix HTTP/WS adapter
    main.rs              # Server entrypoint
    server/              # Route declarations, wire DTOs, auth, WS serialization
crates/
  lyne-app/
    src/application/     # Typed application services, jobs, events, lifecycle
    src/player/          # AudioPlayer, callback, decoder/output worker ownership
    src/app_database/    # SQLite application state
    src/audio_settings/  # Single-writer settings coordinator
    migrations/          # Schema owned by lyne-app
    benches/             # Audio/application benchmarks
  audio-runtime-paths/   # Shared path and environment constants
  windows-runtime-stage/ # Windows PE dependency closure verification
scripts/                 # Workspace build and staging entrypoints
tools/performance/       # Optional measurement tooling
```

GPUI and the optional server both depend on `lyne-app`. The app crate has no
Actix dependency and builds as a Rust library; it has no Python/cdylib facade.
The server enables the app's narrow `http-adapter` feature for raw provider
passthrough. Production desktop has no service child, endpoint or socket.

`audio-engine-core` is not in this tree. It is pinned in `[dependencies]`:

```toml
audio-engine-core = { git = "https://github.com/Asaiuta/audio-engine-core", rev = "be7dad209be6dde2b73c210fdcd89950eb647192" }
audio-automix = { git = "https://github.com/Asaiuta/audio-engine-core", rev = "be7dad209be6dde2b73c210fdcd89950eb647192" }
```

A local checkout may exist for reading. Do not replace the pinned Git dependency
with a local path override or edit cached Core sources.

---

## Module Organization

### Top-level modules in `crates/lyne-app/src/`

- **Single-responsibility files**: Each `.rs` file at the top level handles one domain concern (config, settings, database, etc.)
- **Submodule directories**: Complex app/server domains (`server/`, `player/`) use directory modules with `mod.rs`
- **Conditional compilation**: `wasapi_output.rs` uses `#[cfg(windows)]`

### Core dependency boundary

- **Core crate**: App-agnostic decoder, DSP, resampler, loudness, pipeline, and audio-thread helpers belong in the `audio-engine-core` repository, behind its pinned revision. Changing them is a separate task in that repository followed by a deliberate revision bump here.
- **Application crate**: Keep playback, database, provider policy, settings and runtime ownership in `crates/lyne-app`. HTTP/WS envelopes belong in `apps/audio-server`; native views belong in `apps/desktop-gpui`.
- **Adapters**: Application code adapts to the core's current API. Do not add a local shim that re-creates a removed core API; migrate the call sites instead.
- **Re-exports**: The app library, config, diagnostics and runtime modules re-export core types to preserve the app-facing API. Do not add new compatibility layers unless a current compile boundary requires them.
- **Canonical owners (core 2.1)**: Analysis types live in `analysis`, loudness persistence in `loudness_db`, block views in `audio_block`, scalar DSP helpers in `dsp`, and decode diagnostics in `decode_budget`. AutoMix lives in the separate `audio-automix` package at the same revision.
- **Resampling**: Keep core default features (`http`, `loudness-db`, `rubato`). In v2.1, `rubato` selects the pure Rust CoreSinc implementation (`RESAMPLER_BACKEND_NAME == "rust"`). Do not enable `soxr` transitively; it would take precedence over the default backend.
- **Build scripts**: The root has no native-link `build.rs`. Verify the linked PE with `windows-runtime-stage`; no unconditional SoXR installation or DLL staging.
- **Revision bumps**: Migrate call sites and lockfile together, then verify all targets and the resolved feature graph. Keep dependency changes scoped to the upgrade; do not edit cached core sources.

### Naming conventions

- **Files**: `snake_case.rs` (e.g., `audio_thread.rs`, `lockfree_params.rs`)
- **Modules**: Match file names, declared in parent `mod.rs`
- **Re-exports**: `lib.rs` re-exports key types for external consumers; submodule `mod.rs` re-exports for internal convenience

### Adding a new module

1. Create a module under its owning package; domain services belong in `lyne-app/src/application`
2. Add `pub mod new_module;` to `crates/lyne-app/src/lib.rs`
3. Add re-exports to `crates/lyne-app/src/lib.rs` if the type is part of the public API
4. If it is a reusable DSP processor, it belongs in the `audio-engine-core` repository, not here. Add it there, release a revision, then bump the pin.

---

## Key Patterns

### DSP Processor Structure

Each processor in the core repository's `src/processor/` follows this pattern:
1. Core struct with state (e.g., `Saturation`, `Crossfeed`)
2. `mod.rs` re-exports it
3. A corresponding lock-free params struct in `lockfree_params.rs` (e.g., `AtomicSaturationParams`)
4. A `StreamingProcessor` adapter in `adapters.rs` (e.g., `SaturationProcessor`). Stages valid for fixed in-place 1:1 execution also implement `FixedInPlaceProcessor`, which `DspChain::add` requires.

### Server Handler Structure

Each handler group in `apps/audio-server/src/server/` follows:
1. `configure_routes()` function that registers `web::resource()` routes
2. Handler functions take `web::Data<AppServices>` as shared state
3. Request types use `#[derive(Deserialize)]`, response types use `#[derive(Serialize)]`

---

## Examples

- **Well-organized processor**: the core repository's `src/processor/saturation.rs` (core logic) + `lockfree_params.rs` (atomic params) + `adapters.rs` (trait impl)
- **Well-organized server group**: `apps/audio-server/src/server/playback.rs` (routes + handlers + request/response types)
- **Clean module re-exports**: the core repository's `src/processor/mod.rs` (core processor types) and `crates/lyne-app/src/lib.rs` (root app-facing API)
