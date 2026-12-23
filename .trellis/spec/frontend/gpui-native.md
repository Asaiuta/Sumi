# GPUI native desktop contracts

Applies to `apps/desktop-gpui`: runtime, native lifecycle, state ownership and
presentation. The root workspace pins Rust 1.100.1, official GPUI 0.3.0 and
GPUI Kit/Component 1.0.0. The workspace patches `gpui`, `gpui_platform_windows`,
`gpui_renderer_d3d11` and `gpui-base` from local vendored sources. Owner decisions
retained: Tauri/SolidJS retirement and installed
SPlayer-Next 1.2.0 visual authority (2026-11-09). Existing Rust services remain
the functional authority. A local 1.2.1 checkout is not a verified source match.
Follow the [no-compatibility policy](../backend/quality-guidelines.md). Persisted
preferences require current fields, including sidebar and onboarding state;
do not add field or struct Serde fallbacks for older documents. The existing
`JsonStore` error handling owns unreadable preference documents. Pending feature/visual
gates remain in `apps/desktop-gpui/reference/coverage.json`.

Read the owning contracts for [services](../backend/application-services.md),
[audio settings](../backend/audio-settings-control-plane.md),
[localization](localization.md), [colors](shared-colors.md),
[list selection](list-selection.md), [spectrum](native-spectrum.md) and
[measurement](native-performance.md). General refactoring/proportionate validation
rules live in [quality guidelines](../backend/quality-guidelines.md). Historical
findings belong in the [structural audit](../../research/11-24-gpui-structural-audit.md).

## Runtime and published state

- One Runtime owns embedded AppRuntime, readiness and joined shutdown. Startup and
  synchronous service waits run off the GPUI thread. SUMI_DATA_DIR overrides the
  platform profile path. Windows defaults to `%LOCALAPPDATA%/Sumi`; Linux uses an
  absolute `$XDG_DATA_HOME/Sumi`, falling back to `$HOME/.local/share/Sumi`.
- First-run onboarding gates fresh profiles whose preferences default to incomplete.
  Only a persisted completion marker skips the guide; database presence and
  missing fields do not imply completion. The six-step guide reuses
  global `Preferences` and the library `RootManager`; only its final step persists
  completion, so quitting early repeats it. The terms step renders the complete
  locale-matched agreement from `docs/user-agreement.md` or `docs/en/user-agreement.md`
  inline in its scrollable panel; the AGPL license remains a separate link. Step
  changes use a brief fade/vertical entrance and the current progress segment is
  highlighted; both respect reduced motion. Language, color mode and theme source
  use the shared preference store. Defer the startup-update prompt until completion.
- The Windows x64 update worker serializes checks and downloads. The dialog
  owns the receipt and cancels a download on close. A release must provide the
  expected installer name and SHA-256 digest. Only an explicit update action
  followed by size and digest verification can queue installation. The desktop
  launches the installer after runtime shutdown and single-instance release.
  Silent installations with `/RELAUNCH=1` reopen Sumi after installation.
- Client sends typed AppServices commands; no second UI mutation queue. One bounded
  FIFO async task handles terminal playback tickets; preload-waiting Queue.next
  has an independent async waiter so it cannot stall transport. Events, reads,
  online resolution and likes reuse the application executor rather than owning
  OS threads for ticket waits. Thumbnail retrieval also uses this async lane;
  bounded image decoding runs in the runtime blocking pool. Catalog/queue/metadata reads retain independent
  one-running/coalesced-pending lanes. CPU-heavy collection/lyric preparation uses
  the runtime blocking pool. Workers owns cancellation and joined task completion;
  stopped tasks reject late publication. Explicit Refresh forces a read.
- Client::state owns one immutable root projection for playback/catalog/lyrics/
  artwork. The read service alone writes whole playback snapshots. Transport,
  clock and settings revisions invalidate playback reads; terminal command
  replies and typed event notifications do not request a second snapshot.
  No per-field merges, event mutations,
  per-domain mutex mirrors or local seek target in the playback projection.
  Player-owned `SeekState` shares the display-only pending target across the
  bar and full-player sliders. A matching successful request, an updated
  `seek_revision`, and a same-track position within 0.1 seconds of the target
  settle it. A matching failure or a track change clears it.
  Unchanged snapshots do not notify.
- Retain large data/artwork through Arc. Clear old lyrics/artwork on identity
  change, and hold identity/generation guards through publication, never I/O.
  Lyric and artwork lanes are independent and joined. Artwork loads share one
  bounded/coalesced executor task and submit image decoding to its blocking pool.
  Metadata failures retry
  after 5 seconds; lyric-only refresh cannot restart artwork work. Lyric exclusion
  reprojects the retained lyrics in the same read lane when rule settings change.
  The source data and the service cache remain intact.
- Updates uses capacity-one subscriber slots. Subscribe before initial reads,
  retain tasks and check revisions. Slow/disposed subscribers cannot block
  publication. Cancellation wakes idle subscriptions. The revision watch retains
  the latest invalidations even when the typed event stream lags. No per-view or
  playback recovery polling.
- Playback, CATALOG and QUEUE invalidation are independent. Cursor changes publish
  QUEUE without clearing lyrics/artwork; current_queue_entry_id participates in
  highlighting/reply stamps. Revisions own full reads, not a second
  command-completion request. Playback ticks must not clone/scan queue rows.
  QueueView keeps only rows and current occurrence ID during display and exit.
  Release rows, scroll state and row geometry when Presence becomes absent.
  Hidden artist and album grids release indices and invalidate pending work.
  A running sort may finish but cannot publish an obsolete generation.
  Back and Forward share a limit of 256 previous destinations.
- Failed reads retain accepted data. The initial catalog loading state ends after
  a successful read (including an unchanged snapshot) or a failed read. Later
  refreshes retain the accepted presentation.
- Shutdown stops admission, closes runtime, wakes/joins workers and retains bounded
  provider/artwork timeouts. Subscriber registry poison recovery is restricted
  to independent sender/mask entries, not partly mutated playback/runtime state.
- Typed LibraryCatalogRecord/LibraryTrackSummaryRecord/QueueEntryRecord keep signed
  64-bit IDs through GPUI keys. Storage already decoded queue authority/provider
  metadata; UI must not parse JSON or infer pending from an empty source string.
- RepeatMode/ShuffleMode remain service enums (off/all/one and off/on); heartbeat
  is independent. Relative controls let ordered services choose targets from current
  state. seek_revision identifies accepted seeks; long paint gaps are not seeks.
