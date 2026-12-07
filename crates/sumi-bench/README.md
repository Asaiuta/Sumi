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

`--gate-self-test` evaluates canned verdicts against an explicit synthetic environment without measurements or changes to `BENCH_GATE_ENV_CLASS`. Actual timing gates continue to read the current process environment.

The resampler gate metric is `music_44k1_to_48k_into_512_ns_per_input_buffer`: the
best trial's mean elapsed time for one complete 512-frame, two-channel input
buffer (1,024 scalar samples), compared with the 512-frame input period. The old
per-input-sample metric name and budgets are not interchangeable. Mean throughput
does not measure per-call p99.99 or deadline misses; a gate verdict labels missing
deadline observations as not measured and makes no claim for those targets.

Benchmark artifact comparison uses provenance schema v2 and the shared
`sumi-dirty-v2` content fingerprint. It includes NUL-safe Git status, index modes
and blob IDs, eligible worktree/untracked content digests, and explicit
rename/deletion/type markers. Git-excluded `target`/`node_modules` trees and
common credential paths are omitted; failed or unsupported identity collection
stays unavailable. Schema v1 artifacts require recollection. Comparison requires
matching complete source, executable, CPU, OS/architecture, profile, toolchain,
and sorted fixture-name/digest sets; missing binary or fixture identity makes
artifacts incomparable. A current toolchain probe describes the running
environment and does not prove which source compiled an existing executable.
Known callers that omit binary or profile therefore produce non-comparable
provenance until supplied with explicit identities.

`backend_library_scan_probe` measures a synthetic local scan and database pipeline. Its filename identifies it as a probe because the measured path does not call the production library scan service. `queue_sparse_projection_probe` measures local SQLite projection strategies against generated rows.

```powershell
pwsh -NoProfile -File scripts/cargo.ps1 bench -p sumi-bench --bench source_seek_perf -- --gate-self-test
```
