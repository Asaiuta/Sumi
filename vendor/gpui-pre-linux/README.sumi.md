# GPUI Linux task-poll guard

This directory vendors `gpui-pre-linux` 0.3.12 (Apache-2.0), from the crates.io archive with SHA-256 `54bab418d0b7c027af9495f278619b46887362b3bd6446e246c87c5b0fa167df`. The upstream GPUI source revision is `d2a4fb6ded7c470be25d1541281da3882495b65b`. `upstream-manifest.json` records sizes and SHA-256 hashes of the unmodified package files.

The three source call sites use the public, doc-hidden `gpui::profiler::task_poll_guard` from the patched local `gpui-pre` package: two in `src/linux/dispatcher.rs` (worker and timer runnables), and one in `src/linux/platform.rs` (foreground idle runnable). The platform guard is scoped to drop before `after_runnable`, preserving the original timing boundary. This uses the existing API; no shim is added.
