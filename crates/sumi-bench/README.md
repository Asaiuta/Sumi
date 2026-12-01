# Sumi Rust benchmark suite

This crate owns the Rust benchmark targets and their shared gate and artifact-provenance code. The benchmark binaries depend on `sumi-application` and measure its public API or its narrow `player::bench_support` facade. The dependency points from the tooling crate to the application.

Build or run a target from the repository root through the Cargo wrapper, which keeps Cargo home, temporary files, and build output in the main checkout. For device-aware release runs, use `scripts/run-release-bench.ps1`.

```powershell
pwsh -NoProfile -File scripts/cargo.ps1 bench -p sumi-bench --bench source_seek_perf -- --help
```
