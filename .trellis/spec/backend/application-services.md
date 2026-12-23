# Embedded application services

## 1. Scope / Trigger

Applies to `crates/sumi-application/src/application` and GPUI startup/projection.
Read this before adding application operations or changing worker lifetime,
publication, admission or persistence.

## 2. Signatures

- `AppOptions::in_directory(directory)` constructs explicit paths and defaults.
- Persisted online/download/library-scan settings, queue metadata and VCP private
  settings require their current fields; only a missing file or the owning store
  error policy selects fresh defaults. Do not fill incomplete documents field by field.
- `AppRuntime::launch(options) -> Result<(AppRuntime, oneshot::Receiver<Result<AppServices, AppError>>), AppError>` starts an owned background runtime.
- `AppRuntime::start(options) -> Result<(AppRuntime, AppServices), AppError>` is
  synchronous and must run outside an async executor and the GPUI thread.
- `AppRuntime::request_shutdown(&mut self)` closes admission without blocking.
- `AppRuntime::shutdown(self) -> Result<(), AppError>` joins the actual owner;
  call off the UI/async executor thread.
- Service methods return `Result<Ticket<T>, AppError>`; await `Ticket::result()`
  on async callers, or use `blocking_result()` on a background OS thread.
- `AppServices::background_executor()` lends the existing Tokio executor to
  embedded adapters. It does not retain application state or the directory lease;
  the adapter owns cancellation and joins its task handles during shutdown.
  Adapter shutdown cancels its own asynchronous reads before closing the
  application owner, so no projection waits for runtime-wide task cancellation.
- `AppServices::subscribe()` returns a domain revision subscription. Register
  before initial reads; refresh relevant snapshots after invalidation.
- `PlaybackService::events()` returns typed `messages::Event` notifications.

## 3. Contracts

`sumi-application` owns playback, queue, library, accounts, provider policy and settings.
It directly uses pinned Core audio/DSP APIs. `AppServices` holds weak state:
retained UI handles cannot keep the audio runtime or data-directory lease alive.
`AppState` is crate-private. Adapters never lock the player or write databases.
The optional `PlaybackMonitor::read` gives immutable telemetry without exposing a
player. Runtime diagnostics describe embedded application work; transport-specific
WebSocket cadence and delivery counters are removed with the retired API host.
`read(true)` returns one shared `Arc<SpectrumFrame>` with the output sample rate
and both channel spectra from the same window. See [native spectrum](../frontend/native-spectrum.md)
for channel and window semantics. The monitor holds only a weak runtime reference. Read
spectrum only for a visible, playing consumer; requests refresh a one-second worker
demand lease, cleared on the next audio batch after expiry. Paused playback produces
no batches, so the demand bit may remain set until resume, but the callback does no
spectrum work while paused.

`Runtime::launch` captures process inputs once and passes explicit values to
`AppRuntime`. `environment` owns process input parsing;
`application::RuntimeLimits` owns explicit application limits, and WebDAV fallback
is a separate `AppOptions` input. Existing settings JSON wins over bootstrap
defaults; environment-derived engine values seed missing or corrupt-file recovery
only.

`AppState` retains the player's `Arc<SharedState>` separately from
`Mutex<AudioPlayer>`. Read shared telemetry and atomic controls through that stable
handle; acquire the player mutex only for control operations or configuration that
is owned by `AudioPlayer`. Do not lock the player just to clone its shared handle.
Playback timing captures `PlaybackPhaseTimestamps` from that handle, then computes
durations from the immutable sample without `AppState`, database or runtime access.

Audio settings commits are serialized on the ordered control lane. Their synchronous JSON persistence runs without holding either `Mutex<AudioPlayer>` or the coordinator snapshot mutex; after the save, the lane reacquires the player for runtime apply and publishes effective receipts. This lets snapshots take the state mutex while storage is slow and avoids parking the player mutex on file I/O. Preview/expiry/cancel still update preview overlays and runtime actuators synchronously on that lane. The audio callback never takes either control-plane mutex.

Queue mutation receipts are lightweight: replace/enqueue/remove/clear and library
enqueue return `Ticket<()>`. `QueueService::queue_tracks` is the online queue
entry point; the obsolete NCM direct enqueue/play paths are removed. NCM services
and account-owned mode workflows share the existing internal request runner,
account/context capture, deadlines and checked ordered commits. They do not expose
`AppServices` by deref. Queue insertion, invalidation, prepared replacement and
selected-occurrence loading have one queue owner. FM pool/lifecycle belongs to
`PlaybackDomainState`; heartbeat orchestration belongs to `QueueService`. Provider
modules fetch and parse recommendations without calling queue/playback owners.
Native views reload from committed domain revisions, never both a command
completion and an event. Application commands return receipts after their
mutation tickets commit. The queue service owns its full projection; do not read
the entire queue after a mutation. Mutation errors remain errors and must never
be replaced by a later successful read. All append paths use the single
`queue_order_changed` invalidation/intent entry.
`PlaybackSnapshot.current_queue_entry_id` identifies the current occurrence of a
source; queue-load finalization publishes it with the shared cursor. Path/media
identity cannot distinguish duplicate queue entries.

Ordered transport/settings use bounded admission. Slow database, provider,
artwork, scan and manual-next completions use separate bounded work. Accepted
operations reach terminal completion; full queues return `Busy`. Cancellation
checks and generation guards reject stale publication; they do not pretend an
already committed mutation was undone. Publish domain revisions after commit.

`Jobs::spawn_prepared` reserves supervisor capacity before submitting synchronous
preparation to the ordered control lane. Preparation is enqueued before the service
method returns, retaining FIFO with later user commands. A full supervisor admits
no preparation; a rejected control submission resolves the supervisor's ticket
with that error and releases its capacity. Accepted supervisors drain on shutdown.
The caller still owns remote work, deadlines, cancellation and checked commit via
`submit_wait`; there is no extra oneshot relay or generic business transaction.

The application event bridge owns end/preload, queue/listening effects and
position publication. `Changes` owns both domain revisions and typed event
broadcasts; playback producers do not call back into the bridge. A queue delta
publishes its revision once before `notify_queue_updated` sends the typed event,
so notifying subscribers cannot erase the delta or advance its revision twice.
The queue journal retains at most 64 linked publications and 4,096 changed rows
in total. Merge by occurrence ID, following queue revision links across unrelated
domain changes. A stale writer, full invalidation or oversized batch breaks the
chain. Readers outside the retained chain reload. For eligible inserts, project
up to 500 IDs per query in one read snapshot and invalidate on missing rows.
Typed subscribers are optional. Callback flags are coalesced and polled by the
bridge at 50 ms because callback producers cannot wake it. Coalesced transport
flags publish the final player state; transport snapshot invalidation is a
separate signal and does not claim an output or playback action. Durable
`PlaybackSnapshot::seek_revision` recovers small seeks after delayed event
delivery; an old event must not reset a newer clock.

Anonymous QQ/Kugou search and collection completion stay on the online job lane.
`run_catalog_fetch` checks shutdown, caller cancellation and the whole-operation
deadline both while waiting and before returning. It does not submit an empty
control job. Account snapshots and NCM revision checks retain their ordered owner;
local library reads run on `db_jobs` and use database read snapshots.

### Account-bound provider services

`AppServices` exposes account, NCM, NCM catalog/playlist/cloud, and provider-neutral
catalog services. Provider calls return bounded `Ticket<T>` work and normalized
application DTOs; views do not parse upstream response JSON or own provider
credentials. `AccountSummary` omits cookies and exposes only `has_cookie`.

