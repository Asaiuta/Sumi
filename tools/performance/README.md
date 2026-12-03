# Performance tools

The suite measures separate parts of the application. It provides one validation
entry point while keeping collectors, comparisons, and historical evidence in
their own areas.

| Area | Owns | Runtime |
| --- | --- | --- |
| `native/` | Windows GPUI collection, isolated desktop probes, fixture builders, and portable Python tests | 64-bit Python 3.11+, Windows for collection |
| `scripts/pipeline/` | Local PCM fixture generation | Node 24 |
| `scripts/reference/` | Electron and SPlayer comparison runs | Node 24, Electron installed for Electron runs |
| `scripts/shared/` | Artifact provenance, process helpers, and shared path resolution | Node 24 |
| `baselines/archive/` | Committed historical result snapshots | Read-only evidence |
| `output/` | Fresh local collection output | Generated and ignored by Git |

## Validate the suite

From the repository root, install the Python dependencies once and run the
shared test and static-check entry point:

```powershell
python -m pip install -r tools/performance/native/requirements.txt ruff==0.14.4
pwsh -NoProfile -File tools/performance/run.ps1 validate
```

The validation command runs Python and Node unit tests, Ruff lint, and JavaScript
syntax checks. The Node tests use built-in modules and do
not require `npm ci`, Electron, benchmark binaries, audio devices, or upstream
accounts. CI installs the same Python dependencies and invokes the same command.

Use `test` to run only unit tests or `lint` to run only static checks:

```powershell
pwsh -NoProfile -File tools/performance/run.ps1 test
pwsh -NoProfile -File tools/performance/run.ps1 lint
```

## Collect measurements

Performance collection is opt-in. Read the area-specific guide before running a
collector. Use a fresh output directory for each run and keep generated evidence
under the ignored `tools/performance/output/` tree.

The Windows application collector, its metric boundaries, and fixture workflows
are documented in [the native suite guide](native/README.md). Node commands are
declared in `package.json`. Each `perf:*` command retains its established
arguments and resolves default outputs under `output/`.

Examples from the repository root:

```powershell
python tools/performance/native/run.py --help
npm --prefix tools/performance run perf:generate-pipeline-v2-fixtures -- --help
npm --prefix tools/performance run perf:electron-real-file-playback -- --help
```

The product is the embedded GPUI client. The standalone HTTP/WS host and its
service scripts, HTTP fixture, format runner and wrapper matrix are retired.
Use `native/run.py --mode audio` for desktop playback/resource collection,
`--library-root` for an isolated local scan, and `--mode dsp-format-matrix` for
18 source-rate/channel transitions. These workloads measure the desktop process;
their numbers are not comparable to old standalone-service baselines. They do
not reproduce the retired HTTP latency, remote-control or HTTP/WS contract tests.
Their portable tests validate the collectors; device/visual acceptance requires
an explicit native run. Shared application behavior is covered by Rust service
tests and the desktop integration entrypoints in [testing](../../docs/testing.md).

Electron is an optional comparison runtime. Install it only when using an
Electron comparison command:

```powershell
npm ci --prefix tools/performance
```

The archived baseline files are preserved as recorded. Their embedded paths and
provenance describe the original runs and are not rewritten when tools move.
