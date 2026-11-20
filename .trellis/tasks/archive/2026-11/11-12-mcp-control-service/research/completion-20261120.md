# MCP local control acceptance

Scope: the owner-approved original PRD R1–R8. The ten-tool local control adapter,
default-off native settings and confirmed client configuration are implemented.
The additional eight reference tools and two resources remain individually
recorded in design.md; AI model management and distributed VCP transport are
separate work. The approved implementation and functional acceptance are complete.

## Architecture and resource bounds

Official rmcp 3.11.0 owns Streamable HTTP. The optional loopback adapter calls the
existing application services; it introduces no audio callback work, player,
catalog cache, database migration or polling task. Disabled service: no runtime
thread or listener. Enabled: one current-thread runtime, zero retained sessions,
eight connections and four accepted operations. Headers/body/response ceilings
are 16/64/256 KiB, with 5/10/15 second header/request/connection deadlines.
Accepted operations keep permits until terminal completion and are joined at
shutdown even if their callers disconnect.

Search uses SQL LIMIT <=100 and bounded metadata. Its substring predicate is a
linear scan with bounded projection memory, not a full-text index. External IDs
contain a row identity and digest, never the internal normalized media path;
stale row reuse and non-library media fail resolution. A distinct random key is
DPAPI-encrypted in mcp-private.json and excluded from normal settings backups.

## Verification receipts

| Gate | Evidence | Result |
|---|---|---|
| Bounded SQL query, metadata, literal search, stale identity | control-query.log | 1 passed; 0 failed |
| Complete desktop release tests | desktop-tests.log | 184 passed; 0 failed; 6 explicit ignores |
| MCP authentication, Host/Origin, bounds, busy, restart, shutdown | desktop-tests.log | protocol_auth_limits_restart_and_shutdown passed |
| JSON/TOML config merges, backup, conflict, unknown fields | desktop-tests.log | merge_preserves_unknown_fields_and_rejects_changes_and_conflicts passed |
| Real silent PCM device playback via MCP | mcp-audio.log | 1 passed; seek completed at 3 seconds |
| Native integration | integration.log | 2 passed; 0 failed |
| Desktop formatting | format.log; subsequent check | passed |
| Required full desktop check | full-check.log | exit 0; fmt, tests, Clippy, ordinary release build and runtime closure passed |
| Full strict Clippy, all desktop targets and dependencies | full-check.log | exit 0; no suppressed warnings |
| Optimized native probe build | native-build.log | exit 0 |
| Isolated staged source, all desktop targets | staged-check.log; staged-validation.json | exit 0; locked/offline, no parallel source dependencies |
| Isolated staged formatting, both affected packages | staged-validation.json | exit 0 |
| Official SDK and actual UI, debug diagnostic | native-r8-receipt.json; native-r8/ | exit 0; all 10 tools exercised |
| Official SDK and actual UI, optimized | native-release-r1-receipt.json; native-release-r1/ | exit 0; all 10 tools exercised |

Native-r8 used official JS SDK 1.32.2. Search and play used scanned local silent
WAV files; play/pause/seek/resume/stop and two-track next/previous checked actual
engine state. Wait for the audio clock to advance before testing paused seek:
isPlaying alone can describe an accepted start before the device is ready.
The final seek was 3000 ms. The optimized native-release-r1 repeat also passed
the complete sequence with normal exit and no remaining descendants. Its binary
SHA-256 is e935e6ba97d7af8cde06be99308fa6f9f2cb3d7f5f23286777467f2d16c95225.
All seven write-tool categories produced bounded
audit records containing tool/request/outcome/elapsed time and no key or path.

The required script's second complete desktop run again passed 184/184 executed
tests (six explicit ignores), then strict all-target Clippy passed. The ordinary
release build and runtime staging also completed successfully. Before marking
the task completed, hashes of all owned source files matched source-manifest.json.
Before committing, a fresh index-only source tree also passed all-target release
checking and both-package formatting. The check reused the existing low-optimization
build-tool setting via a process environment override; no unrelated Cargo profile
changes were staged. Runtime optimization remained unchanged. The only source
adjustment at this gate was Rust-edition-appropriate whitespace in control_query.rs.

Native UI checks cover default-off startup, enable, desired-port edit versus
effective listener, restart and old-port release, configuration cancellation,
confirmed merge preserving unrelated fields, disable/re-enable and normal quit.
Only temporary client homes are used. Native-r8 exited code 0 without harness
termination, retained no child processes, and did not change the foreground.

The native collector reuses the shared isolated-desktop helpers being delivered
by the parallel cache/settings task (`windows.py`, `fixture.py` and
`isolated_desktop.py`). Their changes remain with that task. The committed
collector is the acceptance source snapshot; repeating its UI capture requires
those shared helper changes. The SDK client and Rust implementation have no
such dependency. Python AST and Node syntax checks also cover the collector's
archive-independent repository lookup.

## Visual scope

Project-local reference-r4 captures represent installed SPlayer-Next 1.2.0 before
the owner prohibited other-drive access. No external installation is reopened.
The final optimized capture and reference both report 1200x1040 at DPI96;
earlier debug captures were DPI120 and are not used for pixel comparisons. The MCP
status card, switch, 200px port stepper and 600px config modal reuse native shared
controls and follow the reference. Review observed a taller config code block
because the 64-hex key wraps, and client cards currently omit brand icons. These
are recorded visual differences, not functional gaps. The reference's unfinished AI-model block is
outside this task. Full theme, motion and DPI matrices remain in parent parity
coverage.

## Performance evidence boundary

Capture records CPU time, Private Bytes, RSS/private working set, thread/handle
counts and host build activity. Debug and contended-host numbers are diagnostic;
they cannot establish a clean optimized performance comparison. Exact optional
runtime bounds and release are verified independently of those measurements.

Optimized native-release-r1 measured 15-second intervals: warm disabled 68 threads
and enabled 69. Process Private Bytes were 129.86/132.13 MiB and one-core CPU
1.77/2.60 percent. Both intervals observed four build processes; available memory
fell from 1.79 to 1.30 GiB. These are retained observations, not an accepted
performance delta. Post-playback data includes actual audio/scanner workers and
must not be attributed solely to MCP.

## Workspace and review boundary

All subsequent temporary data and builds remain under D:\AI\AudioPlayer. The
owner's no-other-drive rule is recorded outside the Trellis-managed block in
AGENTS.md and in backend quality guidance. Parallel feature changes are retained.
Only equivalent Clippy conditionals/test-module placement were adjusted in the
parallel list files; their feature changes are not part of MCP ownership.

The task is marked completed. The owner authorized the scoped code commit and
explicitly excluded AGENTS.md; its filesystem rule remains a local edit. The
commit and archive receipts are recorded in task.json and the session journal.
Task completion does not imply a repository-wide clean release.