The account service verifies all NetEase sign-in inputs against the authenticated
profile. Startup and active-window checks use the same service as explicit
refresh. A confirmed guest or expired session clears the matching credential
and active pointer in one transaction. Transport errors, incomplete identity
responses and mismatched account IDs preserve the stored credential. Display
fields such as nickname are optional when the identity is verified. A valid
renewal replaces the captured credential while retaining
the account identity. Logout clears local credentials before attempting the
upstream logout. Late session results must still match the captured account and
credential before they may change either.

NetEase account summaries take VIP status from the authenticated profile and
user level from the user-level endpoint. Account album counts enumerate the same
subscription pages as Favorites. Online likes use the red-heart ID set for
membership and the owner's liked playlist detail for default track order.
Detail batches and likes mutations retain the selected account revision.

NCM work captures the active account, cookie, and account revision on the control
lane. The shared request runner applies the request deadline and rechecks the
captured revision before committing results or publishing mutations. A switch
away and back does not make an old response current. Account identity changes
advance the revision, retire account-bound playback state, reconcile online queue
ownership, and publish account/transport invalidation. Account-owned recommendation
playback and provider mutations follow their dedicated contracts in
[home recommendations](./home-recommendations.md),
[recommendation playback](./recommendation-playback.md), and
[cloud matching](./cloud-match.md).

`NcmCatalogService` and `NcmPlaylistService` return typed track, playlist and
page models. `NcmService::home_feed` returns only the home sections and retains
successful sections alongside explicit per-section errors. Discover operations
validate their paging/category inputs and return normalized cards or tracks.
`CatalogService` owns provider-neutral search and delegates NCM searches to the
account-bound catalog service. `AppServices::public_catalog` exposes
`PublicCatalogService` for anonymous QQ/Kugou collection pages, streams and lyrics;
account-bound NetEase collections and assets stay with the NCM services. Search
and asset operations no longer share a partially supported service interface.
A continuation is bound to its complete query identity; reject
stale continuations before network work. The internal `sumi-ncm-api` crate owns
NetEase HTTP transport, request encryption, cookie handling, XEAPI session state,
and shared typed endpoint envelopes.
`sumi-application` owns account selection and revision checks, business
workflows, and conversion into application DTOs.
Workflows with endpoint-specific operations not covered by a typed method use
the same client's raw request entry point; they do not duplicate transport or
cryptographic behavior.

NCM track resolution uses the selected quality and configured fallback/trial
policy, then records resolved display metadata and provider identity through
application-owned database operations. These persistence writes are best effort
and do not discard a successfully resolved stream when storage fails.
Queue and playback workflows commit with captured account revision and playback
intent through their respective owners. Supplement and lyric requests
return typed models, retain per-source errors where applicable, and support
cancellation; they do not expose raw provider envelopes.

### Media identity and queue navigation

`media_id_for_path` is the canonical identity for a local media path. It
normalizes the path, uses forward slashes and case-folds it. Provider identity
uses `TrackId` and persisted online-source mappings. Neither media nor provider
identity identifies one queue occurrence: `entry_id` is the occurrence identity
for cursor state, navigation, status updates, and preload ownership. Duplicate
paths or stream URLs are valid separate queue entries. When both an entry ID and
path are supplied, require them to identify the same persisted occurrence.

