# Sumi Rust benchmark suite

This crate owns the Rust benchmark targets and their shared gate and artifact-provenance code. Most benchmarks call `sumi-application` production APIs or its narrow `player::bench_support` facade. `backend_library_scan_probe` and `queue_sparse_projection_probe` are local synthetic probes and do not measure production service paths.

`audio_callback_chain_perf` covers disabled and active DSP without an external IR.
Its former `active_dsp_with_convolver` case exercised the retired HTTP-only room-IR
path and is removed. `audio_convolver_perf` remains a processor microbenchmark;
production FIR EQ publication, rate handling and callback behavior are covered by
the application DSP tests and the explicit toolbox callback matrix. Their results
must not be relabeled as the retired scenario's performance baseline.

Build or run a target from the repository root through the Cargo wrapper, which keeps Cargo home, temporary files, and build output in the main checkout. For device-aware release runs, use `scripts/run-release-bench.ps1`.

Benchmark modes are shared through `bench_gate`:

- No mode flag reports measurements without timing verdicts.
- `--check` runs deterministic completeness, allocation, or quality checks where a target defines them. It does not apply host-sensitive latency thresholds.
- `--candidate-regression-check` opts into local candidate or relative comparison thresholds for targets that define them, including the persistent-versus-reopen seek comparison in `source_seek_perf`. These comparisons are exploratory and do not represent production performance gates.
- `--gate` is available only for `audio_callback_chain_perf`, `audio_callback_output_path_perf`, `audio_resampler_streaming_perf`, `audio_spectrum_handoff_perf`, and `source_seek_perf`, which have calibrated absolute-budget GateSpecs. Other targets reject it. `--gate-spec <path>` must be paired with `--gate`.
- The removed `--enforce` option is rejected. Use `--check` for deterministic checks or `--candidate-regression-check` for a target's local candidate or relative comparison.

`backend_library_scan_probe` measures a synthetic local scan and database pipeline. Its filename identifies it as a probe because the measured path does not call the production library scan service. `queue_sparse_projection_probe` measures local SQLite projection strategies against generated rows.

```powershell
pwsh -NoProfile -File scripts/cargo.ps1 bench -p sumi-bench --bench source_seek_perf -- --gate-self-test
```
