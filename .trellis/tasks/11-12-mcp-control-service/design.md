# MCP control service design

Approved scope: original PRD R1–R8, confirmed by the owner on 2026-11-20. The
2026-11-14 research remains useful evidence, but its proposed 18-tool expansion is
not the acceptance scope. See research/execution-20261120.md.

## Boundaries

Desktop mcp::Mcp owns an optional current-thread Tokio runtime, loopback listener,
and joined work. Client/runtime startup passes the actual isolated profile path.
No thread/socket exists while disabled. Enable is explicit and persisted; bind
errors are visible without preventing audio startup. Status separates saved port
from actual listening port; port edits take effect on Restart, matching Next.

Official rmcp 3.11.0 implements Streamable HTTP and protocol negotiation. Use its
stateless JSON mode (zero retained protocol sessions, no replay/SSE subscriptions).
At most eight connections and four accepted tools; headers 16 KiB, body 64 KiB,
response 256 KiB, header timeout 5 s, HTTP operation timeout 10 s, connection
lifetime 15 s. Accepted tool jobs retain admission permits until service completion,
even when the HTTP reply times out or disconnects. A timeout explicitly reports
unknown completion; never automatically retry writes. Stop closes connections,
cancels the SDK, and joins retained jobs before releasing the runtime.

## Tools and identities

Whitelist: get_playback_status, get_now_playing, play, pause, stop, next_track,
previous_track, seek, search_library, play_track. Strict serde parameter types
reject extra fields and malformed values; SDK owns the protocol schema. The
adapter awaits existing typed services; no separate playback implementation.

Internal media_id is a normalized file path. External IDs use local:rowid:digest
(SHA-256 of internal identity), validated against current local library membership.
A reused rowid fails digest validation. No raw paths, playback URLs, cookies,
engine/database errors or lyrics are returned. Search performs SQL LIMIT <=100,
query length <=200, metadata substr <=128 characters, without cloning the catalog.
Search remains a bounded-memory linear substring scan, not a full-text index.

Write audit records tool name, bounded request ID, terminal outcome and elapsed
milliseconds. Arguments, key and internal errors are excluded.

## Settings, key and client configuration

Default port 14559, enabled false. A separate mcp-private.json stores a random
32-byte key encrypted with Windows user DPAPI; it is absent from ordinary UI
preferences/backups. Current desktop support is Windows; unsupported platforms do
not expose an enabled MCP settings category. Never downgrade to plaintext storage.

Only 127.0.0.1 is bound; X-MCP-Key uses constant-time comparison. SDK validates
Host and present Origin against actual loopback endpoint authorities. No CORS
allowlist for arbitrary websites. Browserless clients need no Origin.

AI integration category 7 contains MCP Beta, status card, switch, port and config
button. Reuse setting rows, toggles, fields, modal and confirmation components.
The config modal is 600px, copies an independent lyne entry and offers supported
client merges. Injection is a user-confirmed product operation; tests use temporary
homes only. Existing lyne entries conflict, unknown fields survive, TOML comments
survive, bounded reads reject symlinks/reparse paths, existing files get backups,
and a byte comparison immediately before atomic replacement rejects concurrent
edits. This is optimistic conflict detection, not a lock shared with third-party
editors. Claude Desktop remains unsupported for direct HTTP injection.

## Reference extensions and VCP

The owner selected original-PRD delivery rather than full reference expansion.
Record each additional reference capability separately:

| Reference extension | Disposition in this delivery |
|---|---|
| `get_queue` | Deferred external queue projection; native queue remains authoritative |
| `set_volume` | Deferred MCP tool; existing typed playback volume remains reusable |
| `set_play_mode` | Deferred MCP tool; existing repeat/shuffle services remain reusable |
| `add_to_queue` | Deferred append tool; future input must resolve an opaque catalog ID |
| `search_online_songs` | Deferred with online-provider tasks; no simulated provider support |
| `get_random_tracks` | Deferred bounded random query |
| `list_albums` | Deferred bounded grouping query |
| `list_artists` | Deferred bounded grouping query |
| `splayer://now-playing` | Deferred resource URI; `get_now_playing` covers approved state queries |
| `splayer://library/summary` | Deferred resource URI; no full catalog returned |

VCP can reuse these typed tool semantics; its distributed transport remains in the
plugin task. MCP has no plugin dependency and does not retire that VCP work.

## Verification

Database identity/bounded projection regression; local real HTTP protocol,
authentication, limits, malformed arguments, secret-at-rest, enable/disable,
port collision/restart and joined shutdown; silent PCM scan/search/play/pause/seek;
client config merge/conflict tests; official SDK client interoperability;
paired native settings/config captures and idle CPU/memory evidence. Required
native checks and task-specific strict Clippy run before completed status.
