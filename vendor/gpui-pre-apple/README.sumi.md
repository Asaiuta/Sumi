# GPUI Apple task-poll guard

This directory vendors `gpui-pre-apple` 0.3.12 (Apache-2.0), from the crates.io archive with SHA-256 `a460605ec4e8cbcc9b213462a84b1d6cc3efe4ed8f0e18669659f07b2d5c6aec`. The upstream GPUI source revision is `d2a4fb6ded7c470be25d1541281da3882495b65b`. `upstream-manifest.json` records sizes and SHA-256 hashes of the unmodified package files.

The sole source patch replaces the manual timing pair in `src/dispatcher.rs`'s trampoline with the public, doc-hidden `gpui::profiler::task_poll_guard` from the patched local `gpui-pre` package. This is not an API shim. The guard finalizes task timing during Rust unwinding; a panic still cannot unwind across the trampoline's `extern "C"` ABI boundary.