- Download settings/job revisions refresh independent projections. Active pages
  read pages on activation/change; cells subscribe to job progress. Download/upload
  notifications throttle to 200 ms with immediate final bytes. QR status retains
  its separate one-second provider poll.

## Platform boundaries

OS-specific paths, native integrations and rendering belong behind a focused platform adapter or backend. Shared feature code calls a common interface. Do not spread one-off `cfg` checks and fallback behavior across feature call sites as a substitute for a platform implementation; unsupported capabilities remain explicit until their backend is implemented. The effective WASAPI exclusive request is normalized to false at audio configuration ingress on non-Windows; hiding its UI control alone is not enough.

## Requests, pages and route lifetime

LatestRequest retains one running request and one replaceable pending intent.
Invalidation rejects stale publication, without claiming synchronous HTTP/CPU work
was cancelled or accepted mutations undone. Retain accepted receipts to completion
unless their service explicitly owns that independent lifetime.

Shell creates Library/infrastructure first; other routes/Search are lazy, retained
and subscribed once. Ensure destination existence before activation. Inspect must
not create pages. Route exit lasts 100 ms, commits the latest pending route, then
enters for 150 ms; reduced motion commits immediately. History is the shared route
authority; displayed_route is the rendered route. The page transition setting
selects None, Fade, Slide or Zoom. Slide translates the route content by 6 logical
pixels with the reference's entry and exit easing. Zoom paints the route at 0.97
scale on entry and 1.02 on exit while fading, without changing its layout size.
Route shared-cover motion interpolates a current-frame source and destination
anchor for 260 ms. It waits for a fresh visible destination anchor before starting
that interval, then falls back to the ordinary route presentation if the target
does not appear within one second. The setting defaults off and effective reduced
motion bypasses shared-cover and route motion. Exhaustive Route::page and
sidebar_selection derive lifecycle/selection, including local/online playlist IDs.

The title-bar Reload action rebuilds the shell, restores the current route and
requests fresh library and playback snapshots. The rebuilt shell starts with an
empty Back and Forward history. GPUI's developer inspector has no product menu
entry or opt-in release feature.

The shared-cover presentation is wired for local artist/album lists and details,
Home/Favorites/Search collection cards and online details, online artist album
lists and albums, and the playback bar with Classic/Apple full-player covers.
Full-player expand and collapse use one clock for the cover and page opacity,
with the full-player cover anchored at its settled bounds. The slide is used when
the action starts without an eligible cover pair, including FullCover and FullLyric.
Player presence owns shell coverage and resource release at the endpoint.
Within the full player, layout changes share one 500 ms motion driven by the
current cover and lyric geometry. The cover interpolates its bounds, radius and
mask, or fades when one side is Fullscreen Lyrics. Each artwork image layer
clips to the sampled radius while the layout moves. This motion runs when
shared element transitions are enabled and effective reduced motion is off.
Track paired visual and input acceptance in `apps/desktop-gpui/reference/coverage.json`.

Route views own their loading, empty and error states. Initial results that are
still loading use the shared `surface::loading` spinner. Collection detail,
Daily, Liked, Cloud and History apply a 150 ms fade to the incoming content
state. The current state and hit targets commit immediately. A content fade
never retains a previous account's rows. Reduced motion keeps the spinner
static and settles content and artwork opacity immediately.

Hidden pages skip cover/download notifications; Collections/Queue read current
snapshots on activation, including Library's embedded Collections. Account changes
still invalidate hidden account work; Home uses AccountView revision. Home/Statistics
release library Arcs on deactivation; Library releases catalog/playlist/folder
state and invalidates reads. Same-route reentry reacquires data with search/scroll
preserved; new routes reset both.

Search suggestions/results have independent lanes. Hot words use one cached
one-shot read. Dialog close invalidates suggestions/hot words independently of
results. Confirm/deferred PressEnter use one open-state-guarded activation method.
Use Styled::h for a single-line input; Input::h configures multiline height.

`Route::Collection(CollectionRoute)` is the sole online collection navigation
variant. Shell transitions, sidebar selection, cover keys and view configuration
consume that route; provider-specific account and paging semantics remain in the
collection adapter. NCM and public catalog constructors normalize to this route.

CatalogTrack/CatalogCollection flow directly through search/detail/actions with
provider-qualified relation IDs. Detail owns a Pager per section (unloaded,
complete, next PageRequest), with next_request/accept_page owning transitions.
NCM batches advance requested IDs even when responses omit rows; provider offsets
count raw rows, not deduplicated results; catalog continuations retain query identity.
Accept only after the existing request generation guard.

Hidden cloud/online pages finish one in-flight page, then stop. Entry and accepted
completion share resume behavior while active/error-free; load_more checks loading,
more/account/mutation gates. Reentry continues saved cursors even with an offscreen
footer; failure requires explicit retry. Online/Search also observe likes revision,
so delayed likes repaint without hover or cover changes.

Online preparation resolves away from transport: one running request, one pending
intent, capacity-one wake. TrackId stays provider-qualified. Recheck generation
before dispatch/load; failure/cancellation before commit preserves the queue.
Single-song play retains queue behavior and retries fresh resolution once using
failed_source, then surfaces failure. Shutdown rejects late replies. Prepared
replace/append retain occurrence order/start index. Cancellation is not rollback
of an accepted commit. Play-all needs the full normalized/deduplicated detail IDs,
resolved in <=200-ID batches and reordered to requested IDs, not the initial page.

History keeps distinct latest start events, with online identity surviving URL
changes; this is not cumulative listened time. Reads/clear share a serial lane:
refresh cannot replace clear, stale reads cannot publish after it, failures retain
rows. History revisions reload rows. Listening revisions refresh finalized
statistics. Periodic checkpoints persist recovery state silently. Committed tag
index updates publish both revisions, because those queries join media metadata.
The homepage also reads the weekly local favorites count after a committed local
likes change.
Observe a scan's terminal status before final catalog fetch; retire intent only
after that fetch succeeds. Task success/error/canceled differs from root completed.

## Filtering, lists and collection ownership

- TrackFilter owns InputState/query/bounded worker; pages supply source/sort/scope
  and share its input. QueryChanged resets scroll. Silent set_value requires
  configure; user clear uses replace_all for Change/Undo.
- Normalize source text off-thread on data change, not InputEvent. Share immutable
  pages; source/query replacement clears stale indices. Hold pending-intent guard
  through publication and recompute against newer intent before commit.
