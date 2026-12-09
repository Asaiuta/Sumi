# GPUI Apple task-poll guard

This directory vendors `gpui-pre-apple` 0.3.12 (Apache-2.0), from the crates.io archive with SHA-256 `a460605ec4e8cbcc9b213462a84b1d6cc3efe4ed8f0e18669659f07b2d5c6aec`. The upstream GPUI source revision is `d2a4fb6ded7c470be25d1541281da3882495b65b`. `upstream-manifest.json` records sizes and SHA-256 hashes of the unmodified package files.

The dispatcher patch replaces the manual timing pair in `src/dispatcher.rs`'s trampoline with the public, doc-hidden `gpui::profiler::task_poll_guard` from the patched local `gpui-pre` package. This is not an API shim. The guard finalizes task timing during Rust unwinding; a panic still cannot unwind across the trampoline's `extern "C"` ABI boundary. `src/shaders.metal` also has an indentation-only local delta. The archived renderer ignores the shared monochrome-batch blend metadata and does not implement the Windows-only glyph effects.

`build.rs` reads shader type definitions from the sibling `../gpui-pre` patch,
removing the embedded `vendor/gpui` copy. All five source paths still participate
in Cargo's change tracking. cbindgen 0.28.0 produced byte-identical headers before
and after this change; macOS/iOS Metal compilation is not validated on Windows.
These patches must stay together in the repository layout. The publication
lockfile is omitted; use the repository workspace and its lockfile. See
[the vendor maintenance guide](../README.md) for the source and delta checks.
