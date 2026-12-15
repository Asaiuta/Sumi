# Remote Fetch Boundaries

## Application transport policies

- Fixed QQ/Kugou/Shazam endpoints share the bounded provider client: 5-second
  connect timeout, 8-second total timeout (Shazam overrides to 10), no system
  proxy, at most five public-only redirects. The resolver rejects an entire DNS
  answer if any address is non-public. Initial arbitrary URLs require explicit
  admission because literal IPs bypass reqwest DNS resolution.
- Artwork uses the same public admission/resolver with no proxy or redirects and
  a 12-second total ceiling. Its caller's shorter cancellation/body budget still applies.
- Apple motion artwork permits at most four redirects within its HTTPS Apple/CDN
  allowlist. HTML tokenization locates the serialized album metadata; HLS parsing
  selects an AVC rendition and fetches the initialization map plus every segment
  of a finite, unencrypted fMP4 playlist under one clip byte budget. Byte-range
  responses require 206, matching Content-Range coordinates and the complete
  requested body. Live, encrypted, discontinuous or changing-map playlists fail
  explicitly instead of caching an incomplete clip.
- Audio caching and durable downloads share the HTTPS CDN allowlist and at most
  five validated redirects. Cache admission upgrades HTTP CDN URLs to HTTPS,
  preserving path/query, and keeps the 12-second whole-request deadline. Durable
  downloads retain their long-transfer/stall limits. These allowlisted transfers
  retain proxy support; destination DNS filtering cannot validate proxy resolution.
- Upload purpose allowlists and no-redirect handling remain below. Configured
  WebDAV PROPFIND keeps private NAS access, no proxy, a 12-second timeout and
  same-origin credentialed redirects. Decoder access defaults to public-only; a
  configured WebDAV source carries a Core policy bound to its normalized origin
  and collection path, allowing private destinations only inside that scope.
- NCM API responses, including public-key handshakes, have a 32 MiB body cap:
  precheck available `Content-Length` and count actual chunks delivered after
  reqwest decoding. XEAPI plaintext/gzip JSON output is capped at 64 MiB;
  decompression reads at most limit + 1 before rejecting overflow. Handshake
  base64 key input and AES-decrypted key plaintext each have a 1 MiB cap.
  Exceeding an NCM cap returns `NcmApiError::ResponseTooLarge`, mapped to
  `AppError::Upstream`, without retry.
- Network regressions use explicit loopback fixture clients or a pinned first-hop
  fixture; production clients are never weakened for tests.

## 1. Scope / Trigger

Use this contract whenever application input can select a remote media URL, a
configured WebDAV source, or a WebDAV library traversal path. These inputs have
different trust models and must not share an untyped string fallback.