- Library composes routes/headings/children. Tracks owns filtering/selection/rows/
  drag/batch; FolderBrowser owns identity/tree/focus/scroll. library_catalog owns
  shared search fields/separators; route/folder scope runs in the cancellable
  worker. Value scope plus library Arc revision prevents closure-driven cache misses.
- Playlist Source owns reads/detail/loading/error and ordered-index/duration
  projection against the same catalog. Reset invalidates publication while keeping
  a running waiter. Tracks owns dialogs; Library mounts them for album-only routes too.
- Recent normalizes on its read worker, preserves all-words matching and <=1000
  rows. Local playlists share search pages with ordered indices. Inactive local
  routes release filter sources. Online visible indices retain their Arc. Liked
  shares entries, fetching missing IDs and reusing reordered rows; clones occur
  at command boundaries, not when scheduling refresh.
- Reconcile selection through borrowed selected-ID membership checks; recount
  on accepted projection changes, skipping empty selection. Render reads cached
  counts. Bulk ID allocation belongs to the action. Current-row/quality lookup
  uses existing indices on identity/Arc change; cache duration at data acceptance.
- PagedList uses explicit row sizes and a real 44 px footer; no UniformList
  padding reservation, measure_all or deferred reseeding. Canvas samples scroll/
  max-offset then defers a weak update; never retain a handle-capturing callback
  inside the handle. Reset/layout/activation/page acceptance invalidates samples;
  unchanged frames do nothing. Empty visible pages still advance/recheck the footer.
- Song tables use `track_row` for column widths, row padding and heading geometry
  in both densities. `PagedList::scroll_surface` reserves the same six-pixel
  gutter for the draggable scrollbar. Table pages compose these with their own
  data, row actions and selection.
- Sidebar owns one virtual surface including headings/navigation; its measurement
  row admits no artwork. Picker's fixed create row measures uniform_list. Covers
  are requested only from realized rows when enabled. Pickers are lazy and
  retain accepted mutations after close.
- Statistics owns bounded history/summary lanes. Derive summary on accepted
  library Arc changes, never render; normalize codec spellings once. Full totals
  precede top-four slicing; history aggregates precede limiting. Codec is probed
  data, not extension. Home samples <=50 indices without shuffling the full catalog.

## Page-level empty and failure surfaces

surface::state owns centered layout, 48 px icon, 14/20 px text, 12 px icon gap,
8 px body gap, 560 px body width and theme muted/ERROR colors. Pages own state,
icon/copy/hints/actions and account/filter/retry policy. Distinguish loading,
signed-out, disabled, empty and no-match (songs use no_matching_songs). First-load
errors without rows use the surface once; retained rows keep local/paged feedback.
Offline fixtures verify settled states without provider traffic.

## Caching, artwork and rendering

Shell and Desktop stay uncached. Header, settings, sidebar and routes have
separate cache boundaries. Cached paint replays native control hitboxes. An
independently cached leaf can reuse paint during an ancestor rebuild when its
entity and inherited paint properties still match. Detail covers use the decoded
image identity for this boundary and record shared-transition geometry in the
surrounding route. Collection headings and lists retain their own input checks.
Preference invalidation follows consumers. The window header observes only its
locale, motion, and sidebar-layout dependencies, not sidebar-content changes. Route motion and shell layout use
separate revisions: route-transition edits do not wake sidebar/header observers
or unconditionally invalidate retained routes. Track-layout changes (`compact_tracks`) notify only the displayed route when it
actually renders track rows; retained routes read the latest preference on activation.
Shared-cover cancellation redraws only the displayed route after restoring its anchors.
Sidebar-content preferences notify the sidebar owner directly; the Shell does not
subscribe to the same revision just to forward a duplicate parent notification.
Sidebar layout still has its dedicated header dependency.
Seek-tooltip presentation preferences notify only the active bar slider; the
snap-to-lyric preference is consulted on release and does not invalidate paint.
Player leaves observe separate spectrum, lyric-panel and timed-text preference
revisions. Spectrum-only edits wake only the spectrum; bar-text edits wake only timed text
and do not notify Player. They do not reset lyric-panel scheduling. Background/beat
preferences still wake Player and the spectrum sampling owner; lyric-style edits
do not wake the spectrum. Background/beat preferences still wake
the spectrum sampling owner, and lyric offsets, fonts and reduced motion retain
all affected consumers. Player chrome retains its own preference subscription.
Locale/theme full refreshes retain their explicit window-refresh path. The
player is independently cached at its slot height, owned by Player, so an unrelated
Desktop rebuild reuses its paint while a Player notification refreshes it. The
expanded player's transport, seek rail, and settled artwork and metadata reuse
paint across lyric frames. The player image pipeline supplies sampled blends
for the foreground cover, masked cover and background. The full-player view
composes these layers at the current bounds. Transport owns its playback
invalidation and the rail
uses its pixel deadlines and input events. Visual and rail styles sampled during
the parent draw rebuild in that draw when their inputs change. Closed
Settings does not notify on global preference changes; opening it reads the latest
preferences.
Downloads reuse route paint during playback ticks and track switches. History,
liked songs, cloud and online detail use the filtered rows to decide whether
TRACK changes the playback highlight. History also uses that match for its
locate-current action. Song search checks the previous and current identities
against its existing result index to detect the same highlight change.
Daily recommendations use a cached route and an independent heading. Playback
updates the list when its current-row projection changes. The heading observes
account/date data, loading and its own Play All action.
Queue paint has its own cache boundary. Queue rows and cursor changes refresh
that view. Configure player children in state, preference, theme and bounds callbacks.
Draw-detected visibility changes defer notification.
Verify paused keyboard changes with idle pointer and real rows/scrollbars after reuse.

Player retains root state for shell/artwork/quality; transport/heading/volume/timed
leaves observe their own data. No playback fanout through sync_controls; lyrics
need not redraw shell. Sidebar/header share one TransitionState. Header is 64 px,
full-player drag strip 56 px. After opaque full-player entry, omit covered content
but preserve layout (bar 80 px); restore on exit. Timed lyrics still demand native
frames; a fall to the 33 ms transport timer is not a karaoke optimization.

The bottom player bar has a keyed Presence lifecycle separate from full-player
content. Track availability controls its 80 px layout slot; the bar translates
80 px vertically over 300 ms with `cubic-bezier(0,0,0.2,1)` entry and
`cubic-bezier(0.4,0,1,1)` exit, staying mounted until exit completes. Shared
Presence owns mounting and delegates timing/reversal to the common transition
sampler. Reverse from the current value sampled with the outgoing policy;
initial absence does not mount or request frames, and reduced motion resolves
immediately. Callers do not retain duplicate transition or playback state.
See [player presence evidence](../../research/11-12-splayer-next-parity-closure/research/player-presence-20261204/README.md)
for installed-reference curves; desktop lyric entry is owned by its line Stage.

