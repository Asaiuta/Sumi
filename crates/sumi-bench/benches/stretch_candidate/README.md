# Time-stretch kernel and worker measurements

The reusable `StretchProcessor` kernel adapter lives in `audio-engine-core`
behind its opt-in `stretch` feature. AudioPlayer's `src/player/stretch/` owns
finite-stream source accounting and the bounded worker. The candidate screen
calls the core API directly, while worker tests and benchmarks use the same
stream and delivery modules through the hidden `player::bench_support::stretch`
facade. Fixtures and allocation observers are shared by the app tests and benchmark suite. The worker
has not yet been connected to the playback callback. Native transformed formats
are mono/stereo at 44.1/48/96 kHz.

```powershell
.\scripts\cargo.ps1 test -p sumi-application --test stretch_candidate --release --locked
pwsh -NoProfile -File scripts/cargo.ps1 clippy -p sumi-application -p sumi-bench --release --locked --bench time_stretch_candidate_perf --test stretch_candidate -- -D warnings
.\scripts\cargo.ps1 bench -p sumi-bench --locked --bench time_stretch_candidate_perf -- path/to/report.json
```

Run performance measurements after other builds and tests finish. The benchmark
executes 81 cells: 3 rates × 3 speeds × 3 pitches × 3 trials, each with 1 second
warm-up and at least 10 output seconds. Keep every trial. The report includes
binary/source/fixture identity through the existing provenance helper.

The production adapter preallocates planar f32 kernel buffers and interleaved
f64 stream input, checks scheduler demand, and measures indivisible kernel
steps and complete processing cycles. Each rendered span converts planar f32
output directly into the caller-owned interleaved f64 worker block, without a
candidate-owned output staging buffer. It owns no transport or playback clock.
The measurement harness owns its f64 input block, which is excluded from adapter
storage.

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

## Bounded production worker

`stream.rs` uses the production kernel adapter for prefill, startup trimming,
finite duration, zero-padded tail and achieved-ratio source coordinates. Its
bypass copies f64 without constructing a kernel. `delivery.rs` owns one joined worker,
a fixed pool of 256-frame blocks (200 ms rounded up), epoch-tagged readiness and
delivery, and off-RT latest-job admission. Full queues stop source reads. A
consumer can reject an old partially consumed block without freeing it.

`window_source.rs` adapts the existing resident PCM window with generation,
epoch and seek checks. Short reads and busy slots do not imply EOF, and reads
do not publish the audible cursor. `stretch_delivery` includes finite-window
mono/stereo delivery, exact unity samples and allocation checks. The
`pcm_window_perf` report compares the original bounded copy with this adapter
at 64/256/1024-frame cross-slot reads; these are input costs, not a production
playback deadline gate.

```powershell
.\scripts\cargo.ps1 test -p sumi-application --test stretch_delivery --release --locked
pwsh -NoProfile -File scripts/cargo.ps1 clippy -p sumi-application -p sumi-bench --release --locked --bench time_stretch_delivery_perf --test stretch_delivery -- -D warnings
.\scripts\cargo.ps1 bench -p sumi-bench --locked --bench time_stretch_delivery_perf --no-run
# Run the emitted executable with a report path after compilation has stopped.
```

The worker benchmark paces 81 cells for 10 output seconds each, rotating
64/256/1024-frame requests. It reports OS scheduling lateness separately and
does not issue catch-up bursts. Consequently, zero shortfalls under this harness
alone cannot prove a continuously clocked device never underruns. Keep concurrent
build/load evidence with the report. Pool heap, kernel buffers, adapter buffers,
and native pending output are separate. Worker allocation/free counts span thread
initialization through joined shutdown. Kernel and adapter byte counts describe
owned-buffer capacity and exclude opaque FFT plans and transient peak coexistence
memory. Pool capacity is not total algorithmic latency or RSS.

The worker is not connected to playback. `replace` is a source/seek reset, not
an implementation of smooth parameter edits, unity handoffs or gapless preload
claims. Worker-thread allocation counters report gross events from the init
callback through TLS teardown. Their boundary can include an unmatched thread
runtime teardown event, so report them separately from callback steady-state
allocation counts and use the net-byte gate to detect retained allocations.
See the worker protocol and integration-boundary audit for the remaining
callback integration gates.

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
with `.\scripts\cargo.ps1 bench -p sumi-bench --locked --bench time_stretch_device_perf --no-run`,
then pass a JSON report path to the emitted executable.