The queue service owns previous/next selection and transport commands. Adjacent
availability is derived from the current occurrence and effective queue order,
including shuffle order; without a current occurrence both neighbors are empty.
Previous/next controls request that projection rather than computing neighbors
from a rendered list. Previous may select an already played row. Persistent-queue
next selects the effective successor and enters the existing resolution/load
path; radio mode routes next through FM. Queue mutations pass through the single
order-change invalidation point so an obsolete preload cannot be promoted after
its successor changes. Selecting a library track for immediate playback loads
that occurrence after its next-position mutation, including when it already
occupies the next slot. Persistent key allocation, rebalance and transactional
guarantees are specified in
[database guidelines](./database-guidelines.md#persistent-queue-ordering-contract).

### Playback history publication and NCM scrobbling

After `append_playback_history` succeeds, the playback lifecycle raises the
history invalidation flag; the application event bridge publishes typed
`HistoryUpdated`, and history views refresh through `LibraryService`. A failed
insert publishes no history invalidation. Generic play/pause/track events do not
substitute for this history signal. History row identity, ordering, and query
projection remain database responsibilities.

NCM scrobbling defaults off and is owned by playback lifecycle. It binds an audible listening
session to the persisted NCM source identity, accumulates only active playback
segments across pause/resume, and settles after positive rounded actual play time.
It respects the scrobble setting, the account that owned the round and the session
generation; successful settle submission marks the source as scrobbled. Views do
not run a wall-clock timer or call the provider directly.

Each committed gapless transition and successful repeat-one restart gets its
own playback session, local listening record and provider rounds. A repeat
keeps the queue cursor. Opening an already audible session releases the NCM
session lock before starting the first segment. On normal shutdown the owner
stops playback, settles the active NCM round, then drains the dedicated bounded
report jobs. In-flight sends get up to four seconds of shutdown grace. A timeout
is logged and leaves the source unmarked. No report survives process exit.

The captured session fixes both the selected report mode (`legacy` web log or
`ncbl` encrypted NCBL v3) and account identity. Legacy sends `startPlay` on the
first audible segment and `play` on settle. NCBL v3 skips the start event and sends
the settle record only, retrying each transient upload send up to three times
with bounded backoff. A queued request rechecks that its captured user remains
the active account before attaching the current cookie. NCBL posts separate `_plv`
and `_pld` encrypted records through `sumi-ncm-api`; success means both upload
acknowledgements named the submitted files, not that the service updated a
listening count. PlaybackSnapshot does not currently retain per-track NCM fee
metadata, so the NCBL payload reports `fee: 0`; full fee-field parity is pending.
A report-mode change applies to the next captured playback session. Collection
source IDs are included only when the captured NCM source page explicitly
identifies a supported playlist, album, artist, or radio page; otherwise the
track ID is reported as the source.
The playback lifecycle projects captured session data into the typed
`NcmScrobbleReport` at the API boundary. It owns account, mode, and elapsed-time
decisions; `sumi-ncm-api` owns legacy log and NCBL protocol field names and
serialization. Cookie remains an explicit transport input and is not part of
the playback report.

### Local library catalog projection

`LibraryService` owns catalog snapshots, changed-snapshot reads, filtered views,
groups and track details. `application/library/catalog.rs` chooses the ordered
database page or coherent snapshot; `library_catalog` owns Unicode matching,
sorting, grouping, folder projection and physical-asset aggregation without a
database or runtime dependency. Projection work over a full snapshot runs after
the database lock is released. Root membership and CUE visibility, revision
cache coherence, and query-plan invariants remain in
[database guidelines](./database-guidelines.md#local-library-lightweight-index-contract).

After committed library cleanup, the application reconciles the returned paths
and session IDs with playback state: cancel matching preloads, detach removed
queue occurrences, remove matching active/scrobble sessions, persist the queue
snapshot and publish invalidations. A loaded source may finish from its existing
buffer. Database cleanup does not delete audio files.

`player/preload.rs` owns player-side gapless preload setup, cancellation and
promotion readiness. `application/playback/queue_preload.rs` owns persistent
queue selection, source resolution, row status and retry policy. Player settings
application remains in `player/playback_config.rs`.

### Sparse queue projection after key rebalance

1. **Scope / trigger:** queue insert or move can exhaust the sparse-key gap and
   rebalance every key in a queue order.
2. **Signatures:** database mutations return `QueueMutationResult { entry_ids,
   projection_requires_reload }`; a move returns whether it rebalanced.
3. **Contracts:** ordinary sparse writes publish only affected rows as a queue
   delta. Rebalancing either the playback-order key or the original-order key
   sets `projection_requires_reload`; publish the queue revision without a delta
   so GPUI falls back to one complete committed projection read.
4. **Validation / errors:** invalid placement rolls back all key changes. A
   projection read failure retains the last committed UI snapshot and retries on
   a later queue revision.
5. **Cases:** good: a normal insert decodes no unrelated rows; exhausted gaps
   refresh every row whose key was rewritten. Bad: send only the moved row after
   a full reindex, leaving retained rows sorted by stale keys.
6. **Tests:** assert ordinary insert reports no reload; exhausted-gap insert and
   move report reload; at the service boundary ensure a rebalance clears the
   chained delta and `entries()` returns the full persisted order. The GPUI
   reader must use its normal full-read path when no matching delta exists.
7. **Wrong / correct:** wrong: always publish the changed entry IDs after
   `allocate_queue_keys_tx` reindexes. Correct: propagate the reindex flag and
   invalidate the partial projection only for that mutation.

windowed seek admission is asynchronous. Publish `seek_revision` and the seek flag
only after the callback successfully applies the authoritative clock position.
Rejected, superseded and already-consumed requests publish no completion. An
admission-time notification can expose the old clock forever while paused,
because paused playback has no periodic position event to repair it. Completion
publication uses existing atomics only; no callback locks, allocation or I/O.

Engine flag bits are coalesced invalidations, not an ordered event history.
When multiple play/pause/stop/end flags arrive in one bridge tick, publish the
actual final `PlayerState` once. Fixed flag-order replay can publish stale pause
after a newer play and leave cached native controls wrong indefinitely. Retain
queue/seek notifications and suppress an obsolete ended notification when a newer
track is already playing. The two-subscriber combined-flags regression covers
each final state without timing sleeps.

Desktop selects `SUMI_DATA_DIR` or the standard local native data directory.
On Windows, the default directory is `%LOCALAPPDATA%/Sumi`.
Explicit `RuntimePaths` isolate instances; shared data directories fail lease
acquisition, while distinct directories are independent. Never temporarily edit
process environment to configure an embedded runtime.

Fresh application runtimes use `EngineSettings::application_defaults()`, which
sets the fresh-install saturation/dynamic-loudness defaults. The
lower-level `EngineSettings::default()` is not the application startup policy.
The environment adapter shares those fallback booleans; saved disabled choices
remain disabled on reopen. Compare actual DSP settings before accepting resource
measurements, or a default regression can look like a performance improvement.

Runtime shutdown closes admission, cancels work, wakes waiters, drains required
persistence, joins owned workers and releases audio/storage/lease resources.
GPUI joins its startup and projection workers before the application owner.
No detached application thread or force-kill counts as successful close.

## Analysis and service ownership

`AnalysisRuntime` owns its admission capacity, job deadline, cancellation tokens
and worker shutdown. Its `run` / `run_with_token` methods take work, not AppState.
`AppError` remains typed through analysis and scans: Busy, Closing, Cancelled and
Timeout are selected at their source. Decoder cancellation is mapped by its enum
variant. Never infer an error category from its text or a later token sample.
A timeout may return before the worker exits, but capacity and ownership remain
held until actual exit; cancellation still fences persistent scan commits.

`TaskRegistry` owns task records, cancellation handles, ID allocation, persistence,
recovery and retention. Active workers retain their records even after a terminal
reply; only owner release makes them eligible for pruning. Wait for cancellation
commit fences outside the registry mutex. `LibraryScans` owns scan dispatch,
concurrency, worker limits and supervisors, including close/drain.

`AnalysisState` contains audio-analysis data and supervisors only. IR loading and
playlist import supervisors belong to playback. WebDAV owns its default source
and probe metrics. Startup timing and the runtime cache budget are runtime-wide
AppState values; diagnostics project owner snapshots without mutating them.
`sumi-qq-api` and `sumi-kugou-api` own their respective login and refresh
protocols, search, collection, lyric, comment and stream requests, and wire
envelope validation. They accept application-configured HTTP clients and do
not depend on each other or `sumi-application`. The application owns credential
storage, account revisions, cancellation, domain mapping, cross-source matching,
quality selection, URL admission, and fallback decisions.

`sumi_kugou_api::gateway::GatewayRequest` owns the anonymous client
identity/time, Android defaults/headers, exact-body signing, bounded response
decoding and KG envelope handling. Catalog search, collection, stream and comment
adapters supply endpoint-specific fields and parse domain results. `None` sends
no body; `Some(JSON)` serializes once for both signing and transmission. The
playback key and artist body key use the same request identity/time as the query.
Adapters must not reach into catalog search or comment internals for protocol code.

`catalog::kugou_variants` owns hash validity and quality selection across search,
playlist and resource shapes. Wire adapters extract quality/hash/size facts. A
valid hash remains a playback candidate without a reported size; a display badge
requires a positive finite size as well.

`library_catalog` owns the shared local-track search fields and artist-name
separators used by application queries and GPUI. Consumers retain their own query
operators, sorting and route-specific filtering; GPUI owns cancellable background
matching and presentation indexes.

`ncm::song::SongFacts` owns song field aliases, validity and advertised quality
evidence for browse, summary and detail projections. Lists require positive ID
and nonempty title; metadata-only detail may omit them. Advertised quality needs
positive bitrate, level or privilege evidence; an empty quality object is not
evidence. Use the shared `Lossless` label. Download authorization remains a
separate rule. Collection parsing does not pass through song facts.
Native NetEase song rows use the base audio formats for list badges and
`alia` / `alias` for the visible subtitle. Provider quality evidence and
metadata aliases remain available in their other projections.

`catalog::CatalogTrack` and `CatalogCollection` are the shared song and collection
models. NCM wire parsing produces them directly; mixed search/suggestions use
`CatalogEntry`, while song-only containers accept `CatalogTrack`. NCM-only flags,
alias and download ceiling belong to `NcmTrackDetails`. Native views and queue
inputs consume these facts directly; do not reconstruct the removed mixed
`browse::Entry` or an equivalent flattened DTO. Daily archives use the new typed
track encoding; there is no old-shape reader.

`AppServices::comments()` owns cross-provider comment tasks. `page(request,
Cancellation)` has one admission, a 12-second deadline, cancellation and closing
checks. QQ/Kugou reads are anonymous and never capture/check NCM account revision.
The private NCM adapter owns its account snapshot and commit guard. `set_liked`
is an accepted NCM mutation and is not cancelled merely by closing its dialog.
Provider metadata matching is a pure function under `providers::metadata_match`.

## Library scan admission and lifetime

1. **Scope / trigger:** changes to library scan admission, cancellation, root
   removal or shutdown in `analysis/library.rs` and `library_scheduler.rs`.
2. **Signatures:** `AnalysisService::scan_library(LibraryScanRequest)` returns
   `Ticket<StartedTask>`. Acceptance may mean `TaskStatus::Queued`; it does not
   imply a blocking worker has started. `cancel(id, LibraryScan)` uses the same
   task identity. `LibraryService::delete_root(id)` retires pending work but
   rejects a root still reserved by a running worker.
3. **Contracts:** at most 32 pending scans, one pending intent per classified
   root, plus configured running concurrency. Repeated pending requests return
   the same task ID. A running root may have one rerun. Dispatch chooses the
   oldest eligible root, skipping reruns whose root is still running. Existing
   `LibraryScans` owns bounded async supervisors; oneshot dispatch allocates no
   waiting OS thread. The supervisor always joins its blocking scan. Only the
   control lane mutates scheduler ownership; never hold the scheduler mutex
   while acquiring task-record locks or doing database I/O.
4. **Validation / errors:** a full pending queue returns `Busy` before root/task
   creation. If the supervisor lane rejects work (including while canceled
   supervisors are retiring), return its error, terminalize the created task
   and release its token; never return an accepted receipt. Running cancellation
   keeps the root reserved until actual exit.
   Pending cancellation removes its dispatch sender and never starts a scan.
   A canceled pending supervisor cannot overwrite a newer root status. Close
   cancels pending requests, joins running scans, persists terminal tasks and
   clears temporary seen sets even after worker panic. SQLite roots are unique
   by `(source_kind, COALESCE(source_key, ''), source_path)`. Normalize local
   paths and WebDAV collection paths before lookup; never rebind another source.
   Public `LibraryScanMode` and request shapes stay unchanged. Private
   `ScanIntent` carries the mode and bounded forced-cover directories through
   pending merges and same-root reruns. Full cannot be downgraded; more than
   256 directory keys or 64 KiB of keys promotes the intent to Full and clears
   the narrower set. Full bypasses metadata fast paths without rebuilding media
   IDs or memberships.
5. **Good / base / bad:** good: B can use a free slot while A's rerun waits for
   A's worker; base: one local scan completes; bad: returning Busy solely
   because all worker slots are occupied, spawning blocked threads for every
   pending request, or treating a canceled task record as proof of worker exit.
6. **Tests required:** deterministic held-worker fixtures cover capacity,
   coalescing, FIFO among eligible roots, cross-root concurrency, queued/running
   cancellation, deletion preserving files, shutdown join, worker panic,
   rejected supervisor admission and independent source identities. Run
   `cargo test -p sumi-application --lib --locked application::analysis::` and native
   `library::roots::` adapter regressions. These are not UI visual acceptance
   or measured CPU/RSS evidence.
7. **Wrong / correct:** wrong: release root ownership immediately in `cancel`.
   Correct: remove queued dispatch synchronously, but release running ownership
   and its semaphore permit only after the supervisor joins the actual worker.

### Local scan stages

`library_worker` coordinates bounded channels, worker lifetime, progress and final
publication. It joins every probe thread even when an earlier thread fails, then
joins the writer before reporting the scan result.
`discovery` enumerates media paths and returns CUE paths. `probe::ProbeContext`
uses immutable catalog/retry snapshots and cover policy to produce `ProbeResult`;
it has no application-state or database handle. `cue::prepare` reads catalog and
file metadata into `CueScan` without publishing changes. `writer` accepts those
results and the database, owns batch limits/commit gates/file-version checks, and
returns progress or cleanup facts. Runtime queue reconciliation and final scan
publication remain in the coordinator. These stages are direct calls with typed
results, not a configurable pipeline framework.

Byte permits follow retained scan payloads from producer through the 64-slot
queue to writer batches: 64 MiB aggregate and 8 MiB per item. This accounts for
retained payload estimates, not a hard RSS ceiling. Cache-success embedded covers
clear their byte buffers before enqueue; oversized fallback/lyric items fail
explicitly at admission. Dropping work, cancellation and errors return permits;
lyrics are stripped before persistence.

### Automatic local scans

`LibraryScanSettings { scan_on_startup, watch_folders }` defaults both fields to
true and persists independently of engine settings in `library-scan.json`.
The runtime owns one OS watcher and a sleeping supervisor. Keep one dirty entry
per root, debounce 600 ms with a 3 s maximum postponement, and promote overflow
to Full. Image/CUE events retain Incremental mode and force cover/metadata probes
for affected directories; merges preserve that intent, including both rename
parents. Ignore Access and app-data writes. WebDAV is never filesystem-polled.
Automatic scans call `rescan_library(root_id, mode)` on the same control lane:
late events for deleted IDs must return NotFound, never recreate roots by path.
Rescan uses the persisted kind/key/path identity, including older DAV path
spellings; reclassifying that identity must not allocate a new root ID.
Shutdown drops watches off the async executor and waits for EventHandler Drop;
notify on Windows only sends Stop from its own Drop and does not join there.

Local parsing captures exact file size and SystemTime, then revalidates inside
the database writer lock. A changed file aborts the batch and finalization.
All scan data commits hold the cancellation commit gate; after cancel returns,
no later scan write may enter. Do not hold that guard while submitting work to
the control lane. Shutdown clones bounded active tokens before canceling them:
never hold a token registry lock while waiting for the commit gate, since
finalization/task cleanup can need that registry. Set the cancellation flag
before draining an in-flight commit. Failed/offline traversal must not finalize missing members.
Tests cover real add/content-change/rename/delete/offline/recovery, settings and
restart, bounded storms and late removed-root events. Runtime tray CPU evidence
is separate from deterministic tests.

## 4. Validation & Error Matrix

| Condition | Result |
|---|---|
| Full bounded queue | `AppError::Busy`; no silent accepted-command loss |
| Closing/dead runtime | `AppError::Closing`; weak handles cannot resurrect it |
| Nonfinite/negative seek | `InvalidInput` before mutation |
| Held provider/next load | Pause remains deliverable on the control lane |
| Stale track/account intent | Reject stale success and stale error publication |
| Broadcast lag | Refresh typed snapshot and durable seek/domain revisions |
| Zero subscribers | Engine, queue, preload and listening effects still execute |
| Startup failure/early close | Join acquired resources and release the lease |
| Persistence failure | Preserve prior durable state; surface failure |

### Relative playback controls (2026-11-14)

1. **Scope / trigger:** adapters receiving relative playback or mode input.
2. **Signatures:** `PlaybackService::{toggle_play, cycle_repeat, toggle_shuffle}`
   return `Result<Ticket<PlaybackSnapshot>, AppError>`, like absolute controls.
3. **Contracts:** derive the target inside `state.control.submit`, after earlier
   accepted operations. Play toggles the actual engine Playing state. Repeat
   cycles Off → All → One → Off; shuffle toggles Off → On and On/Heartbeat → Off.
   Reuse absolute mode apply helpers, including `queue_order_changed`, revision
   publication, database errors and snapshot enrichment. Do not add UI desired
   state or reinterpret engine admission as completed output.
4. **Validation / errors:** full/closing queues preserve Busy/Closing; failed
   shuffle persistence does not publish success. Cold/exclusive output startup
   and pending engine commands still obey engine semantics, requiring separate
   hardware validation from a shared-mode resume.
5. **Cases:** good: an absolute All admitted ahead of two repeat cycles yields
   One then Off. Base: a playing engine toggles to Paused. Bad: UI handlers each
   select All from an old Off snapshot.
6. **Tests:** `relative_controls_resolve_after_prior_queued_mutations` holds the
   lane while admitting mixed absolute/relative operations; assert each ticket's
   mode/state, final state and Heartbeat exit. The explicit native integration
   covers bursts against real output and subsequent pause/seek/resume behavior.
7. **Wrong / correct:** wrong: snapshot in the adapter, then call `repeat(next)`.
   Correct: call `cycle_repeat()` and resolve the target on the service lane.

### Explicit real-output acceptance probes (2026-11-16)

1. **Scope / trigger:** headless device probes using `AppRuntime`, diagnostics
   and playback services; pure unit tests cannot establish device acceptance.
2. **Signatures:** `shared_resume_probe OUT SILENT_WAV WINDOW_MIB CYCLES HOLD_MS
   [--paused-seek]`, owned by `tools/performance/native/shared_resume.py` with
   `--binary`, `--audio`, `--out`, `--source-commit`, `--window-mib`, `--cycles`,
   `--hold-ms` and optional `--paused-seek`. OUT is fresh; explicit paths isolate
   settings/DB/cache; shared output and windowed are selected through `AppOptions`.
3. **Contracts:** a `Ticket::result()` timeout does not stop accepted blocking
   work. `AppRuntime::start`, `shutdown` and Drop may wait for owner completion.
   A separate process owner bounds startup, measurement and shutdown, persists
   measurement results before shutdown, and reaps its own child after a deadline.
   A forced exit is never successful shutdown. Resume requires both position and
   heartbeat advancement on a current active shared stream. The public windowed
   `latest/applied_seek_serial` fields describe WindowSeekRequest, not the
   independent ProducerControl source-seek serial. A single-sender source probe
   can require generation unchanged, epoch increased, exact target origin,
   active identity and source request/applied counters each +1, followed by
   position at target and actual progress.
4. **Validation / errors:** a play ticket is admission, not output proof; a
   retained target invalidates out-of-window coverage. Missing progress, load
   error, late observation, health counter increase, invalid sampling gap,
   timeout or incomplete normal shutdown fail the scoped case. Preserve raw
   timestamps and terminal evidence, including failures.
5. **Good / base / bad:** good: isolated actual output, source adoption evidence,
   normal owner join and raw diagnostics; base: ordinary shared pause/resume;
   bad: accepting a pre-shutdown measurement after killing its hung owner.
   Silent PCM does not certify compressed-stream decoding or audible quality.
6. **Tests required:** `test_shared_resume.py` starts actual owned child processes
   to prove startup/measurement/shutdown deadlines reap them and ordinary exit is
   preserved. Device cases independently check exact cycles, positive progress,
   zero new underrun/DSP/shortfall counts and unchanged frozen identities. Reports
   name remaining source/device/duration/listening conditions explicitly.
7. **Wrong / correct:** wrong: compare a source-seek counter to a window-seek
   serial, or wrap only a ticket in `tokio::time::timeout`. Correct: use source
   adoption evidence and supervise the full application's OS process.

## 5. Good / Base / Bad Cases

Good: a held next-track resolution does not delay pause; closing joins both lanes.
Base: a typed play ticket completes and a snapshot observes actual state.
Bad: recreating an application operation in a UI dispatcher or exposing mutable
`AppState` to a view merely to avoid calling an existing service.

## 6. Tests Required

Run `cargo test --workspace --locked`, strict all-target/all-feature Clippy and
the explicit real-output integration:
`cargo test -p sumi-desktop-gpui --locked integration:: -- --ignored --test-threads=1`.
Cover bounded admission, held/stale work, independent zero-subscriber effects,
snapshot recovery, startup/normal/repeated close, directory conflicts/reopening
and persistence failures. Use completion barriers for ordering assertions.
Application behavior belongs in `sumi-application` tests; native projection
behavior belongs in the desktop integration tests.

## Current-track lyric identity and cancellation (2026-11-11)

### 1. Scope / Trigger

Applies to `assets::AssetService::current_lyrics`, its cache/provider pipeline and
native metadata projection. Provider stream URLs and local audio-cache paths can
represent one NCM song. Display metadata is not a stable provider identity.

### 2. Signatures

- `current_lyrics(CurrentLyricsRequest, LyricsRequestControl) -> Result<Ticket<CurrentLyrics>, AppError>`
- `NcmService::track_lyrics` retains its public signature; the crate-private
  `track_lyrics_with_cancellation(request, cancel)` forwards cancellation into
  the actual provider future through `perform_cancellable`.
- Native `fetch_lyrics` projects the service result for both the main player and desktop lyrics.

### 3. Contracts

Capture playback path/generation on control. Infer NCM song ID
from `online_track_sources` for that path off-thread, not from a newer UI snapshot.
A conflicting explicit/stored ID fails closed. Overrides precede sidecar/embedded
lyrics, which precede cache/provider. Runtime embedded lyrics are valid for
online tracks without filesystem probing. Known IDs use
`online-lyrics/ncm-{id}.json`; unknown local tracks retain normalized metadata
hash names. Unknown online media
must not initiate speculative metadata search. Empty lyrics are not cached.

The same normalized provider order, format order and optional AMLL endpoint
drive online selection and parsed-cache reuse. Cache reads admit at most 2 MiB
per entry and restore the selected lyric's original source and format badge.
Earlier entries without a selection policy expire on read. A successful
metadata match can retain its NCM ID as a lookup hint across selection changes.
The hint stays scoped to that metadata identity and grants no authority to
upgrade a local lyric. Provider adapters resolve their candidate and track
identity. One selector handles AMLL fallback, format priority and cancellation.
Known-provider requests retain captured title, artist, duration and provider
metadata for fallback to other providers, including NCM-origin tracks. These
matching fields do not alter the stable provider/ID cache filename.

With online preference and automatic selection enabled, peer requests run
alongside the track's own provider. Without a local baseline the owner can
publish an initial result. A higher-priority cross-provider candidate must
match the available baseline before it can replace it. Verification uses a
bounded blocking pool, corrects consistent timing offsets and can supplement
missing translation and romanization. KRC language data participates in this
selection. Parsed KRC, QRC, YRC and TTML caches require parser version 5.

`PublicCatalogService::lyrics` returns the parsed format with the lines under
one 12-second deadline and cancellation token. Display, cache and the native
probe use the returned format. Download metadata uses the same service with
the default order. QQ uses inline LRC translations first. If absent, a successful
primary response can trigger one `GetPlayLyricInfo` request for the same MID,
limited to two seconds with 250 ms reserved for completion. Translation failure
or budget exhaustion preserves the original lines without a partial merge.
Kugou requests KRC when it ranks ahead of LRC. Empty, corrupt or untimed content
allows one LRC request for the same candidate. Transport and business errors
stop the attempt. The default order puts KRC after QRC and before TTML. Saved
orders retain their priorities and append omitted formats.

The entire result, including errors, crosses the final control-lane track and
source-dependency checks. Publish resolved lyrics before queuing the optional
atomic cache write. The writer uses the existing cache guard and checks that
the track and source dependency are still current. Observers receive the
publication even while the ticket awaits cache completion. Work never occupies
GPUI or an audio callback.
`LyricsRequestControl` is the single request owner for baseline, optional upgrade,
completion and cancellation notifications. It uses one ticket: publish a local
or provider baseline first, then allow a strictly higher-format exact-ID upgrade
through the same control while retaining the final ticket. Baseline-local
dependencies remain account-independent; only the optional fetch records its
actual NCM account dependency, so account changes cancel that fetch without
discarding the local baseline. Observers await `wait_update(after_version)` without
occupying an OS thread, and
wake on publication, completion, error, cancellation or supervisor exit. Each
control belongs to one request and its result; submitting a clone again is
`InvalidInput`. A retry creates a new control and native lyric revision rather
than resetting the dependency of an earlier request. Highest-priority baselines
do not admit impossible provider upgrades.

`CurrentLyrics.lyrics` shares an `Arc<Vec<LyricLine>>` between notifications and
the ticket. A repeat publication with the same allocation, format and source
keeps its version. The desktop drains the ticket on success, failure and
cancellation, then calls `release_finished_value`. The control retains the
account dependency for later invalidation. An already projected final version
is reused without rerunning segmentation or CJK conversion.

Native metadata owns a track generation and a separate lyric revision/cancellation
token. Track/tag replacement invalidates both assets. Account replacement
invalidates only lyrics that actually depend on the obsolete NCM account; it
preserves artwork and the track generation. Directory changes and manual refresh
invalidate only lyrics. Publication checks the track identity and,
for lyrics, the lyric revision under the same guard. Artwork retains its bytes and
revision through repository edits. Shutdown cancels obsolete work. While holding the track
guard, reject replacement after stop; otherwise a late event could mint an
uncancelled request after shutdown. Dropping a `Ticket` alone is not cancellation.

### 4. Validation & Error Matrix

| Condition | Required result |
|---|---|
| First uncached online play with persisted NCM ID | Exact-ID lookup; not terminal empty and not title search |
| URL renewal or local audio-cache replay | Same ID cache; no wrong same-name song |
| Local sidecar / embedded lyrics | Local content precedes provider/cache |
| Invalid explicit ID / mismatched persisted ID | InvalidInput / Conflict |
| Provider failure while identity remains current | Preserve typed error; do not cache |
| Track replaced, or a bound NCM account replaced, during success or failure | Conflict; no stale publication |
| Account changes during local/cache/public-provider work | Keep independent lyrics and artwork |
| Caller cancels held provider request | Cancel the actual request future, terminal Cancelled |
| Optional cache write queued or rejected | Publish resolved display lyrics first, log write or admission failure |
| Late account event after native shutdown | No new generation/request; workers join |

### 5. Good / Base / Bad Cases

Good: song 42 changes signed URLs and then replays a local audio-cache file; all
three select the same ID lyrics. Base: an ordinary local file retains sidecar or
metadata-match fallback. Bad: two songs sharing title/artist share exact-ID lyrics,
or cancellation only drops a oneshot receiver while provider work keeps running.

### 6. Tests Required

`application::assets::lyrics` tests execute the production orchestration with a
local async provider seam. Assert exact identity, URL/cache-file replay, same-name
isolation, precedence, empty/error behavior, held request cancellation, stale
success/error rejection and optional-cache admission saturation. Cache tests cover
corrupt/empty/oversized input and atomic replacement. Provider tests prove the
actual held future is dropped, and native read tests cover dependency-scoped account invalidation
and shutdown-generation ordering. No upstream account traffic is a test fixture.

### 7. Wrong versus Correct

Wrong: `if is_http(path) { return empty; }`, or request lyrics independently in
each player view using display title. Correct: source classification selects a
single service-owned typed lookup; both views consume the guarded projection.

## Local lyric repository index (2026-11-21)

### 1. Scope / Trigger

Applies to repository configuration, local lyric matching and TTML parsing shared
by native consumers. Rich background/ruby/duet rendering is separate.

### 2. Signatures

```rust
AssetService::current_lyrics(CurrentLyricsRequest, LyricsRequestControl) -> Result<Ticket<CurrentLyrics>, AppError>
AssetService::refresh_local_lyrics() -> Result<(), AppError>
```

The request carries `song_id`, `lyric_dirs` and `options`. The result carries
`lyrics`, `format` and `source`. Native settings use the same lookup API.

### 3. Contracts

`AssetService::refresh_local_lyrics()` invalidates the application-owned index in
constant time. `CurrentLyricsRequest.lyric_dirs` is the shared service input;
empty directories disable overrides. `LocalLyricLibrary` owns one committed
`Arc` snapshot plus desired roots and an epoch. A single cancellable refresh task
runs through `db_jobs`; readers use the committed snapshot without taking the
scan lock, and shutdown is drained by the existing `Jobs` owner. During the
first scan for an epoch, the request may publish available sidecar or embedded
lyrics. Repository matches and the final source choice use the current epoch.
A newer epoch cancels the old scan and wakes obsolete waiters with `Conflict`.
Warm lookups use the committed snapshot and validate directories at most once per
second. Root canonicalization runs on the blocking refresh worker. Reuse the
prepared result when validation keeps the same index.

Limits: 16 roots, 1024 directories, 65,536 directory entries, 8 MiB conservative
retained path/key allocation budget, 2 MiB per file, and 128 MiB decoded content
per scan. No lyric bodies are retained. Rejected configurations retain a small
failure record until Refresh/configuration changes; native InvalidInput failures
wait for user action rather than retrying on the worker timer.

KRC containers and their decompressed UTF-8 text are each limited to 2 MiB.
Require a complete zlib stream and convert word offsets from line-relative
milliseconds to absolute seconds. All LRC/YRC/QRC/KRC/LYS/ESLRC/SRT/ASS/TTML
and embedded parser paths share one
request parser budget: 2 MiB input, 20,000 output lines, 8 MiB cumulative text
copying and 100,000 words across auxiliary, candidate, translation and
romanization tracks. LRC timestamp fan-out is checked with bounded multiplication
before copying. Cache deserialization and bounded sidecar/index reads apply the
same input/output limits. Budget errors propagate through the service and the
embedded helper's `Result<Option<_>, String>`; normalized Vec output is restored
only after the bounded parse succeeds.
Online format selection may continue after malformed TTML. TTML allocation and
depth limit errors terminate online format selection.

Exact NCM filename suffix or TTML metadata ID wins. Conflicting IDs reject the
candidate; known provider tracks never fall through to title matching. Local
unknown-ID tracks match a whitespace/case-normalized title and the complete
normalized artist set (separators `/ ; , 、 &`). Missing artist information cannot
establish a local match. TTML precedes LRC across roots; root order then applies.
Multiple candidates of equal format/root priority are an ambiguous miss.

Sidecar discovery performs at most one directory enumeration after ordered direct
candidates. Match the filename stem before looking up the format or building
the full candidate path. Embedded preparation distinguishes `Unknown` from
`Prepared(None)`/`Prepared(Some(_))`; runtime nonempty lyrics are reusable, while
empty or absent runtime lyrics remain `Unknown`. A request reuses the tag-only
preparation result if an index completion causes a second lookup; it does not
probe tags again. Tag preparation uses bounded Lofty metadata reads without
properties or cover art, and cancellation is checked around sidecar, tag and
final-publication stages.

At startup, decoder title/artist may be absent while the local catalog already
contains them. For local unknown-ID repository matching, fill missing or blank
decoder fields from `AppDatabase::media_metadata_for_path`, the same persisted
metadata used by playback projection. Keep this lookup on the existing blocking
job; do not reopen audio or force a second UI refresh to obtain identity.

Refresh checks recorded nested directory timestamps. Lookup rereads the selected
bounded file. In-place identity edits are revalidated before publishing;
Refresh discovers changed metadata keys even if directory timestamps did not
change. There is no idle filesystem watcher/poll or per-track recursive walk.
Symbolic links are skipped. Missing/invalid/empty candidates fall through to the
existing local/cache/provider precedence without displaying raw malformed XML.

Shared quick-xml parsing bounds depth to 64 and input to 2 MiB, rejects doctype
and malformed documents, and stores `x-bg` vocals separately from the main words
and line-level translation and romanization. Timed main and background words
preserve source word separators and concatenate to each line's displayed text.
The lyric model carries agent indices and timed-word ruby and romanization.
`CurrentLyrics` and its cache carry `LyricFormat`, including local SRT/ASS/SSA and
Unknown. The native projection uses its label directly; provenance in `source`
does not encode the format contract. Old cache entries missing the format are
misses. Candidate ranking and normalized matching belong to
`providers::metadata_match`; provider adapters own fetching and candidate data.

### 4. Validation & Error Matrix

| Input / event | Required result |
| --- | --- |
| Empty roots | Existing local/cache/provider precedence |
| Conflicting ID, wrong artist or ambiguous equal-priority candidates | Reject that match |
| Malformed XML or empty candidate | Skip; never display raw XML |
| Scan/index limit exceeded | InvalidInput; retain compact failure until explicit refresh/config change |
| Cancellation, shutdown or obsolete request | No stale publication |
| Saved roots with absent decoder tags | Match catalog title/artist on first request |
| Directory edit or refresh | Invalidate lyrics; preserve artwork generation/Arc |

### 5. Good / Base / Bad Cases

Good: a paused local track switches to repository TTML immediately and keeps its
cover. Base: disabled repositories leave the sidecar unchanged. Bad: a known ID
miss selects an unrelated same-title track, or nested background translation
replaces the main translation.

### 6. Tests Required

Required regressions: filename/metadata IDs, title+artist/ambiguity, directory
order and nested changes, selected-file replacement, explicit refresh, oversized
files/index rejection, catalog matching before decoder tags arrive,
cancellation before/during scan and while waiting, legacy
TTML plus nested background isolation, parser input/line/word/text budgets,
Unknown versus Prepared embedded results, single-enumeration sidecar discovery,
same-ticket baseline-before-upgrade publication, cancellation wake-up, account
change preserving an independent baseline, and native stale-result/artwork retention.
Runtime fixtures use owned silent audio, real folder selection, paused refresh,
persistence/restart, both themes and clean joined shutdown; never upstream probes.

### 7. Wrong vs Correct

Wrong: recursively scan each track, request lyrics in both views, or route
repository edits through account/tag invalidation. Correct: one bounded service
index, one guarded native snapshot and a separate lyric revision. Wrong: wait for
decoder tags or force refresh after restart. Correct: reuse persisted catalog
metadata within the first blocking lookup.

## 7. Wrong vs Correct

Wrong: call synchronous `AppRuntime::start` inside an async-executor test; its
`blocking_recv` panics inside the executor.
Correct: call `launch`, await readiness, then join via `spawn_blocking` at close.

Wrong: a native view subscribes to engine events and becomes the only owner of
natural-end/preload effects. Correct: the application bridge executes effects
even when no native subscriber is mounted.


## Scenario: negotiated output readback (2026-11-15)

### 1. Scope / Trigger

Applies to stream startup/teardown and adapters presenting current output. Desired
settings and decoder metadata are not an accepted output format.

### 2. Signatures

`PlaybackService::snapshot() -> Result<Ticket<PlaybackSnapshot>, AppError>` includes
`output: Option<OutputInfo>`. The public type contains `device_name: String`,
`sample_rate: u32`, `channels: u16`, `sample_format: String`,
`bits_per_sample: u16`, and `exclusive_mode: bool`.

### 3. Contracts

`Some` describes a confirmed opened stream, not audible hardware delivery.
CPAL requires successful construction and play request, an observed data callback,
and no terminal failure. `Stream::play` alone is insufficient: the Windows backend
enqueues Play; ALSA can prefill before play and CoreAudio can start in its builder.
The first data callback CASes per-instance Pending to Confirmed. Windows default
WASAPI errors terminate its worker and set Failed; elsewhere only explicit
DeviceNotAvailable is terminal. ALSA/CoreAudio BackendSpecific errors can recover
and retain their previous handling; do not synchronously drop/join an ALSA worker
merely because a recoverable error callback ran. Control maintenance publishes/reaps regardless of PlayerState,
including Paused and shared warm-stop. Later callbacks cannot revive Failed, and
an old parked instance cannot clear its replacement. Only the control owner
publishes complete metadata using the accepted config and actual f32 sample type.

WASAPI passes its accepted `WaveFormat` through a startup receipt; consuming that
receipt does not mean the stream ended. A separate active flag determines
finished-instance reaping. Pause/warm-stop retain a confirmed healthy endpoint;
real release, failure, exclusive exit and audio-thread shutdown clear it.
No callback acquires the output lock, allocates metadata or enumerates devices.

`wasapi_output` owns commands, worker lifetime, startup acknowledgement and seek
ordering. Its `device::DeviceSession` owns selection, format negotiation, COM
endpoint creation and reopening. `conversion::OutputConverter` consumes the
accepted plain output format and owns resampler history, leftovers, noise shaping
and reusable scratch; it does not query devices. `encoding::SampleEncoding`
defines the actual float/PCM byte encoding. Prepare conversion storage before
starting the endpoint; seek resets conversion state and reopens the same accepted
device format without changing buffer geometry. Platform compilation is controlled
once at the library module declaration; there is no non-Windows pretend player.

Container bits are not DAC effective precision or NoiseShaper settings. PCM rate
is `sample_rate * channels * bits_per_sample`, not encoded-source bitrate.
Configuration `device_id`, `exclusive_mode`, `target_samplerate` and `output_bits`
must not be relabeled as actual negotiated values.

Internal `EVENT_OUTPUT_CHANGED` is a coalesced Transport invalidation, independent
of Play/Stop event ordering. Desktop `OUTPUT` follows transport revisions, not
periodic Clock samples. Read-only dialog request owners subscribe before loading
and exist only while open and visible; no full diagnostic scan or device list is
needed for ordinary rendering.

### 4. Validation & Error Matrix

| Condition | Required result |
|---|---|
| No confirmed opened stream | `output == None`, even with configured device/rate |
| CPAL `play` fails, or succeeds before any data callback | No publication from the play request alone |
| CPAL terminal async error while playing, paused or warm-stopped | Reap that instance, clear and invalidate Transport |
| Recoverable non-Windows CPAL BackendSpecific error | Preserve existing recovery; do not retire the stream |
| Late callback or failure from an old parked stream | Never revive Failed or clear the replacement |
| Accepted fallback differs from request | Publish accepted rate/channels and shared mode |
| Pause / shared warm stop | Keep the opened stream record |
| Real release / exclusive render error or exit | Clear and invalidate Transport |
| Startup completion follows Play event | Independent Transport revision refreshes the UI |
| Same record published twice | No redundant output invalidation |

### 5. Good / Base / Bad Cases

Good: a 96kHz six-channel source falls back to 48kHz stereo and the UI says 48kHz,
two channels, shared, 32-bit float. Base: no active stream shows unknown markers.
Bad: show requested exclusive mode after fallback, or label NoiseShaper's value
as endpoint precision.

### 6. Tests Required

Run production CPAL activation/reconciliation with a `StreamTrait` test double:
failed start, pending request, first callback, failure before/after confirmation,
paused and warm-stopped failure, and an obsolete parked instance. Verify complete
publication, repeat-value silence, warm retention and clear. Real-device integration
compares readback with independent callback rate/channel/mode diagnostics and
checks paused retention; it does not pretend to physically unplug a device. Test WASAPI 32-bit container/24-bit-valid
format and cleanup with both consumed/unconsumed startup receipts. Event tests
assert only Transport advances after late startup/clear, without fake playback
payloads. Native captures must match service fields and independent active-stream
rate/channels; silence cannot establish acoustic quality or hot-plug acceptance.

### 7. Wrong vs Correct

Wrong: `snapshot.exclusive_mode` becomes the dialog's actual output-mode label.
Correct: `snapshot.output.as_ref().map(|output| output.exclusive_mode)`; retain
unknown state until successful startup publishes an accepted record.

## Cloud upload state and capacity observations

`cloud_upload::UploadState` owns row lifecycle and action eligibility. Failure
information and retry eligibility travel together in `Failed { message,
retryable }`; other states do not retain stale failure fields. Queue admission,
account changes, protocol steps, cancellation and completion use named state
transitions. Desktop code consumes `can_cancel`, `can_retry` and `is_terminal`
while retaining ownership of labels, icons and the primary action it presents.

`cloud_upload::progress::Progress` owns byte accounting and watch notifications:
record every byte, throttle intermediate notifications to 200 ms, and publish
the final byte update without waiting for that interval. The transfer protocol
accepts this narrow progress handle and a cancellation token; it owns file
streaming, integrity checks and stall detection, not queue revision counters or
notification locks. Protocol steps report upload/finishing progress to the queue
owner, which applies the state transition.

Capture `CloudUpload::observation()` before the cloud page read and submit the
result to `observe_capacity(account, token, available)`. A successful upload
advances the token and debits the cached free bytes. Apply a matching observation
while uploads are queued, discard an older token, and clear the estimate on
`None`. `enqueue(account, paths)` and `Action::Retry(id)` share this estimate.
Prune unowned estimates when removing queue rows. Test stale readings after
successful uploads, fresh readings with queued rows, and removal of the last row.

## Recognition lifecycle

`AppServices::recognition()` returns `RecognitionService`. `begin_capture(source)`
owns bounded system/microphone capture, and `recognize(samples, control)` owns
fingerprinting and Shazam matching. These operations use `recognition_jobs`, a
separate bounded group with four permits; provider requests and playback
operations do not consume its admission capacity. Shutdown closes and drains
that group, including the actual blocking capture/fingerprint workers.

Capture remains bounded to eight seconds of 16 kHz mono PCM; recognition accepts
three to eight seconds and has its own 12-second deadline starting at admission.
Cancellation and application close drop the asynchronous request and signal the
blocking fingerprint worker cooperatively. Phase and level notifications remain
owned by `CaptureControl`; desktop generation/focus rules govern presentation.

The public Shazam request does not capture or validate a NetEase account. Only
the optional post-match `NcmService::map_recognized_track` operation uses the NCM
request lifecycle. Mapping uses the recognition deadline's remaining window;
failure, account change or mapping timeout preserves the recognized title,
artist, album and artwork with no mapped song ID. Dropping that mapping waiter
cancels its request. User cancellation and application shutdown still terminate
the recognition operation rather than publish a late match.

## Provider response bounds

`sumi-qq-api` owns Lite request/search construction, native comment requests,
their exact encoded signature bytes and the `code` / `request.code` /
`request.data` envelope. Lite requests use the anonymous client identity;
native comments use their own identity without a cookie or signature. Missing
or nonzero business codes are errors. Business adapters interpret the returned
data, without a signed Boolean that also changes client identity. QQ detail
`req_0`, lyric translation, unsigned Web vkey and playlist GET/JSONP remain
distinct protocols. Detail, translation and vkey require zero outer and `req_0`
codes, a zero `req_0.subcode` when present and an object in `req_0.data`.
QQ full filenames use the quality prefix, song MID, media MID (or the song MID
again if absent) and extension. Accept only matching filenames and URL basenames,
reject conflicting track IDs, failed results and preview rows, and retain the
provider HTTPS host policy.

QQ/Kugou public catalog search, details, lyrics, and unauthenticated fallback
stay on `PublicCatalogService` with anonymous requests. User-initiated
authenticated playback and download resolution for QQ Music and Kugou use a
separate pure-Rust provider-account store (`provider_accounts` /
`provider_account_state`) and `AuthorizedCatalogService`:
- Persisted QQ/Kugou credentials are DPAPI-protected via
  `app_database/credentials.rs`, keyed by `(provider, account_id)`, and tracked
  with a provider-scoped `revision` independent of NCM's `account_revision`.
- Secrets never cross service snapshots (`ProviderAccountSummary` exposes only
  redacted profile fields and `has_credentials`), queue metadata, diagnostics,
  or serialized track data.
- Login methods for MVP are QR code login plus manual Cookie/Token import:
  QQ uses pure-HTTPS `ptlogin` (`ptqrshow` -> `ptqrlogin` -> `check_sig` ->
  `login_jump` -> `authorize` -> `QQConnectLogin.LoginServer/QQLogin`) without
  MQTT; Kugou supports both Standard (`appid=1005`) and Lite/Concept
  (`appid=3116`) editions with device registration (`dfid`), QR login, and
  `v5/login_by_token` refresh.
- MVP scope covers login/refresh, authenticated stream resolution (queue
  playback, preload, expired-URL refresh, quality preference), and download URL
  resolution; personal playlists, likes, and daily recommendations remain
  future work.
- All unofficial provider endpoints retain strict host/redirect/body-size
  bounds and explicit disclaimer wording in user-facing documentation.
Shared provider metadata types live in `track_metadata`, used directly by
catalog, queue, storage and adapters without an application-layer re-export.

Read QQ Music, Kugou, Shazam and AMLL responses through the bounded
`sumi-provider-http` decoders: `decode_json<T>` for JSON, `decode_text` before
provider-specific envelopes such as Kugou's KG markers, and `decode_bytes` for
binary responses. Map `ApiError` into `AppError` at the application boundary,
preserving authentication and rate-limit classifications. All decoders reject declared
bodies above 2 MiB before allocation and stream chunked bodies under the same cap;
JSON deserialization uses the bounded buffer. Do not use
`Response::json` or `Response::bytes` for these external responses. Tests cover
oversized `Content-Length` and chunked responses without a declared length.

### Application network settings

`AppServices::network()` owns the persisted manual proxy and NetEase real-IP
setting. HTTP, HTTPS and SOCKS5 proxy modes apply to application-owned provider
requests, artwork, motion-artwork lookup, downloads, uploads, NCM API calls,
audio-cache requests and release checks. The default is direct connection; when
the proxy is off, clients explicitly disable environment proxy discovery. Proxy
credentials are not part of this setting. WebDAV browsing and decoder-owned
network traffic retain their separate transport policies.

Keep separate clients where redirect, URL-validation, timeout or blocking
policies differ. Build a replacement client set before persisting a change, then
publish it on the ordered control lane; requests already holding a client finish
with that instance while later work uses the replacement. Update the NCM API and
audio-cache clients with the same committed configuration. Do not route NCM API
calls through provider or artwork clients.

Manual proxy mode resolves the configured proxy separately from the target.
Before each initial arbitrary-artwork, download or cloud-upload URL is sent through
it, validate scheme/authority/host policy and reject DNS answers containing
non-public addresses. Provider and CDN redirects retain their purpose-specific
host policies; audio-cache URLs retain the CDN host/literal checks. Do not replace
these clients with a permissive generic transport. The proxy may perform its own
target DNS lookup, so local preflight cannot prove that the proxy used the same
answer, including for allowed redirects. A configured proxy is an explicit trusted
egress boundary; private WebDAV and decoder-owned connections do not inherit it.

The NetEase real-IP option is off by default. When enabled, one address from the
SPlayer reference prefix pool remains stable for the application session and is
sent as `X-Real-IP` on NCM requests. Do not add forwarding-chain headers; this
option does not change the source address of audio-CDN or decoder connections.

### Playback snapshot projection

Playback snapshots expose transport, identity and displayed output information.
AudioSettingsSnapshot owns detailed DSP settings. Do not duplicate unused DSP
configuration or legacy `replaygain_enabled` aliases in the playback projection;
settings consumers read the settings service directly. Runtime path constants
belong to `sumi_application::runtime`, alongside their sole runtime owner.