This document owns source classification and traversal behavior. Library
membership finalization remains owned by
[Database Guidelines](./database-guidelines.md#local-library-root-membership-and-cleanup-contract).

## 2. Signatures

```rust
pub(crate) fn validate_path(path: &str) -> Result<String, String>;

pub struct MediaSourceAccess {
    credentials: Option<HttpCredentials>,
    request_auth: Option<HttpRequestAuth>,
    http_policy: HttpAccessPolicy,
    configured_source: bool,
}

pub(crate) fn resolve_media_source(
    app_db: &AppDatabase,
    raw_path: &str,
    explicit_source_key: Option<&str>,
) -> Result<ResolvedMediaSource, AppError>;

pub(crate) fn resolve_queue_media_source(
    app_db: &AppDatabase,
    entry: &QueueEntryRecord,
) -> Result<ResolvedMediaSource, AppError>;

pub(crate) async fn resolve_queue_media_source_async(
    state: &Arc<AppState>,
    entry: &QueueEntryRecord,
) -> Result<Option<ResolvedMediaSource>, AppError>;

pub(crate) fn normalize_source_key(source_key: &str) -> Result<String, String>;
pub(crate) fn validate_browse_path(path: &str) -> Result<(), WebDavError>;

pub(in crate::application::analysis) fn scan_webdav_library(
    data: &Arc<AppState>,
    scan_task_id: u64,
    started_at: u64,
    root_id: i64,
    root_path: &str,
    source_key: &str,
    cancel_token: AnalysisCancelToken,
) -> Result<(), AppError>;
```

Production WebDAV traversal limits are depth 64, 100,000 listed entries, and
one hour elapsed time. Each PROPFIND body has an 8 MiB cap: precheck available
`Content-Length` and read at most limit + 1 bytes before rejecting overflow as
`WebDavError::Http`. A public browse admits at most 10,000 entries; exceeding
that entry limit is `WebDavError::Xml`. Scans pass the remaining global entry
budget into the parser. It validates the closing tags and single multistatus
root before returning. Malformed or incomplete XML fails the listing and
preserves existing memberships. A complete XML document that exceeds the
entry budget returns an explicitly truncated listing, so the scan is partial
and preserves unvisited memberships. XML field text is capped at 8 KiB
per field and 2 MiB total; exceeding either is `WebDavError::Xml`. Budget
failures do not retry. These bounds retain the existing 5-second connect,
12-second total timeout and same-origin credentialed redirect policy.

## 3. Contracts

| Source | Contract |
|--------|----------|
| Request-supplied HTTP(S) media URL | Validate through `validate_path` before queue persistence or playback. M3U/PLS entries use the same boundary as direct loads. |
| Public/NCM/playlist media | Construct `MediaSourceAccess::public_only()` and persist `source_identity = 'public'`; never infer WebDAV authority from a matching URL. Playlist append/replace maps every validated entry through `QueueEntryInput::path(path, QueueSourceSelection::Public)` and uses the source-aware queue APIs. |
| Playlist WebDAV URL | Reject `webdav://` and `webdavs://`; a playlist has no configured source identity with which to bind credentials. |
| Configured media server | Queue the server ID, item ID and configuration revision. Resolve the source on demand under the saved server base URL. Keep request authentication out of queue paths and reject missing or changed configurations before playback. |
| Configured WebDAV source | Require a persisted `source_key`, normalize the media URL against that source's origin and collection path, then construct one `MediaSourceAccess` binding credentials and Core's `HttpAccessPolicy::configured_source` to the saved base URL. Core permits private destinations only for the configured scheme/host/port and collection path; metadata probes, playback, scans and loudness analysis pass the same policy. |
| Source key omitted for indexed media | Infer from durable `library_root_memberships`; exactly one WebDAV owner grants configured access, no owner stays public-only, and multiple owners fail closed. |
| Persistent queue replay/preload | Consume `QueueEntryRecord.source`: `OnlinePending` requires provider resolution; `Path` carries `QueueSourceAccess::{Public, WebDav, MissingWebDav}`. Storage decodes nullable paths, identity strings and provider metadata once; WebDavInfer is resolved at insertion (one key freezes that key, no match freezes Public, multiple keys fail). Playback does not infer state from a missing path or choose credentials from process-global defaults. |
| Duplicate queue URLs | Treat `entry_id` as the cursor and preserve the typed source access; path equality alone cannot identify an entry or authorize credentials. |
| Library scan root without `source_key` | Treat as local only after local path validation. Reject HTTP(S), and reject leading `/` on Windows; on non-Windows, leading `/` remains a local absolute path. |
| WebDAV response href | Resolve with `Url`, reject userinfo/query/fragment, require normalized scheme/host/effective-port equality, and require collection-path containment before returning a media URL. |
| Credentialed redirect | Core validates every initial and redirected destination against the carried policy and resolves each target before following it. Public-only access rejects private/reserved addresses; configured WebDAV access permits private addresses only for its exact origin and collection path. A rejected hop sends no second request; redirects stop after ten hops. Core and WebDAV PROPFIND explicitly disable ambient proxies. Any future explicit proxy must define a separate proxy-side destination policy before credentials are sent. |
| WebDAV traversal identity | Normalize absolute href paths, query/fragment suffixes, percent encoding, separators, dot segments, trailing slashes, and ASCII case for cycle detection. |
| Traversal bound or ASCII-case collision | Finish as partial, preserve unseen memberships, expose `scan_status = "partial"` and `partial_reason`, and keep the outer task terminal status as `success`. |
| Cancellation, browse failure, or indexing write failure | Finish as an error and retain the last committed membership set. |

DNS resolution and redirect-hop validation run in the HTTP client that actually
opens the media. The app must not add a blocking DNS preflight in the request
handling layer and claim rebinding protection. The application vendors
`audio-engine-core` 2.2.0 from upstream revision `c5a5e86021d64cbecfc17eac0bdb11fd97cc7c91`
with the R0 `HttpAccessPolicy` change. Legacy decoder APIs remain public-only;
configured-source APIs accept an explicit opaque policy that binds scheme, host,
effective port and path subtree through DNS, redirects, Range requests and
full-download fallback. `MediaSourceAccess` creates that policy from a
persisted WebDAV source or media server configuration. WebDAV scans and
loudness analysis use the same policy as playback. Core explicitly disables ambient proxies. A future typed
proxy API must define how proxy-side target resolution and credentials are
authorized. `validate_path` owns admission of
request-supplied URLs.

## 4. Validation & Error Matrix

| Input / condition | Required behavior |
|-------------------|-------------------|
| `http://127.0.0.1/...` playlist entry | Reject before the entry reaches the queue. |
| Public HTTP(S) playlist entry | Accept after the shared request URL policy succeeds. |
| Validated playlist URL already has a WebDAV library membership | Persist `source_key = NULL` and `source_identity = 'public'`; playlist input cannot grant configured-source authority. |
| Public/NCM URL while WebDAV is configured | Resolve public-only access with no Basic Auth. |
| Explicit WebDAV `source_key` does not own the URL | Reject before decoder open. |
| Media belongs to multiple WebDAV sources and has no explicit key | Reject as ambiguous; do not choose the default source. |
| Queue row has `source_identity = 'webdav'` but its source was deleted | Decode the missing binding as `QueueSourceAccess::MissingWebDav` and fail closed on use; do not reinterpret it as public or another configured source. |
| Cross-origin, userinfo, query, fragment, encoded parent/slash, or collection-escape href | Skip/reject before indexing or decoder open. |
| Same-origin WebDAV redirect | PROPFIND preserves Basic Auth within the configured origin. Decoder redirects also pass Core's destination checks. |
| Redirect target rejected by address/origin policy | Send no second authenticated request. |
| HTTP(S) library scan root without `source_key` | `AppError::InvalidInput`; do not reinterpret it as WebDAV. |
| Existing configured WebDAV source on a private host | Accept its source-relative path for browse/scan admission. Private-host PROPFIND remains available. Decoder metadata probes, playback, library scans and loudness analysis may use private addresses only when the exact configured origin and collection path match. |
| Missing, empty, or malformed WebDAV `source_key` | `AppError::InvalidInput` before creating a root or spawning work. |
| Absolute URL or traversal in a WebDAV browse path | Reject as an invalid source-relative path. |
| Encoded, case, slash, or trailing-slash directory alias | Visit at most once by normalized key. |
| Two distinct paths differ only by ASCII case | Skip the collision, mark the scan partial, and perform no stale cleanup. |
| Depth, entry, or duration limit reached | Stop or skip the bounded branch, commit seen members in partial mode, and preserve unseen members. |

## 5. Good/Base/Bad Cases

- Good: a configured NAS source named `archive` scans `/music`, and a depth
  limit retains previously indexed tracks below the unvisited branch.
- Good: two queue rows may share one URL while retaining distinct `entry_id`
  and `QueueSourceAccess` values; restart, navigation, status updates, and preload use
  the selected row's source only.
- Base: a local Unix `/music` root still passes through local canonicalization;
  a Windows `/music` request without source identity is rejected.
- Base: `WebDavInfer` resolves once when the queue row is inserted; later library
  membership changes cannot grant that row credentials. Ambiguous membership
  rejects insertion.
- Bad: accept an arbitrary absolute URL, inherit process-global WebDAV
  credentials, or run complete stale-member cleanup after a bounded walk.
- Bad: resolve a hostname in the handler, then let a separate decoder client
  resolve and follow redirects independently while claiming the fetch is safe.

## 6. Tests Required

- Path-policy tests reject loopback, credentials, traversal, and ambiguous
  numeric hosts while accepting a public HTTPS URL.
- Playlist tests prove HTTP(S) entries call the shared validator, source-less
  WebDAV schemes are rejected, and append/replace persist public identity even
  when the URL already has a WebDAV library membership.
- Root-classification tests cover configured WebDAV, missing source identity,
  absolute URL rejection, Windows leading slash, and non-Windows local paths.
- Traversal tests cover percent-encoded/case/trailing-slash aliases, a synthetic
  ancestor cycle, depth, entry, duration, and ASCII-case collision behavior.
- Database tests assert partial finalization retains unseen memberships, clears
  the temporary seen set, reports zero cleanup, and marks the root partial.
- Resolver tests cover public-only URLs, explicit source containment, unique and
  ambiguous memberships, NCM exclusion, and duplicate URL/source pairs.
- Queue tests cover nullable public source keys, restart persistence,
  exact entry-id navigation/status updates, and failed preload ownership.
- WebDAV tests reject cross-origin/userinfo/query/fragment/encoded traversal
  hrefs and prove same-origin auth redirect behavior.
- Core HTTP-policy tests prove same-origin Basic Auth survives two hops,
  configured private-source playback respects the collection path, legacy opens
  remain public-only, and rejected redirects produce no second request.
- Run `cargo fmt --check`, the focused path/playlist/WebDAV/library-scan tests,
  and `cargo test --locked`.

## 7. Wrong vs Correct

### Wrong

```rust
let is_remote = path.starts_with("http") || path.starts_with('/');
let credentials = global_webdav_config.http_credentials();
player.load_with_credentials(path, credentials.as_ref())?;

let entries = playlist_paths.into_iter()
    .map(|path| QueueEntryInput::path(path, QueueSourceSelection::WebDavInfer))
    .collect::<Vec<_>>();
app_db.replace_queue_entries_with_sources("active", &entries)?;
```

### Correct

```rust
let resolved = resolve_media_source(&app_db, path, source_key)?;
player.load_with_source_access(&resolved.path, &resolved.access)?;

let entries = playlist_paths
    .into_iter()
    .map(|path| QueueEntryInput::path(path, QueueSourceSelection::Public))
    .collect::<Vec<_>>();
app_db.replace_queue_entries_with_sources("active", &entries)?;
```

The resolver makes credential-bearing access impossible without configured
source authority and keeps credentials inseparable from destination policy.

## Scenario: Native NCM Cloud Upload

### 1. Scope / Trigger

Use this contract when the native cloud-upload queue sends file metadata or
audio bytes to NetEase services. The file-body destination comes from the LBS
response and is therefore validated independently from the signed API client.

### 2. Signatures

- `CloudUpload::enqueue(account, paths)` accepts 1–200 selected files and uses
  the account's observed free-capacity estimate.
- `transfer_client::validate_upload_lbs(&Url)` and
  `transfer_client::validate_upload_body(&Url)` enforce purpose-specific hosts.
- `transfer_client::builder()` supplies the shared DNS resolver and connection
  timeout for application-owned transfers.

### 3. Contracts

- Signed NCM API calls use the captured account cookie. LBS and NOS requests use
  the separate transfer client and do not carry that cookie.
- LBS requires HTTPS on the exact host `wanproxy.127.net`. The NOS base URL
  requires HTTPS, default port, and a DNS name ending on the `.127.net` label
  boundary. Validate the base URL before adding the NOS path and query.
- LBS and NOS clients do not follow redirects. A 3xx response is an error.
- The shared client honors the system proxy. Its resolver checks the actual
  destination only for direct connections; when a proxy resolves the target,
  the hostname allow-list still applies but the local private-address check
  cannot see the proxy's DNS result.
- The in-memory queue is serial and limited to 200 rows. Hashing and upload
  stream the file rather than buffering it whole.
- Account changes fail queued rows. An active row retains its captured account
  session. Cancellation stops the client request and later protocol steps but
  cannot remove bytes already accepted by NOS.
- State transitions and progress notifications belong to the upload queue;
  protocol code owns transport, integrity and cancellation. See
  [upload state and capacity](./application-services.md#cloud-upload-state-and-capacity-observations)
  for the typed state and progress-handle boundary.

### 4. Validation & Error Matrix

| Condition | Behavior |
|-----------|----------|
| Wrong LBS hostname, non-HTTPS scheme, or non-default port | Reject before request |
| Body host outside `.127.net`, look-alike suffix, IP literal, query, or fragment | Reject before body upload |
| LBS or body response is a redirect | Fail; do not follow |
| Fixture HTTP or business code is unsuccessful | Fail the current row; continue later queue rows |
| Account changes before a queued row starts | Mark that row failed |
| User cancels during body transfer | Stop sending and skip info/publish steps; remote cleanup is unknown |

### 5. Good / Base / Bad Cases

- Good: `https://wanproxy.127.net/lbs` returns a clean base URL such as
  `https://nosup-hz1.127.net/`, which is validated before the NOS query is added.
- Base: a proxy is configured; the HTTPS host policy remains effective while
  local DNS address checks do not validate the proxy's resolution.
- Bad: forward an account cookie to NOS, accept `evil127.net`, or follow a
  redirect carrying the upload token and file body.

### 6. Tests Required

- Host tests cover case and trailing-dot normalization, label-boundary suffixes,
  look-alikes, IP literals, HTTP, non-default ports, and unsupported URL parts.
- Loopback fixtures assert the full upload sequence, instant import, business
  rejection, streamed bytes, and cancellation before later protocol steps.
- Queue tests assert the 200-row limit, serial claim, account-change behavior,
  cancellation, retry, and per-row failure isolation.

### 7. Wrong vs Correct

#### Wrong

```rust
let upload_url = Url::parse(&lbs_response)?;
client.post(upload_url).body(file_bytes).send().await?;
```

#### Correct

```rust
transfer_client::validate_upload_body(&base)?;
let upload_url = upload_url(&base, object_key)?;
send_file(&client, &cancel, &progress, &upload_url, &prepared, token).await?;
```

`http_policy` owns the application's public-address predicate, literal URL
admission, DNS resolver and async/blocking builders. Source admission shares that
predicate. The pinned decoder owns its separate transport; these application
helpers do not alter its configured-WebDAV restrictions.
