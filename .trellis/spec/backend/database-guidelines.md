# Database Guidelines

Current persistence contracts for `sumi-application`. SQLite is accessed through
`rusqlite`, without an ORM. `AppDatabase` owns domain state in `app.db`;
`LoudnessDatabase` owns the independent loudness cache. Paths come from runtime
configuration (`AUDIO_APP_DB_PATH` / `LOUDNESS_DB_PATH`). Application orchestration
belongs to [application services](application-services.md), not database modules.

## Connection, query and error ownership

- File-backed AppDatabase owns one WAL writer and one read-only connection, each
  behind its own mutex. `connection(context)` acquires the writer;
  `read_snapshot(context)` holds a deferred read transaction until its guard drops,
  so multi-query results remain coherent while writes commit. Register MEDIA_PATH
  on both connections. Reads still serialize with other reads; there is no pool.
  In-memory unit fixtures use one connection; concurrency tests use real WAL files.
  Keep mutation SQL and transaction boundaries in their owning operations.
- Release connection/player guards before calling another owner that may lock
  them. No provider requests, bulk file probing or UI work under the connection lock.
  Scan validation and tag replacement acquire `media_publication` before the writer.
  Scans check file versions before acquiring SQLite; tag edits retain authorization
  and final replacement/index ordering under the writer. Never reverse this lock order.
- Return `DbResult<T>` and preserve `rusqlite::Error` as `DbError::Sqlite` with
  stable operation context. Mutations with validation/conflict/not-found outcomes
  use typed domain variants alongside `Database(DbError)`. The application maps
  these to `AppError`; it must not stringify or relabel database failures as input errors.
  This includes daily archives, listening sessions, accounts, sources and queue loads.
- Missing configured sources are `NotFound`, ambiguous selections `InvalidInput`,
  and unresolved queue identities `Conflict`. File/URL/provider failures retain
  their own boundary and do not become SQLite errors.
- Parameterize values; use `.optional()` for zero-or-one rows and collect row
  decoding errors. Use explicit columns/aliases, `ON CONFLICT DO UPDATE` for
  upserts and one transaction for an atomic batch. SQLite integer parameters use
  `i64`; preserve each field's documented timestamp unit (seconds versus milliseconds).
  Boolean storage uses integer zero/nonzero.
- Tables/columns use snake_case, indexes `idx_<table>_<purpose>`, identities
  `<domain>_id`, and serialized payload columns `_json`.

## AppDatabase current schema

`crates/sumi-application/src/app_database/schema.sql` is the canonical schema;
`PRAGMA user_version` is currently 10. Register `MEDIA_PATH` before initialization.
The writer enables foreign keys and WAL; in-memory connections use
that same schema without WAL.

A fresh version-0 database with no application objects initializes atomically.
At open, `schema/upgrade.rs` imports versions 6–9 directly into v10 in one
immediate transaction. Create `provider_account_state` and `provider_accounts`
from the canonical schema. Leave the v9 queue intact; rebuild only v6–8 queues
and indexes. Create the media server table for v6 and v7 and preserve existing
server records. Preserve queue IDs, state, WebDAV identity and the AUTOINCREMENT
high-water mark. For v6, convert pending empty paths to NULL, freeze `infer` as
public regardless of later library membership, and fill missing display metadata
without replacing existing values. Check foreign keys before publishing v10.
On failure roll back the whole upgrade. Versions 1–5, future versions and
unversioned databases with existing objects fail explicitly and are never deleted.
All application queries use only the current schema. Keep the upgrade fixtures
in sync with the canonical schema. `LoudnessDatabase` owns its separate schema
initialization. Media writes use the current canonical identity; they do not rename
or merge historical IDs. Batch scan errors are isolated per record using the same
writer, without an alternate identity-repair path.

`app_database::schema::tests` owns layout/index/foreign-key checks, repeated
initialization and rejected layouts. Entry-point tests cover constructor wiring
and domain behavior rather than duplicating the schema inventory. Use
`AppDatabase::in_memory()` unless file/WAL behavior is the subject of the test.

## Scan root identity

Roots use `(source_kind, COALESCE(source_key, ''), source_path)` as their unique
identity. Lookup and upsert use the same expression index; path alone is insufficient.
Automatic rescans resolve the existing root ID on the removal control lane and
preserve the stored WebDAV source path. Late watcher events cannot recreate removed roots.

Scan admission retains at most 32 pending intents and one coalesced rerun per
root; Full promotes Incremental. Cancellation sets its flag before draining
checked writes. Shutdown releases token-registry locks before waiting on the
commit gate. Windows removal notifications may have type Any: a missing directory
with an extension still needs a root scan. Batch failures retain a count and first
failure, not an unbounded list of paths.

