# Optional MCP control service

## 1. Scope / Trigger

Apply when changing desktop external control, local catalog projection, MCP
authentication or client configuration. `sumi-mcp` owns the Streamable HTTP
protocol adapter over `AppServices`; GPUI owns user settings and joined listener
lifecycle. MCP and VCP share the application-owned external playback commands
and typed, path-free replies. Each adapter owns its wire schema and credentials.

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
8 connections, 4 accepted tool calls or resource reads in total, 16 KiB headers,
64 KiB request, 256 KiB response.
5 s header deadline, 10 s response deadline, 15 s connection lifetime. Accepted
jobs retain permits through terminal completion even after client disconnection.
Stop closes connections and drains owned jobs before dropping the runtime.

The playback status tool is `get_playback_status`. Calling the former
`get_now_playing` name returns an unknown-tool error. Other tools include
`play`, `pause`, `stop`, `next_track`, `previous_track`, `seek {positionMs}`,
`search_library {query,limit}`, `get_track_details {id}`, `get_queue {offset,limit}`,
`play_track {id}`, `add_to_queue {id}` and `play_next {id}`.
All arguments reject unknown fields. Playback, queue and detail times are in
milliseconds. Search retains the existing `duration_secs` field in seconds.
Each tool's input schema is generated from the same Serde parameter type used
to deserialize calls. Schema bounds describe the client contract; the server
still validates bounds and numeric finiteness before invoking application
services.

| Track operation | Queue effect |
|---|---|
| `play_track` | Replace the entire queue with one selected track and request immediate playback. The description leads with the replacement, the annotation marks it destructive, and a successful result includes `queueReplaced` and `queuedCount`. Poll playback when `isLoading` is true. If a call fails after queue replacement, read the queue before retrying. |
| `add_to_queue` | Append one entry and preserve current playback and queue order. |
| `play_next` | Insert or move one entry immediately after the persisted queue cursor without interrupting playback. Use the front when the cursor is absent. If the only matching entry is current, the existing queue rule accepts the request without a change. |

`get_queue` starts at the persisted queue cursor by default, uses effective
shuffle order and reports the current entry ID, total, offset, and next offset.
Pass `offset: 0` for the beginning and `nextOffset` to continue. The limit
defaults to 20 and is capped at 50. Pages reflect the live queue at each read.
Local entries with current catalog membership also include an opaque `trackId`.
`get_track_details` uses the same catalog identity and returns bounded tags and
stored audio metadata without internal IDs or source fields.

| Resource | Read result |
|---|---|
| `sumi://player/status` | Same playback snapshot as `get_playback_status`. |
| `sumi://player/queue` | Queue preview starting at the cursor, up to 50 entries. |
| `sumi://player/lyrics` | Current embedded or adjacent local lyrics with line times, translations and romanization when present. The 64 KiB line payload limit is reported with `truncated`. |
| `sumi://player/artwork` | Current local or cached JPEG, PNG, WebP or GIF as a blob. If unavailable, oversized or unsupported, the JSON result reports availability or omission. Raw image bytes are capped at 160 KiB. |
| `sumi://library/overview` | Catalog track count and total known physical asset size. |
| `sumi://library/playlists` | Preview of 50 local playlists with IDs, names and track counts, plus a truncation flag. |

Resources are read on demand. Lyrics and artwork reads reuse the app asset
services without initiating online provider requests. The protocol advertises
the six fixed URIs through `resources/list`. Each read uses the same admission
and HTTP authentication as a tool call.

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
| Unknown tool or resource URI | JSON-RPC invalid parameters or resource not found, respectively |
| Arbitrary path/URL or stale catalog ID | Tool error; no playback |
| Tool or resource admission exhausted | Busy error |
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
resource discovery, encrypted storage, restart/collision, shutdown and config
merge/conflict behavior. The ignored silent PCM test requires an actual output
device and covers queue replacement, append, next position, paging and asset reads.
UI acceptance uses
installed SPlayer-Next paired captures and isolated native process ownership;
resource evidence must retain actual samples and process exit receipts.

## 7. Wrong vs Correct

Wrong: `library.view()?.tracks.into_iter().take(100)` copies the entire catalog and
may expose path-based IDs. Correct: await `search_control_tracks(query, limit)` and
resolve its external ID through `resolve_control_track` before queue mutation.

Wrong: cancel an accepted service task when the response deadline expires. Correct:
retain it in the listener owner's bounded JoinSet until its terminal outcome,
discard only the HTTP reply, and report unknown completion on timeout.
