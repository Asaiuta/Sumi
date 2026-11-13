# Performance tools

The [Windows native suite](native/README.md) measures the GPUI application with
isolated workloads, process/GPU counters, optional PresentMon, input feedback
and an owned real audio service. It requires 64-bit Python; it is not needed to
build or run the application.

The Node.js tools below cover the Rust audio service and historical Electron
comparisons. They require Node 24 and npm 11 and remain separate from the native
suite.

From this directory:

```powershell
# Pure Node unit tests; no dependency installation or upstream requests.
npm test

# Install Electron only when running the comparison benchmarks.
npm ci
npm run perf:electron-real-file-playback -- --help
npm run perf:real-library-benchmark -- --help
```

All existing `perf:*` backend and comparison commands retain their arguments.
Relative fixture/output paths resolve against `tools/performance`; default
server paths still resolve against the repository root. Run scripts with
`--help` before selecting a local corpus or a running service.

On 2026-11-09 these tools moved from the retired desktop application. Existing
local `output/` evidence moved here without rewriting the report contents or
their recorded provenance. Historical paths inside those reports describe the
original run. The Electron version remains pinned to the previous lockfile.