In both bottom bar layouts, track text fits the width left by artwork and
controls. The title stays on one line and scrolls after a delay only when its
shaped width exceeds the title slot. The visible bar owns this animation.
Reduced motion uses a static ellipsis. The artist and lyric subtitle use
single-line ellipsis in the same bounded text column.

Playback-bar lyrics use the SPlayer-Next 1.2.0 line transition. The old line
fades and moves up 4 px over 150 ms, then the latest line enters from 4 px below
over 250 ms. Word highlights update within the current line. Reduced motion
applies the latest subtitle immediately. Only the main playback bar shows the
seek tooltip and its optional lyric text. Both seek surfaces support lyric snapping.

The bottom bar title owns its 100 ms exit and 200 ms entry. Its actions use
the current track identity throughout. Play/pause and song favorite icons use
the button's keyed 300 ms scale and opacity swap, with an immediate update to
the accessible action label. Reduced motion commits the new title and glyphs
immediately.

Full-player auto-immersive mode defaults on and has one pointer observation at the full-player
surface. Classify moves in capture using the laid-out surface and control regions,
independent of hit-test occlusion. Control regions suspend the idle timer, ordinary
movement starts its three-second interval, and a window exit hides the chrome.
Buttons and native drag regions retain their own hit-test behavior.

Remote art uses AppServices assets: credential-free public HTTP(S), no redirects,
12-second timeout, 16 MiB body cap. Embedded download covers retain NCM CDN policy
and 5 MiB cap. Common decoder rejects edge >8192, pixels >16*1024*1024 or bytes
>64 MiB before full raster allocation; this does not bound total process/temporary
memory. The shared decoder admits at most three raster jobs with 128 MiB
combined source charges, using the larger of native and RGBA pixel bytes.
The charge lasts through orientation and resizing. The network lane retains six
slots. A single content-keyed standard RGBA raster (at most 4 MiB) can serve
the player, Island, taskbar lyrics and taskbar preview on background workers.
Normalize the standard oriented foreground to edge 1024 (<=4 MiB BGRA),
with thumbnails <=320. While the full player is visible, one additional cover
raster may be decoded from the same validated source at 1.5x the DPI-scaled
displayed cover edge, bounded to 2048 pixels per edge and the same 16 MP/64 MiB decoder limits.
The detail raster is retained only for the current full-player artwork and
reusable scene across reopen; artwork replacement, scene invalidation or owner
release retires it. One previous scene/detail may remain during the transition. These are
pixel-payload limits, not total CPU/GPU memory bounds. Palette borrows normalized RGBA before
BGRA conversion. Share encoded bytes; no UI-thread full clone/hash or PNG re-decode
for palette. Round Img itself. Invalid sources use fallback; static covers do not
imply animated source support.

Images Pipeline owns standard/detail decode, scene/fade tasks and texture lifetime.
One standard decode and one optional detail upgrade are active per player; revisions
and viewport keys reject stale output. Track changes and detail upgrades crossfade
over 500 ms only after the incoming image is decoded; reduced motion commits it
immediately. Keep at most current and previous cover/scene images and explicitly
retire the outgoing atlas entries after the fade. Closed views admit no new jobs;
hidden/disabled clears detail intent without pretending CPU work stopped. Full-player
pixels bypass the unbounded app asset cache. Explicit drop_image is mandatory
on replacement/release (including QR); use Some(window) in an update or defer
until the borrow ends. Arc drop alone does not free atlas allocations.

Windows effects share the existing D3D11 device/source upload: centered crop,
separable blur, opaque composition/atlas copy at edge <=640; mask uses legacy
cubic premultiplied sampling/alpha stops and straight-alpha output <=4096 with
at most 16 MP per mask.
The blur uses SPlayer-Next's 1.5× cover scale, 45 logical px pre-scale blur
and 1.2× sRGB saturation. No readback/second device/Windows PNG encoding.
The shipped desktop target is Windows; other targets do not create a parallel
SVG pixel-processing pipeline. Ready descriptors need no worker. Keep
one kernel/bounded working texture set, replace by size, clear on last-effect
removal/reset; rebuild generated entries from retained source pixels after reset.

Fade retains current+previous and a timer only for previous retirement.
The previous artwork fills the background while the new artwork fades in over
it for 500 ms. A single black scrim covers the resulting blend. After
exit retain current completed scene for reopen; art changes while closed, window
hide, background disable or owner release clears scenes. Size/revision/layout
invalidates reuse. Effect receipts distinguish output tiles/working bytes from
atlas padding/driver memory and CPU submission from GPU completion; count uploads,
allocations/kernel builds independently.

The local-cache settings can explicitly release the current and previous
player-background scenes through `PlayerView`; a later player state update may
request a new scene. This is an in-memory scene clear, not a persistent-file
cache operation.

Thumbnail identity is checked before I/O/decode. Apply DPI then 64 px buckets,
capped at 320 including hover zoom. One entry per ID upgrades while retaining
pixels; full admission keeps request identity for retry. Reject stale completions,
retire replaced/retry fallbacks. Transient deadlines wake subscribers; cached
404 missing results do not retry/upgrade until invalidation/eviction. Admission,
retention and temporaries are separate budgets. Thumbnail reads register the
key with the rendering view for the lifetime of its frame state. The cache wakes
those view IDs on changes or available admission and retires atlas images on
the owning window. Rendered entries stay resident until their readers release them.
Artist artwork uses a separate cache-key namespace so settings can invalidate
artist thumbnails without evicting album covers, playlists or account avatars.

## Lyrics, timing and player tools

Normalization runs on the read worker, shared by both lyric surfaces; no duplicate
raw tree/UI-lock normalization. UTF-16 non-whitespace lengths divide CJK atoms;
whitespace consumes no duration. lyric_timing/word_spans share timing/UTF-8 ranges,
while surfaces own layout/geometry. Shape once and use disjoint coverage for
the foreground highlight. Full-player shadows use a separate cached glyph
mask (4px below, 6px blur sigma, 20% black). The panel applies its vertical
fade in device space after row transforms. Translation and whole-line
romanization each use inactive opacity once, independent of main-line motion.