`record_local_scan_metadata_batch_checked` validates parsed file versions under
the media-publication gate, then acquires the writer and commits the batch. Failed
validation writes nothing. The gate excludes tag replacement even when the file
was saved but its index transaction failed; catalog revision alone cannot do that.
The local checked batch uses one Immediate transaction to persist successful
`Parsed` metadata and remove stale `cover_art_cache` rows only when both
`cover_art_file` and `metadata.cover_art` are absent. `Seen`, `Failed`, cancelled
or validation-rejected probes preserve the previous cover cache; an existing
file-backed cover reference is not deleted. Never destructively finalize an
incomplete traversal.

## CUE sheet edits

`parse_file` derives case-preserving `cue_id` from the canonical CUE path.
`store_scanned_cue_sheet` atomically writes probed physical metadata, one sheet's
virtual tracks and physical/virtual scan-seen IDs. It validates physical versions
under the media-publication gate before acquiring SQLite, normalizes identities before linking and
returns removed-track information for runtime reconciliation.

Moving a track number to another FILE changes its virtual media ID. Clean its
old identity/references before upsert so `(cue_id, track_number)` stays unique.
Resolve cleanup by stored media ID. Reject distinct FILE paths normalizing to the
same media ID. A later sheet failure does not undo earlier committed sheets;
the root scan then skips destructive finalization.

Regressions cover metadata-only edits, deletions and FILE moves: unchanged tracks
keep identity, deleted tracks lose playlist references, moved tracks resolve to
the new physical file.

## Local library root membership and cleanup contract

Global media metadata is a library member only through `library_root_memberships`.
Library summaries, groups, folders, detail, covers and queue expansion require
membership; global history/media queries do not. Windows containment uses
normalized identities and segment boundaries, never a raw string prefix.

| Operation | Atomic result |
|---|---|
| Complete scan | Commit seen memberships, remove unseen memberships, clean final-owner media, update root status/count and clear the seen set |
| Partial scan | Upsert seen memberships, retain unseen memberships, mark partial/update count, clear seen set; no media cleanup |
| Failed/cancelled traversal or metadata refresh | Preserve committed memberships; retain an existing media ID when its file cannot be decoded |
| Root removal | Remove its membership only; reject removal during an active scan |
| Final-owner cleanup | Delete analysis/history/sessions/queue references/state/playlist items and covers/online mappings/cover cache/memberships/media in one transaction; reindex affected queues/playlists |

