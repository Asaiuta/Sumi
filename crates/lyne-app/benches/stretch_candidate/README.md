# Pure Rust stretch candidate

Development-only screen for `timestretch-core = 0.16.0` (MIT), portable backend,
no default features. The kernel reuses the workspace's RustFFT. It is not
connected to playback. Native format support is mono/stereo, 44.1/48/96 kHz;
the screen rejects other formats instead of resampling implicitly.

```powershell
cargo test -p lyne-app --test stretch_candidate --release --locked -- --test-threads=1
cargo clippy -p lyne-app --release --locked --bench time_stretch_candidate_perf --test stretch_candidate -- -D warnings
cargo bench -p lyne-app --locked --bench time_stretch_candidate_perf -- path/to/report.json
```

Run performance measurements after other builds and tests finish. The benchmark
executes 81 cells: 3 rates × 3 speeds × 3 pitches × 3 trials, each with 1 second
warm-up and at least 10 output seconds. Keep every trial. The report includes
binary/source/fixture identity through the existing provenance helper.

The adapter is shared by tests and the benchmark. It preallocates planar f32
buffers and interleaved f64 output, checks scheduler demand, and measures both
indivisible steps and complete processing cycles. It owns no transport or clock.
Its input is a harness-owned f64 block; do not count it as part of the adapter.

The release-active thread-local allocator observer checks allocations **and**
deallocations. Its positive control must pass. The existing `assert_no_alloc`
default feature disables its guard in release, so it is insufficient here.
Constructor live-heap delta includes opaque FFT plans; the kernel's separate
owned-buffer count excludes those plans. Neither number is process RSS.

The 64/256/1024-frame period screen is a necessary condition for callback use.
Passing cannot prove the complete audio callback meets its deadline. Failing
rules out direct callback placement for the measured configuration. Generated
tone tests do not establish musical quality, unity bypass identity, EOF/seek
integration, listening acceptance or visual parity with SPlayer-Next.

## Bounded worker experiment

`stream.rs` reuses the same kernel adapter for prefill, startup trimming, finite
duration, zero-padded tail and achieved-ratio source coordinates. Its bypass
copies f64 without constructing a kernel. `delivery.rs` owns one joined worker,
a fixed pool of 256-frame blocks (200 ms rounded up), epoch-tagged readiness and
delivery, and off-RT latest-job admission. Full queues stop source reads. A
consumer can reject an old partially consumed block without freeing it.

```powershell
cargo test -p lyne-app --test stretch_delivery --release --locked -- --test-threads=1
cargo clippy -p lyne-app --release --locked --bench time_stretch_delivery_perf --test stretch_delivery -- -D warnings
cargo bench -p lyne-app --locked --bench time_stretch_delivery_perf --no-run
# Run the emitted executable with a report path after compilation has stopped.
```

The worker benchmark paces 81 cells for 10 output seconds each, rotating
64/256/1024-frame requests. It reports OS scheduling lateness separately and
does not issue catch-up bursts. Consequently, zero shortfalls under this harness
alone cannot prove a continuously clocked device never underruns. Keep concurrent
build/load evidence with the report. Pool heap, processor/adapter heap and native
pending output are separate; 200 ms is not total algorithmic latency or RSS.

This experiment is not connected to playback. In particular, `replace` is a
seek/source reset, not an implementation of smooth parameter edits, bypass
handoffs or gapless preload claims. See the active task's worker protocol and
integration-boundary audit before promotion.

The paced bench accepts an optional second argument `ordinary` (default) or
`audio`. The latter reuses the app's audio-thread initialization on both worker
and consumer; use a separate experiment/report identity. Wall duration and
per-cell start times accompany output-frame counts.

`time_stretch_device_perf` consumes the same processed fixture with cpal's real
default-device cadence and writes equilibrium silence after consumption. It
runs 27 cells at the accepted default rate/channels, with actual callback sizes,
deadline/shortfall/allocation counters and joined teardown. It does not change
system device settings or prove audible quality, exclusive-mode safety, or the
production DSP chain. Unsupported default formats fail explicitly. Compile it
with `cargo bench -p lyne-app --locked --bench time_stretch_device_perf --no-run`,
then pass a JSON report path to the emitted executable.
