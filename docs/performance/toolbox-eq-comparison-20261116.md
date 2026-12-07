# Playback toolbox EQ: paired DSP-chain comparison — 2026-11-16

Status: **two descriptive comparison campaigns collected and independently checked;
complete performance acceptance remains open**. No production code was changed
in response to these measurements.

## Build identity and collection

Baseline production commit:
`ebc1adfca421f4db3ad38004f3b7202c4e0e81aa`.
Candidate production snapshot:
`d009a2909409208eaa946889ca19842731654cc4`, containing the final EQ seed fix in
`cdf2aa0` and the desktop work in `5b9d2ce`.

| Artifact | SHA-256 |
| --- | --- |
| Baseline optimized benchmark EXE | `adfab895eabab4b68c75cada1d0ab6be1315351325bb2ece7e693fb9c4175d17` |
| Candidate optimized benchmark EXE | `1c982407ac61e00390cfccf28c99233c8f2205e85a13e6055d56bc4f707fed14` |
| Campaign 02 manifest | `68c2154df3aaafbd6489db048b34f9c5305f31314833e16d11d22e4b8470f080` |
| Campaign 03 manifest | `a31cd0e117770a6b3a95b0ecd1aa87209fd5b94063321941bac85bed8dd67e1b` |

Both frozen executable hashes match the earlier, zero-sample `p2-perf-01`
manifest. All 154 baseline and 156 candidate source/config hashes also match that
record. The detached candidate checkout initially normalized 62 historical CRLF
files to LF because of repository attributes; only those line endings were
restored in the isolated snapshot, then every recorded hash was checked again.
The live workspace and benchmark implementation were not altered to obtain a
comparison.

Build: optimized bench profile, rustc 1.99.1 (`58cf8f9c3`), cargo 1.99.1,
x86_64-pc-windows-msvc, LLVM 23.1.1. Both PE dependency closures were verified
before collection; no non-system runtime files were required.

Each campaign runs the same full-mode benchmark in order **B, C, C, B, B, C**.
Each row is the best of three 2,000-buffer batch averages after 256 warmup buffers;
the comparison takes the median of three process runs per binary. The embedded
`original_baseline` constants are not used. There are twelve rows per run:
three production-chain configurations × 64/128/256/512 frames, stereo at 48 kHz.
Input copying is included.

The memory threshold remained 2 GiB and no builder process was allowed during
samples. No affinity, process priority or power-plan changes were made.

| Campaign | Eligible runs | Host samples | Minimum free memory, bytes | Median / maximum host CPU |
| --- | --- | --- | --- | --- |
| 02 | 6/6 | 43 | 3,044,028,416 | 39.5% / 78.2% |
| 03 | 6/6 | 49 | 2,899,296,256 | 53.6% / 83.3% |

All twelve child processes exited zero. There were no builder observations.
Campaign 03 was the one bounded repeat used to check the first campaign's mixed
results; no faster subset was selected or substituted for the original campaign.

## Measurements

Times below are microseconds per buffer; rounded values are displayed, while raw
logs retain nanosecond precision. Positive change means the candidate median is
slower. These are batch timings, not individual callback-latency distributions.

| Scenario / frames | 02 baseline → candidate, µs | 02 change | 03 baseline → candidate, µs | 03 change |
| --- | --- | --- | --- | --- |
| Bypass / 64 | 0.336 → 0.357 | +6.18% | 0.388 → 0.412 | +6.24% |
| Bypass / 128 | 0.615 → 0.551 | −10.34% | 0.628 → 0.580 | −7.62% |
| Bypass / 256 | 0.893 → 0.986 | +10.47% | 1.071 → 1.002 | −6.44% |
| Bypass / 512 | 1.662 → 1.844 | +10.97% | 1.983 → 1.952 | −1.54% |
| Active, no convolution / 64 | 5.700 → 6.012 | +5.47% | 6.806 → 6.666 | −2.06% |
| Active, no convolution / 128 | 11.684 → 11.482 | −1.72% | 13.378 → 13.075 | −2.26% |
| Active, no convolution / 256 | 23.480 → 24.681 | +5.11% | 26.434 → 24.975 | −5.52% |
| Active, no convolution / 512 | 47.407 → 47.412 | +0.01% | 54.388 → 52.878 | −2.78% |
| Active, external IR / 64 | 8.478 → 10.075 | +18.83% | 10.031 → 10.134 | +1.03% |
| Active, external IR / 128 | 15.131 → 14.790 | −2.25% | 19.022 → 16.762 | −11.88% |
| Active, external IR / 256 | 29.926 → 27.639 | −7.64% | 33.852 → 32.096 | −5.19% |
| Active, external IR / 512 | 55.888 → 54.555 | −2.39% | 65.531 → 60.347 | −7.91% |

The canonical `active_dsp_no_convolver/512` difference was +4.7 ns in campaign 02
and −1,510.05 ns in campaign 03. The first campaign's external-IR/64 +18.83%
difference did not persist at that magnitude in the repeat (+1.03%). Its first
baseline range was 8.457–12.255 µs and candidate range 8.673–10.497 µs, which overlap.

Bypass/64 retains a small positive median difference in both campaigns:
**+20.75 ns and +24.2 ns**. Preserve this as an overhead signal. The overlapping
process-run values and busy host do not establish its cause or a confidence bound.
The added preamp node and per-block handoff atomics are plausible constant costs;
the unity-gain branch already skips per-sample multiplication. Static inspection
did not identify a production defect and does not explain the first +18.83% result.

## What this evidence establishes

The existing headless chain comparison was actually executed against two exact
build/source identities. All twelve raw log hashes, row counts, iteration/trial
counts, source identities and memory/build conditions were checked. An independent
parser recomputed all medians directly from the raw log rows and
matched the manifests. Independent bounded review agreed that no sustained active
DSP regression was reproduced, but that this is not proof of broad equivalence.

`--check` checks finite positive metrics; it is **not** a regression-budget gate.
No approved machine-class `--gate` run or acceptable-delta confidence test was
performed. The output contains minima of batch averages and cannot establish
p99/p99.9 callback latency or real-device deadline misses.

Coverage is steady-state unity preamp, fixed IIR and an optional external room IR.
The benchmark does not activate FIR EQ or measure a non-unity ramp, IIR/FIR
handoff, device write, decoder/resampler, complete callback state machine, memory
retention or audible behavior. Its legacy printed node list is stale; production
chain construction defines actual coverage.

Consequently the complete P2 “no regression”/audible gate remains open. These
results justify neither a blanket speedup claim nor an audio-code change intended
to chase a single noisy row. Physical gesture/focus and paired reference visuals
also remain independently outstanding; AB loop and sleep timer have not begun.

## Retained evidence and final-code checks

Local task evidence is retained under
`.trellis/research/11-12-playback-toolbox/research/`:

- `p2-perf-02/` and `p2-perf-03/`: manifests, six raw text logs each, frozen EXEs
  and the unchanged collector script.
- `p2-perf-baseline/` and `p2-perf-candidate/`: source snapshots whose byte hashes
  match the build record, including historical line endings.
- `p2-perf-01/`: the earlier memory rejection, preserved with zero timing samples.

After measurement had ended, the final current code (including the IIR initial
seed correction) passed `cargo test -p sumi-application --release --locked --lib --
--test-threads=1`: **603 passed, 1 ignored**. The ignored case remains the explicit
manual resample-cache I/O benchmark. Strict all-target/all-feature Clippy for both
`sumi-application` and `sumi-desktop-gpui` also passed. This closes the previous full-backend
coverage gap after the final seed patch; it does not replace any device or UI gate.