Cleanup stages identities in temporary tables and uses set-based operations;
keep `INDEXED BY` lookups paired with canonical path-collated indexes. Return
removed paths/session IDs for application reconciliation after commit. Scans,
root removal and database cleanup never delete audio files. Actual file deletion
follows [the separate destructive operation](quality-guidelines.md#local-library-disk-delete-contract).

Test overlapping roots, empty membership, segment containment, complete/partial
finalization, failure/cancellation, active-scan conflicts, cleanup reports and
foreign-key integrity. Runtime reconciliation is an application-service test.

## Local library lightweight index contract

`AppDatabase` owns SQL, decoding, revision checks and coherent cache reads;
`application/library/catalog.rs` selects ordered pages or full snapshots.
`library_catalog` owns Unicode matching, sorting, grouping, folders and physical
asset aggregation. Keep `source_path` typed; project only needed native fields.

- Summary/catalog/plain pagination share `LIBRARY_VISIBLE_TRACKS_CTE`. Count
  visible CUE tracks; hide a physical row only in roots also containing its CUE
  tracks. Another root can keep that physical row visible. Total bytes count
  each physical asset once, including hidden physical sizes carried by CUE rows.
- The default ranged page caches count/unique bytes/folders by `catalog_revision`.
  Compare that revision under the mutex in the page's read transaction. A cache
  miss streams row facts once; warm ranges decode only requested rows. Its
  expression index is `idx_media_items_library_order` on
  `lower(COALESCE(NULLIF(title, ''), source_path)), media_id`; SQL preserves exact
  empty-string/NULL fallback and SQLite `lower` behavior.
  Media/memberships/roots/covers/CUE mappings advance the public revision.
- Version 4 failure/backoff writes do not advance catalog revision. Failed local
  probes retain root, size/mtime and capped retry time. Changed fingerprints and
  explicit Full scans bypass backoff; successful tagless reads create no failure.
  A failed path cannot grant membership to a media row owned by another root.
- Share `MEDIA_ITEM_COLUMNS` / `media_item_select_sql`; decode explicit aliases
  into `library_catalog::TrackFacts`. Load CUE physical metadata once per FILE.
- Filtered/sorted/grouped views share a single-entry `Arc` projection cache.
  Its cache key combines the public catalog revision with private
  `projection_revision`, read in the same database snapshot. Two narrow triggers
  advance the private revision only when `media_items.updated_at` or
  `library_roots.updated_at` / `cue_encoding` actually changes. The public
  revision and `known_revision` API deliberately ignore those fields; callers
  using that public contract can still receive `None` while the private cache is
  refreshed. Cold misses serialize; SQL locks are released before Rust projection.
  Views and groups borrow cached rows and clone only output rows/selected groups;
  the public changed-catalog API retains its owned-result behavior. Text sorting
  trims and Unicode-lowercases each key once and remains stable for ties in both
  directions. SQL `lower`/`LIKE` are not equivalent to Unicode lowercase
  substring matching. Preserve folder/asset semantics before SQL pushdown.
- The CUE anti-join starts at `idx_cue_tracks_physical_media_id` and checks exact
  root membership. Keep the production query-plan regression. An uncontended
  snapshot benchmark is not mutex-hold instrumentation; an isolated SQLite plan
  comparison is not an end-to-end performance result.

## Media metadata update contract

Empty or missing embedded title/artist/album must preserve existing display
metadata, particularly online metadata saved before playback decoding. Nonempty
values replace it; present runtime duration/rate/channel fields update their
counterparts. External artwork changes only through its explicit writer.
Use `COALESCE(NULLIF(value, ''), existing)` for those display fields. Test external
metadata followed by `TrackMetadata::default()` and assert title/artist/album/art survive.

`media_items.codec` comes from scan-worker header probing, never extensions.
`MediaCodecUpdate::Unchanged` preserves it when playback did not probe;
`Probed(None)` clears obsolete encoding. Unsupported headers remain valid scan
results. Library summaries read this optional field without reopening files.

## Persistent queue ordering contract

Rows are occurrences identified by `entry_id`, including duplicate source paths.
`QueuePlacement` supports End/Next/After/Before; moves support End/Next/Before.
Insert/move/remove/shuffle changes are atomic.

`position_index` is original order; `shuffle_index` is playback order while
shuffled. Sparse keys begin with spacing `2^32`; all shuffle keys are null when
off and non-null when on. Reads select one column and tie-break by entry ID.
Moves under shuffle affect only playback order; append still reaches playback end.

Allocate between neighbors. On gap exhaustion, materialize the pre-update ranks,
rebalance that column inside the transaction and retry once. An inlined window
CTE can observe earlier updates and produce duplicate keys. Ordinary deletion
does not renumber. Missing anchors/entries and invalid moves leave all rows unchanged.
Test both shuffle modes, batch order, next/append, exhaustion, duplicates and failures.

## Persistent queue source identity contract

A queue row carries durable source authority, not just a path. Inputs and
snapshots never contain usernames/passwords.

| Selection or transition | Contract |
|---|---|
| Public | Persist public access with no key; later membership cannot grant credentials |
| WebDavExplicit(key) | Require the configured source and retain that exact key |
| WebDavInfer | Resolve membership at write time: persist the exact key for one match, freeze as public when there is no match, and reject multiple candidates. Playback never infers credentials for a stored queue row. |
| Deleted explicit source | Foreign key clears key; decode as `MissingWebDav`, allow listing but fail playback without fallback |
| Navigation/status/preload | Carry entry ID plus path/generation; stale work cannot affect a newer occurrence sharing the URL |

The database alone decodes pending SQL paths, access strings and provider JSON
into `QueueEntrySource::{OnlinePending, Path}`. Reject invalid JSON, mismatched
provider metadata, foreign-provider account ownership and pending rows without
track IDs. Identified paths missing metadata use provider identity-only data.
`OnlineQueueTrack` accepts typed metadata and serializes once. Shared metadata
types live in `track_metadata`, independently of application services.

`refresh_queue_entry_source` compares expected `Option<&str>`: None is pending,
Some is resolved. Only storage maps pending to an empty SQL value. CAS preserves
occurrence/provider identity. Account fallback is NetEase-only, never public QQ/Kugou.
Test missing/ambiguous sources, deleted keys, stale selected paths, duplicate
occurrences and late preload failures. See [publication](playback-publication.md)
and [remote fetch boundaries](remote-fetch-boundaries.md) for runtime ownership.

## History, playlists, accounts and favorites

- History stores media/source/session/event/time/position/payload in AppDatabase.
  `recent_playback_tracks` picks the latest load_requested/play per provider
  track identity, falling back to local media identity. Join current metadata and
  persisted online identity. Application lifecycle publishes only after insertion;
  see [history publication](application-services.md#playback-history-publication-and-ncm-scrobbling).
- Local playlist membership/order lives in app.db. Trim names/descriptions and
  reject empty names. Summaries sort by updated time descending with count/cover
  fallback. Add deduplicates input and existing IDs, prepends existing new media
  and shifts old positions. Removal reindexes from zero; media deletion cascades.
  Detail retains playlist order. Reorder compares expected media-ID order and
  rejects stale/missing identities. Test those transitions and typed SQLite errors.
- NCM cookies stay in the application account store, outside native projections,
  logs and diagnostics. Distinguish invalid IDs, missing accounts and database
  failures. Keep provider requests outside the DB lock.
- Protect persisted NCM cookies and WebDAV passwords with current-user Windows
  DPAPI. Store ciphertext in `app.db` and keep credentials out of portable settings
  backups. If system protection is unavailable, reject new credential writes.
  A Windows profile that cannot unlock a saved credential needs a fresh sign-in
  or password entry.
- `local_track_likes.added_at_epoch_secs` records first admission. Repeated true
  preserves it; NULL stays unknown.
  Weekly counts include only known timestamps in the current local-calendar week.
