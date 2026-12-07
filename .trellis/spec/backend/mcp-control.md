# Optional MCP control service

## 1. Scope / Trigger

Apply when changing desktop external control, local catalog projection, MCP
authentication or client configuration. `sumi-mcp` owns the Streamable HTTP
protocol adapter over `AppServices`; GPUI owns user settings and joined listener
lifecycle. MCP remains independent of VCP.

## 2. Signatures

- `sumi_mcp::serve(listener, AppServices, key, cancellation)` owns protocol
  negotiation, authentication, request bounds and accepted tool execution.
- `Mcp::open(directory: PathBuf)`, `change(Change) -> Result<Status>`,
  `request_shutdown()`, `shutdown() -> Result<()>` own startup and joined teardown.
- `Change::{Enabled(bool), Port(u16), Restart}`; `Status` distinguishes saved
  `port` from effective `listening_port` and reports startup errors.
- `LibraryService::search_control_tracks(String, usize)` returns
  `Ticket<Vec<ControlTrack>>`; `resolve_control_track(String)` returns an internal
  local catalog identity in `Ticket<String>`.
- `Plan::prepare(Agent, &str)` produces an immutable reviewed merge;
  `Plan::apply()` checks the original bytes again before atomic replacement.

## 3. Contracts

Official `rmcp` owns Streamable HTTP protocol negotiation at
`http://127.0.0.1:<port>/mcp`. Default: disabled, port 14559. Disabled instances own
no listener or runtime thread. Saved port changes require Restart. Bind failures
do not fail audio startup. Windows DPAPI protects a distinct 32-byte random key in
`mcp-private.json` under the actual runtime data directory; do not include this
file in normal UI settings backups or use plaintext fallback on other platforms.

Stateless JSON: zero retained sessions, no SSE/replay store. Resource ceilings:
8 connections, 4 accepted tools, 16 KiB headers, 64 KiB request, 256 KiB response;
5 s header deadline, 10 s response deadline, 15 s connection lifetime. Accepted
jobs retain permits through terminal completion even after client disconnection.
Stop closes connections and drains owned jobs before dropping the runtime.

Tools: `get_playback_status`, `get_now_playing`, `play`, `pause`, `stop`,
`next_track`, `previous_track`, `seek {positionMs}`, `search_library {query,limit}`,
`play_track {id}`. All arguments reject unknown fields. Times are milliseconds.
Each tool's input schema is generated from the same Serde parameter type used
to deserialize calls. Schema bounds describe the client contract; the server
still validates bounds and numeric finiteness before invoking application
services.
`play_track` replaces the queue with the selected local catalog item and requests
playback; `isLoading` is a pending engine state, not decode success. Poll state
when completion matters. `next_track`/`previous_track` reuse existing queue rules.

Internal `media_id` contains a normalized path. External IDs are
`local:<rowid>:<sha256(media_id)>`, validated against current local library
membership and digest, so stale rowid reuse fails. Search uses SQL LIMIT <=100,
1–200 query characters, literal title/artist/album substring, ASCII case folding,
metadata substr <=128 characters, and no complete catalog materialization.
This is bounded-memory scanning, not indexed full-text search.

Write audit contains tool, sanitized request ID <=64 characters, outcome and
elapsed milliseconds; exclude arguments, access key and internal errors.
MCP errors/results must not reveal file paths, URLs, credentials or engine errors.

AI settings use existing row/input/modal controls. Injection requires a user
confirmation, preserves unknown fields/comments, rejects existing `sumi` entries,
backs up existing files, rejects symlinks/reparse paths and files over 1 MiB.
The final byte comparison is optimistic conflict detection, not an editor lock.
Only temporary client homes may be used in automated acceptance.

## 4. Validation & Error Matrix

| Input / state | Result |
|---|---|
| Missing, wrong or repeated X-MCP-Key | HTTP 401 |
| Foreign Host or supplied Origin | SDK rejection, no tool admitted |
| Session ID on stateless endpoint | HTTP 400 |
| Oversized body | HTTP 413 |
| Extra parameters, negative seek, invalid search bounds | Tool error |
| Unknown tool | JSON-RPC invalid parameters |
| Arbitrary path/URL or stale catalog ID | Tool error; no playback |
| Tool admission exhausted | Busy error; no unbounded queue |
| Response timeout | HTTP 504, completion unknown; query before retrying writes |
| Client config changed after preview | Reject merge; preserve changed bytes |
| Port occupied | Visible error; audio remains available |
| Disable/quit with connections open | Close listener, join ownership, release port |

## 5. Good / Base / Bad Cases

- Good: official SDK initializes, lists tools, searches a scanned silent WAV and
  verifies play/pause/seek through actual engine state, then disable/quit frees port.
- Base: schema listing proves protocol only, not engine playback or UI behavior.
- Bad: pass raw catalog IDs to external clients, slice `library.view()` results,
  release a permit on HTTP timeout while its engine operation remains active, or
  write to a real user's Agent configuration during testing.

## 6. Tests Required

`control_query` tests bounded projection and stale identity rejection. Desktop
`mcp::` tests real HTTP authentication, Host/Origin/body limits, argument rejection,
encrypted storage, restart/collision, shutdown and config merge/conflict behavior.
The ignored silent PCM test requires an actual output device. UI acceptance uses
installed SPlayer-Next paired captures and isolated native process ownership;
resource evidence must retain actual samples and process exit receipts.

## 7. Wrong vs Correct

Wrong: `library.view()?.tracks.into_iter().take(100)` copies the entire catalog and
may expose path-based IDs. Correct: await `search_control_tracks(query, limit)` and
resolve its external ID through `resolve_control_track` before queue mutation.

Wrong: cancel an accepted service task when the response deadline expires. Correct:
retain it in the listener owner's bounded JoinSet until its terminal outcome,
discard only the HTTP reply, and report unknown completion on timeout.