Layout retains moving indices/reusable visible samples; settled frames reuse
storage. Transition visibility still scans all trajectories, so total O(visible)
is not established. Moving rows share MotionFrame for the same delta/style and
split delayed target changes into both analytic time segments. Advance the
existing target before retargeting, settle new targets at zero elapsed time,
and sample visible rows once per frame. Preserve cascade, tolerances and frame
demand. Active-line text geometry invalidates on source/
layout/font/scale, retaining byte-range RTL/ligature semantics. Quantize paint scale
only to 1/2048, exact 0.97/1.0 endpoints, relative error <=1/4096; timing/springs
stay analytic to bound exact-f32 glyph cache growth.
Adaptive base font sizes round to 0.25 logical pixels before layout. Fixed sizes
remain exact. GPUI caps raster bounds at 32,768 entries and the line wrapper pool
at 128 size keys with four idle wrappers per key. Per window, 32 MiB of glyph
texture pages or 65,536 glyph and shadow tiles trigger eviction of unused tiles
after scene replay. Live tiles can exceed the threshold. Image caching remains
independent and an SVG may keep a shared texture allocated.

Measure and draw wrapped lyrics at the same logical width, font size and line
height. Apply the animated scale to the entire measured block at paint time.
Use the resulting bounds for hover and seek hit testing across all wrapped lines.
Full-player measurement and paint use the same column width and vertical order
for the main text, background vocals, translation and romanization. Background
rows occupy their measured height, including wrapping and enabled annotations.
When background vocals may appear above the main row, their first word or start
time determines which side of the main row they occupy.
The full-player timeline keeps each overlapping main row active until its own
end. The newest started row anchors scrolling. Hide-played preserves earlier
rows that are still active. Idle playback scheduling observes both starts and
ends of active rows.
Balanced wrapping keeps the natural line count and runs within fixed limits on
candidate points, visual rows and candidate checks. A paragraph outside those
limits uses GPUI's natural breaks. Measurement, plain paint and timed glyph
layout reuse the same chosen breaks. Retain only changed breaks and keep shaped
plain text around the viewport. The full player measures and draws a plain,
grapheme-safe preview for any text item over 4 KiB. The lyric model retains the
full text and timing for copying and other consumers.

Desktop lyric Projection retains current/next Rc line identity/shaped geometry;
frames do not clone strings/word vectors. Stage Wake is idle/deadline/frame. Merge
word intervals when shaping and binary search in paint. Animate only unsettled
transitions, highlights and overflow; quiet gaps/line boundaries use one cancellable
deadline, none beyond duration. Pause/source/visibility stop recurring animation.
Small explicit seeks reset overflow; compare old/new clocks at one instant.
First content and reopened lyric windows use the same 400 ms line entry as later
new lines: upward translation and fade with cubic-bezier(0.55,0,0.1,1). Do not
settle first content just because font/layout is uninitialized. Restyling existing
content settles immediately; disabled/reduced animation also settles. Stage owns
this transition and frame demand, without a second whole-window timer/state.

`external_lyrics::Controller` owns independent desktop-lyric and Dynamic Island
window handles. On Windows, `external_lyrics::taskbar::Manager` separately owns
the Win11 taskbar lyric window and UIA discovery worker. All three surfaces use
the shared projection and glyph renderer; the Island and taskbar surface subscribe
to playback, lyrics and artwork and keep only current/next projected rows. Their
lyric clocks and deadlines stop while paused or hidden. Taskbar HWND setup and
z-order changes run on the foreground executor after releasing the GPUI App borrow,
because native move/resize messages synchronously re-enter GPUI. Island placement
uses the current monitor work area, clamps drags to it, snaps within 8 px of its
top edge and persists the final position when a user drag ends. Bounds changes caused
by its own content resize do not write placement preferences. On Windows, non-occlusive
mode alone enables click-through and 150 ms cursor polling; hover fades the content.
The Island changes native width when projected content changes. Bounce animates its
content transition; Smooth interpolates native width over 500 ms with spring easing
and requests frames during the resize. Always-two-lines keeps an empty secondary row
when the final lyric has no translation/next line or there is no track title. P4
per-frame resize cost and paired SPlayer visual acceptance remain tracked in
`reference/coverage.json`; P3 region clipping is only needed if the fixed-width
fallback is selected (and for taskbar lyric hit regions).

Taskbar lyrics support Windows 11's primary bottom taskbar only. The Explorer-owned
popup uses UIA free-space discovery and no-activate handling, and refreshes layout
on a five-second scan plus fast owner/z-order checks. Content regions are applied
only when automatic width and occupied-space adjustment are both enabled; otherwise
the full transparent HWND region remains active. The content-shrink control is
disabled while automatic width is off. A hidden/unavailable taskbar suspends the
surface and retries without clearing the saved enabled preference. All 15 taskbar controls,
including the separate taskbar font selection, are connected on Windows and do not
appear in `settings::unavailable`; non-Windows builds retain the unavailable entries.
Preview-build runtime evidence and the remaining physical-click, Explorer-restart,
retail-Win11 and paired-SPlayer gates are recorded in
[`external lyric surface research`](../../research/11-12-external-lyric-surfaces/design.md)
and `reference/coverage.json`.

Windows locked overlay retains 150 ms cursor sampling until release: native lock
bypasses pointer dispatch and hide/show notifications may be missing. Suspension
requires native proof with transparent body before hide and usable unlock after
restore. Non-Windows has no cursor task. Transport clocks run only while visible/
playing; native visibility excludes hidden/minimized, not full occlusion. Quality
lookup uses identity/revision. Immersive Mode owns one eligible idle timer, cancelled
when disabled. Pointer movement reveals fullscreen controls. Hovering a control
suspends the countdown until the pointer returns to content. Apple keeps the
collapse handle, metadata, transport and lower toggles when the top toolbar
fades. Other layouts hide the bottom bar with the toolbar. Overflowing titles
scroll after two seconds with 8px edge fades unless reduced motion is enabled.
Crossfade/manual reset own their tasks.
Spectrum follows its own spec.

Local lyric preferences normalize/deduplicate without filesystem work, default
disabled and bounded by MAX_LOCAL_LYRIC_DIRECTORIES. Only Desktop binds LyricLibrary
to configure_lyrics; edits neither recreate views nor trigger theme/tags_changed.
Refresh cancels only lyrics/stale errors, retaining artwork. Account changes cancel
only requests capturing the obsolete NCM account, not local/embedded/cache/QQ/Kugou
sources. Format badges derive from service source and enter cache identity; a
repository is not a source badge. In all four full-player layouts the format
badge (NO-LRC when absent) opens the online lyric source preference menu.
Its checkmark follows the global preference shared with Settings. The badge
continues to display the format of the loaded lyrics.

