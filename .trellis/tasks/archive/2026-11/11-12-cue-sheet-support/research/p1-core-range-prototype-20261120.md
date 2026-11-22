# P1 Range Playback Evidence

2026-11-20. The prior prototype claims are not reproducible from the files and
locked dependency sources available in this task workspace. Treat its reported
decoder API, test results, and PCM comparison as unverified and exclude them
from acceptance evidence.

The workspace `Cargo.lock` pins `audio-engine-core` and `audio-automix` to
revision `be7dad209be6dde2b73c210fdcd89950eb647192`. The project-local Cargo
cache does not contain those git sources. `cargo metadata --locked --offline`
and `cargo check -p lyne-app --locked --offline` stop while resolving that
source, before Rust compilation begins.

P1 remains open. The production player bridge, queue handoff, playback clock,
seek, preload, and adjacent-segment PCM have not been verified against the
locked dependencies from this workspace.

## 2026-11-21 Consumer Recheck

The Core range API is now available at revision
`a4dc54c121289bc12270f95b592bcb9a279e12e3`
(`feat(decoder): add frame-range decode and AutoMix analysis`). Both
`audio-engine-core` and `audio-automix` in `crates/lyne-app/Cargo.toml` and
`Cargo.lock` resolve to this exact revision.

`cargo check --locked -p lyne-app` exited 0 with two existing unused-function
warnings. The `lyne-app` library tests passed with 782 passed and 5 ignored, and
the integration tests passed with 15 passed. Rust files changed for the
consumer update passed individual `rustfmt --check`; the crate-wide formatting
check remains blocked by unrelated dirty files. Build outputs and temporary
files stayed under
`D:\AI\AudioPlayer\.trellis\tmp\decoder-frame-range-api-20261121-a`.

These results verify dependency resolution, compilation, and the exercised
consumer tests. P1 remains open because production playback bridge, queue
handoff, playback clock, seek, preload, and adjacent-segment PCM have not yet
been verified end to end. The Core revision is committed locally and has not
been pushed.
