# Execution decision, 2026-11-20

The owner requested an unstarted existing task be implemented through completion,
with bounded resources and SPlayer-Next UI parity. This session takes the original
R1–R8 MCP task. Other active sessions own library batch operations, cache/backup,
time stretch, player actions and system integration. Preserve their changes.

Use official rmcp 3.11.0 Streamable HTTP with stateless JSON responses. No persistent
protocol sessions or SSE subscriptions are needed for the original request/response
tool whitelist; retained session count is zero. Bound simultaneous connections and
tool work, request body, headers, output, and time. Do not implement JSON-RPC again.

The reference's additional online search, random/group queries, queue edits and
resources remain explicit parity extensions; this delivery covers the original PRD
whitelist and useful transport controls. VCP can reuse the typed tool semantics; its
distributed transport remains owned by the plugin task, not removed or reimplemented.

Configuration UI follows reference category 7, MCP Beta, status card, default-off
switch, port 14559, restart, and 600px configuration dialog. Client injection is an
explicit user action with conflict detection and backup; automated tests never write
the user's real agent configuration. Secret storage is separate from UI backups.

Source checks: reference mcp/{server,http,endpoint,injector}.ts, settings category
aiIntegration.ts, McpStatusCard.vue and McpConfigDialog.vue. Local library.view
materializes the catalog, so add a bounded database query rather than slicing it.

Ownership: new desktop mcp/* and settings/ai.rs; new library control query/service
modules; small module/lifecycle/settings-navigation registration hunks only. No
audio-callback changes, schema migrations, secondary playback implementation or
changes to the in-progress queue/list algorithms.

Validation follow-up: the first HTTP run exposed repeated X-MCP-Key acceptance;
the adapter now rejects repeated headers. Missing/wrong headers and stateless
session rejection are distinct assertions. Listener accept errors now follow the
same owned-work drain as normal shutdown. Tool definitions are initialized once
instead of allocating every schema for every tool call.

The silent PCM fixture initially used 20 seconds. The existing scanner deliberately
excludes untagged files shorter than 30 seconds; use a 40-second silent WAV and keep
the production scan filter unchanged. This failed run is not acceptance evidence.

Installed-reference capture reference-r4 succeeded with exit code 0 and no harness
termination. Earlier rounds failed and remain diagnostic only. The reference was
disabled before quitting; no claim of reference enabled-at-quit behavior is made.
These captures predate the owner's no-other-drive correction. Do not reopen the
external installation. New binaries, temp directories and evidence must remain
within this repository, as now specified in AGENTS.md.

Follow-up review kept the original service boundaries: no callback changes or
catalog copies. Full desktop Clippy reported four collapsible conditionals in
the parallel list-action work and its test module preceding production items.
Only equivalent let-chain syntax and test-module placement were corrected in
cloud/view.rs, liked/view.rs, list_actions.rs and local_actions.rs. Their feature
changes remain owned by the parallel task; do not stage those complete files as
MCP work. Desktop formatting passed after these limited hygiene changes.

Native-r6 verified that a desired port edit leaves the old listener active until
Restart, then releases the old port. Its later config confirmation click missed
while host available memory was approximately 0.3 GiB. The collector had retained
coordinates from the first animation frame; it now requires stable label
coordinates across captures before clicking. The failed round exited normally
and is diagnostic only. Do not count debug or contended host samples as a clean
optimized performance benchmark.