The six-tool toolbox dismisses the old tool before destination focus capture.
Comment reads cancel on close/source/page replacement with generation guards;
accepted likes continue. Queue close restores the persistent player focus target
in either layout. Recognition owns dialog focus/generation/progress and delegates
capture/fingerprint/match/cancellation to the
[service](../backend/application-services.md#recognition-lifecycle).

## Actions, preferences, settings and dialogs

Actions dispatch is shared by keyboard/buttons/lyrics/tray/media. Controller owns
client/main handle/weak views and initializes before desktop lyrics. Window
callbacks defer view actions before reacquiring the main window. Keyboard owns
repeat/text/dialog exclusion. Relative TogglePlay/CycleRepeat/ToggleShuffle preserve
ordered semantics; seek/gain use the shared projection. Missing-window actions log
failure; no second PlayerView shortcut executor. Retain all 15 persisted binding keys.
Claim a matched application shortcut in root key capture before a focused control
can arm its Enter/Space click; prevent default and stop propagation even for an
already globally owned key or a suppressed held repeat. Input/TextInput/Dialog/
Select/Menu retain their own input; unbound keys retain normal control activation.
Do not disable keyboard activation per button to work around shortcut bubbling.

JsonStore bounds startup reads/serialization to 64 KiB, with coalesced background
writes after 250 ms quiet, atomic replacement, surfaced errors and final flush.
Search history normalizes separately to 20 nonempty unique entries. Preferences
owns presentation; services own audio. preferences! declares fields/defaults/
notification impacts together and generates comparison; Passive explicitly means
global/action-time consumption. Retain scoped revisions and lyric enablement.
While artwork is pending, keep the applied palette. Successful resolution,
missing artwork or a failed read supplies the next palette input. Cover-driven
global refresh requires follow-cover enabled and a changed effective palette.
Cached owners observe changes; native reduced motion
governs transitions.

Categories own Setting descriptors (keys/description/parent/visibility/availability).
Search reads descriptors without page builders or hidden metadata-render mode.
Section headings carry a shared status when every option has the same read-only
status. Mixed sections show differing statuses on the affected options. A section
Beta badge covers its Beta options. Track transitions displays In development,
and Scrobble displays Beta. Section headings use a title and status badge, with
option descriptions inside their rows.
Build/sync only selected-page controls; locale/live descriptions/availability
invalidate search. Font bindings carry persisted fields; shared names Arc plus
bounded indices is intentional, not leak evidence. Service metadata Field owns
limits; UI draft budgets are additional. `service_config` owns one ordered lane
per configuration, the last confirmed service value, and its display-only draft.
A background read retains usable values and does not disable loaded controls.
Audio, online, download and speed field assignments opt into draft editing during
commits: show the edit immediately, retain at most one unsent assignment per field,
and submit against the latest confirmed reply before servicing a queued refresh.
An older read/commit reply must not overwrite newer unsent edits. Failed commits
roll back the draft, discard unsent edits, retain the error and refresh the
authoritative base; automatic reads cannot erase a mutation error. Explicit retry
or a successful new commit clears it. Action-oriented configurations such as the
sleep timer retain confirmation-based commit admission. The timer consumes the
explicit mutation outcome before the next queued request starts; later refresh
activity or errors cannot determine whether that mutation succeeded. Slider gesture
drafts stay with the gesture owner; speed does not keep a second service-write queue.
Audio device discovery has an independent read lane, refreshed on settings entry
or explicit retry. Ordinary settings invalidations and commits never enumerate
outputs, and discovery cannot disable unrelated audio controls. `track_menu` owns
menu/action/clipboard contexts. Section/frame builders are ephemeral, not additional
retained state.

The sidebar edge toggle writes the persisted wide-window collapse choice. It
tracks the animated sidebar width, outside the sidebar scrolling surface.
The centered rail follows the classic SPlayer/Tauri interaction. Its continuous
rounded stroke fades in on hover or keyboard focus and fades out on exit. The
stroke uses the current theme and bends toward the available action on hover.
The floating hit area stays fixed during visibility changes. The accessibility
label names the action and the visible affordance is the stroke itself.
The root mounts the sidebar editor independently of Settings. Sidebar context
menus open it after the menu restores focus. See the desktop README for
[playback and lyric controls](../../../apps/desktop-gpui/README.md#settings-coverage).

When a contextual control replaces a setting, remove its row, search descriptor,
and obsolete help text. Keep action labels with the owning surface. The full-player
toolbar hosts the four-card layout picker. The picker uses the shared anchored
popup and reveal timings. While open, its `Dialog` keyboard context lets
focused layout cards handle Space and Enter. Dismissal restores focus and
disables card activation while the popup finishes fading. The settings descriptors gate cover/lyrics
ratio and automatic cover centering on Classic mode for both the page and search.
Playback-bar lyric mode and progress-tooltip lyrics collapse when their parent
switch is off. Search locates the parent while a child is hidden. Fluid background
parameters expand in Fluid mode, with beat pulse shown for Mesh Gradient.

Settings categories share section headings and card styling. Use the common
settings card surface for standard rows and custom cards, including About.
Pages own their content, controls and layout. Use SPlayer-Next as the
reference for product UI layout, controls, visual states and motion. Compare
the actual reference behavior and the corresponding native surface, including
secondary dialogs and their labels. Reuse shared controls and surfaces; add a
feature-specific component only when no existing shared component can meet the
required behavior or reference.

During the current cleanup, retain the settings UI for capabilities that are not
yet connected, including their entries and localized explanations. The owner
confirmed this temporary scope on 2026-12-09; removing an unused backend service
does not authorize deleting its settings placeholder. Connected Windows 11 taskbar
lyric controls are the exception: they live in the external-lyrics settings section
and are not listed as unavailable on Windows.

Sliders share hit testing/marks/disabled/preview-release/primitive geometry with
settings-specific inset/tooltips. Presets update coherent parameters; release
persists once. Cache Usage owns snapshot/receipt/confirmation; pending decisions
reserve the operation slot. Close dismisses confirmation, retaining accepted clear.
Mount it at Settings root. Online budgets remain OnlineSettings; cache directory
changes use restart maintenance. See
[cache evidence](../../research/11-24-gpui-structural-audit/validation/settings-cache-followup/README.md).

Dialog owns viewport-wide backdrop hit testing. The backdrop blocks hover,
cursor, click and scroll interaction with covered controls. On Windows, shared
modal backdrops preserve native titlebar drag areas. A titlebar drag keeps the
dialog open. A left press on the client backdrop dismisses only the top dialog
when its policy allows it. Both paths match installed SPlayer-Next 1.2.0.
Modal motion and surface styling belong to `modal::Presentation`: 200 ms
cubic-bezier(0.16,1,0.3,1) entry, 150 ms ease-in exit, 0.96-to-1 scale;
the backdrop uses its own 200 ms ease-out entry. Callers supply content,
placement, focus and decisions, and use the sampled geometry/control scale.
Login, nested Cookie, search and collection description use this same owner.
The account menu and login dialog share the provider tabs. Keep the menu rail
icon-only with accessible labels and tooltips. In the login dialog, show localized
names beside the icons and extend the rail to the bottom of the surface. Use
the shared top-right dismiss button instead of a separate full-width footer.
Search retains its top placement and independent logical content-height transition;
it must not feed scaled measurements back into that transition. BarTabs animates
its indicator in logical coordinates before scaling the complete control.
Sample open and closed lifetimes; ordinary close retains content through exit.
Route/account handoff suppresses the old surface immediately. Cloud matching
separates open intent from retained exit content and rejects closed-state actions.
See [modal audit and native evidence](../../research/11-12-splayer-next-parity-closure/research/modal-motion-20261204/README.md)
for the checked callers and remaining native acceptance boundaries.

Sibling Dialogs need distinct stable layer IDs for focus/a11y (FocusHandles alone
are insufficient). Exclusive modal handoff is
synchronous, including external actions: suppress Presence exit trees, release
observers and restore focus before destination capture. Higher layers or open=false
alone do not dismiss an animating tree.

Cloud UploadDialog owns asynchronous picker/progress/receipt/focus; CloudView
supplies account/intent. Picker results bind account revision; close/account change/
deactivation drops its waiter without undoing service-accepted writes. Successful
reads clear read errors independently of operation errors. Online Editor owns
input/focus/accepted waiter; invalidation hides it, completion binds collection
generation/selection epoch and cannot navigate away from an inactive page.

Root/local-lyric modals use shared 480 px Presentation, 16 px folder glyphs,
bounded scroll and localization keys. Local lyric name/path text is 14/12 px;
roots retain startup/watch/status/scan extensions and 36 px add control. Multi-pick
reports each rejected directory without dropping valid siblings. Typed root/task
identity governs progress/cancel (cancelled reruns cannot hide running predecessors).
Removal explains exclusive-member cleanup and preserves files/overlapping roots.
WebDAV admission requires successful source_key/path browse; changes clear eligibility/
notices. Refresh cannot starve Cancel/Rescan, disable mutation or abandon its receipt.

ActionButton owns stable hitboxes, 200 ms hover/press and circular ripple clipping.
Reduced motion/disable clears ripples without decorative frame demand. One hover
listener per GPUI element: wrap independent tooltip/popup lifetime. Bar and full
player share `VolumeControl`. Service gain is the displayed position raised to
1.66, and the wheel adjusts position by 0.05. A drag keeps the popup open and
uses a settings preview session that commits on release or cancels on gesture
cancellation. Hover opens immediately, exit owns a 100 ms timer, and click
restores the last nonzero gain or mutes. Popup 6 px motion uses
200 ms cubic-bezier(0.16,1,0.3,1) entry/150 ms
ease-in exit and Presence. InputModalityIndependent regions preserve Escape/crossing
behavior; Popup places it while volume owns visibility, without a toggle Popover.

Bar-style tabs use `controls::BarTabs` for shared label measurement, size,
selection styling and the moving indicator. Page views own the selected value and
action; segmented source/mode controls retain their separate treatment.

Playback errors use Feedback Inbox's 32-message FIFO/overflow summary, independent
of successful snapshots. Hidden Notice pauses consumption/expiry and resumes on
visibility. Local notices still use feedback::show.

## Queue and menu interaction

Queue renders committed order by entry_id, never speculative shadow state. Menu
and drag use typed commands. Compact/full share interaction/spacer/drop/AutoScroll.
Drag State owns source entity, occurrence, gap/bounds/autoscroll. Before/End derives
from row height/offset/full-player spacer; adjacent source gaps are no-ops. Drops
match recorded occurrences; finish/close/mode switch clears ownership. Compact
selection/confirmed clear closes popup, active dragging keeps backdrop open.
Revision-checked sparse deltas may fall back to a full read; Locate searches at
click/open, not render, retaining spacer offset.

One window menu Host mounted by RootPlugin owns context/dropdown menus; rows create
no hosts/focus entities. Immutable trees use tracked anchors and viewport flipping.
Close/release borrow before deferred callbacks, allowing a new menu to open.
A second trigger press prevents default focus transfer; its click closes the same
host. Host changes refresh that window. Selector Popup::flip uses measured trigger/
content; on_position supplies dismissal bounds and trigger click owns toggle.

## Native lifecycle and input ownership

Callbacks only enqueue bounded owner events. Coalesced presentation has its own
capacity-one wake. Foreground mutations run outside App/Window borrows, validating
typed handles before HWND use; stale callbacks cannot affect replacements.
Single-instance admission precedes audio/runtime. Canonical data identity names
Local mutex/ready event/versioned mapping. Secondary validates PID/HWND, grants
foreground only to that PID, sends bounded message and requires enqueue receipt.
Orpheus activation parses a bounded URL into an `ActivationRequest` at process
argument admission; the same request carries its validated URL to single-instance
rendezvous and its typed intent to startup dispatch. A secondary instance passes
the URL through synchronous `WM_COPYDATA`; the HWND owner independently parses
and validates this cross-process input, then acknowledges only after enqueue.
Windows registration and unregistration belong to the platform integration
module. Supported song/play, album and playlist payloads become typed application
actions. Unknown payload actions only wake the window. No URI text is interpreted
as a shell command.
Unready/stale/timeout is failure, not another runtime or success. Retain instance
lease until joins. System close hides once native owner is ready, startup-close
quits; custom close follows stored choice/dialog, Cancel saves nothing. Quit closes
transients/tray, flushes and joins. Tray closes before dispatch; transport/mode/
lyric actions do not reveal main window. Menus share one snapshot, without polling.

Windows frame timing stays with the GPUI VSync thread. It uses the
DirectComposition compositor clock when its export is available and DwmFlush
otherwise. Failed or early waits use a paced local retry. Lyrics keep their
existing frame demand during motion and wait for lyric deadlines between updates.
Windowed player performance work preserves that native animation cadence.
The opaque desktop main window opts into a DXGI HWND swap chain when native
fullscreen covers its display. Returning to windowed bounds restores the
DirectComposition chain. Recheck client coverage after fullscreen, geometry,
display, DPI and background-appearance changes. Coalesce native messages before
reading settled bounds and skip an update while minimized. The renderer retains
its device, sprite atlas and pipelines during the switch. Transparent desktop lyric and popup windows use
composition. The OS and graphics driver determine Independent Flip eligibility.

The performance monitor is a single draggable native tool window. It stays
available when the main window is hidden and closes with the settings switch,
its close control, or application quit. Manual close turns off the saved switch.
While the monitor is open, the main view counts its own visible render calls.
The monitor samples about once per second and refreshes its own view. On Windows,
the private memory row displays the current Sumi process's private working set in
MiB. The tooltip identifies it as private memory resident in RAM. Sampling uses
`PrivateWorkingSetSize`, with a resident-page query for older Windows builds.
Unavailable readings show a dash.

Tray registration is optional at startup. Retry on TaskbarCreated and verify the
icon before hiding. If the icon is unavailable, minimize instead of hiding; if
Explorer cannot restore the icon while hidden, show the main window again.
Platform code does not inspect test environment variables.
GPUI activation callbacks may lag native popup activation. Arm from native success,
check native foreground at callbacks and match typed WindowId across reopen.
SMTC preference generations increment synchronously on every off/on before wakes.
Reject old callbacks/recreate sessions. Disable/unload/quit unregisters handlers,
disables controls and clears DisplayUpdater; wrapper drop alone retains thumbnails.

Taskbar and Alt+Tab previews use the normal DWM window snapshot. Do not force
iconic representation or provide a custom iconic bitmap. This keeps preview
content and card sizing under the same window-based DWM path as other apps.

Hide cancels GPUI drag/native pointer capture before hiding. Sliders cancel on
visibility/activation without value change/commit. No-left-button DragMove cancels
at the shared slider boundary; late MouseUp cannot revive it. EQ emits one Cancel
to roll back its preview. release_pointer alone is not Win32 capture proof.
SliderEvent distinguishes Change/Release/Cancel; matching touch Cancelled cancels,
Ended releases. Owner cleanup uses silent cancel_drag to avoid loops. Accessibility
steps emit Change plus one Release only when value changes.

Vendored input cancels AutoScroll on hide/deactivate/blur, retaining text/selection/
undo. Caret requires visible+active+logical input/editor-menu focus. Lifecycle
start_if_stopped preserves phase/deadline (300 ms activity pause, 500 ms blink);
explicit focus restarts activity. Preserve vendor provenance/license/source delta;
never patch installed registry sources.

window_chrome::drag_region supplies native Drag hits and controls occlude them.
The cached header observes account, history and shell preferences. It replays
native Drag hits with the same paint range as its controls.
maximize uses ShowWindowAsync(SW_RESTORE) when maximized (pinned GPUI zoom only
maximizes). SetWindowPos runs on foreground outside App/Window borrows because
synchronous WM_SIZE may leave stale layout otherwise. Validate handle, release
borrow, then Win32. Captionless popups restore content origin after caption removal;
reopen cannot accumulate offsets. Overlay drags retain initial physical rectangle,
clamp width 400..10000, derive height from font size and coalesce persistence.

## Validation

Apply [proportionate validation](../backend/quality-guidelines.md#proportionate-validation)
and [measurement contracts](native-performance.md). Commands live in
[frontend index](index.md) / [test guide](../../../docs/testing.md). Use local fixtures;
no synthetic traffic to upstream accounts.

- Builds/source checks prove no visual/physical-input/device/performance acceptance.
  Paired captures retain installed binary/resource hashes, actual client bounds/DPI,
  settings/data/playback/time and independently checked lyrics. Whole-frame scores
  or empty lyric references cannot establish parity.
- UI visual acceptance follows the installed SPlayer-Next reference and paired
  runtime captures. A clearly visible mismatch against the reference fails the
  visual gate. Keep it open until the mismatch is fixed and paired captures verify
  the result. Do not relabel a failed comparison as an improvement item.
- Native probes use isolated feature-gated adapters, not production view methods.
  Inspect changes no focus/tools/pages and stores no duplicate content state.
  Offline fixture mutations stay in adapters. Normal builds exclude test state;
  render counters remain observational hooks, not a second renderer.
- Test actual lifecycle/input events and terminal service state, not manual helper
  calls before the event. Establish an advancing track/thumb drag, send hide/
  activation/touch-cancel, then late move/release and a fresh successful gesture.
  Check persisted revision; preview TTL is not immediate UI cancellation.
- PostMessage follows the pump; SendMessage(WM_KEYDOWN) bypasses accelerators.
  Directed activation, WM_CHAR and PrintWindow prove neither physical focus/IME,
  compositor visibility nor Explorer restart. A11y requires owned HWND WM_GETOBJECT/
  UiaRootObjectId activation, log, later frames and exit; TestPlatform draw alone
  misses duplicate-node activation checks.
- Controllers are DPI aware. Measure GetClientRect, account for outer frame,
  scale logical input by actual DPI and retain raw captures/normalization. Await
  asynchronous resize/layout; do not activate foreground between hover and capture.
  Verify HTCAPTION/displacement and control HTCLIENT after playback/resize/restore.
- Retain normal/startup-close, lease/restart, popup reopen, close rollback, remembered
  Quit versus system Hide and tray cleanup boundaries. SMTC needs real hidden
  HWND/COM readback across disable/recreate/missing artwork. Directed TaskbarCreated
  is not an Explorer restart; historical early-close failures are not acceptance.
- Cover delayed online resolution versus Pause/new intent, one retry/terminal
  failure, stale metadata/filter/page completion, hidden-page resume, disabled
  artwork admission and cache observation. Functional checks are not timing budgets.
- Lyrics cover allocation reuse/source replacement/quiet deadlines without position
  updates/small seeks/promotion/overlapping words. Vendored TestPlatform fixtures
  activate and await callbacks; synthetic key dispatch does not activate a window.
- Queue acceptance exercises menu/drop commits, 10,000 rows, focus restoration and
  fresh gestures. Chart/full-player/dialog pixels remain separate native gates.
- Resource reports distinguish CPU work, Present/display intervals and input-visible
  latency with p50/p95/p99/count/refresh/animation windows. Idle/minimized frames
  are not drops; handlers are not end-to-end latency. QueryWorkingSet private
  residency/RSS/Private Bytes/GPU memory differ. Do not trim working set or compare
  under build pressure; measurement specs own full denominators/comparability.
