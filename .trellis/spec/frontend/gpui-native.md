# GPUI native desktop contracts

## 1. Scope / trigger

Applies to `apps/desktop-gpui`, its runtime bootstrap, view models and visual
validation. It is a member of the root Rust 1.99.1 workspace, sharing its lockfile and
release profile. Tauri/SolidJS was removed by explicit owner decision on 2026-11-09;
no old-client compatibility or data migration is required. Pending feature and
visual gates remain open; they do not require retaining the old application.

The user selected installed SPlayer-Next 1.2.0 as visual authority on 2026-11-09.
AudioPlayer's existing Rust service remains the functional authority. Record
installed binary/resource hashes and captures; the local SPlayer-Next 1.2.1 checkout
is not a verified source match. See the active task's PRD and coverage matrix.

## 2. Signatures

- `Runtime::launch() -> Result<(Runtime, Readiness)>` owns an embedded `AppRuntime`.
- `Client::new(services: AppServices) -> Result<Client>` creates typed projections.
- `Client::send(Command)` dispatches to typed `AppServices` methods. Terminal
  tickets flow through one bounded FIFO reply worker.
- `online_playback::resolve_track(&AppServices, id: TrackId, failed_source: Option<&str>)`
  returns a playable path without mutating playback or the persistent queue.
  `TrackId` is the provider-qualified identity; do not reintroduce a bare `u64`
  parameter for an online track.
- `image_decode::decode(bytes: &[u8], edge: u32) -> Result<image::RgbaImage>`
  admits bounded raster sources before allocating their full pixel buffer.
- `CoverCache::get(id: &str, logical_edge: f32, window: &Window)` returns the
  current shared pixels and admits a bounded asynchronous size upgrade if needed.
- `background::prepare_scene(source: Option<Arc<Image>>, pixels: Option<Arc<RenderImage>>,
  key: SceneKey, renderer: SvgRenderer) -> Result<ArtworkScene>`
- `platform::request(Request::{Show(Option<Action>), Hide, Quit}, &mut App)`
  admits lifecycle work to one bounded owner. Native callbacks enqueue events only;
  coalesced presentation refreshes use a separate capacity-one wake channel so a
  full request queue cannot block dirty-state delivery.
- `visibility::{set(bool, &mut App), is_visible(&Window, &App), window_visible(&Window)}`
  distinguishes the explicit main-window gate from auxiliary HWND visibility.
- `platform::popup::{open(TrayState, i32, i32, &mut App), close(&mut App)}` owns one
  transient typed window for the tray root and child surfaces.
- `cmd /c apps\desktop-gpui\scripts\build.cmd check` runs fmt, release tests,
  strict Clippy and the locked release build.
- Rust cache locations follow the repository [AGENTS.md](../../../AGENTS.md).
  Installed development tools and Codex memory may live outside the repository.

## 3. Request, environment and ownership contracts

- Read [application services](../backend/application-services.md) for typed
  requests, domain errors, bounded admission and joined lifecycle.
- The desktop owns one `AppRuntime`; the GPUI thread awaits readiness while
  background workers perform initialization and synchronous service waits.
- `SUMI_DATA_DIR` selects isolated data. Legacy `SUMI_AUDIO_ORIGIN`,
  `SUMI_AUDIO_TOKEN` and `SUMI_AUDIO_SERVER_PATH` do not select a service.
- Client commands call `AppServices` directly; use typed queue/playback methods.
  Do not add a second UI-side mutation queue. Outbound provider/artwork HTTP
  remains bounded and off the UI thread.
- Scan task terminal statuses are `success/error/canceled`; a library root's
  `completed` status is a different contract.
- Playback, virtual library and virtual queue have separate invalidation.
  Share large snapshots with `Arc`; avoid rendering whole lists on playback ticks.
- `service_adapter::state::State` owns the immutable root projection for playback, catalog,
  lyrics and artwork. Producers publish a new root through one lock; views retain
  that root instead of keeping separate playback/catalog/lyrics/artwork handles.
  Artwork bytes remain shared as `Arc<[u8]>` and only the guarded metadata
  producer replaces or clears them. Native regressions render the player and
  independently read system thumbnails after track changes.
- Apply cover radius on `Img`, not only on its parent. Background artwork
  rasterization runs off-thread, has a maximum 640-pixel edge and at most one
  in-flight job per player. Completion re-evaluates the latest size/artwork.
  This texture bound is not a total-memory or temporary-filter-memory bound.
- `player::images::Pipeline` owns decode/scene/fade tasks and texture release as
  an independent GPUI entity. PlayerView supplies artwork/viewport intent and reads
  a presentation frame; it cannot mutate pipeline state. Hidden/background-disabled
  transitions clear scene intent without abandoning a running synchronous job.
- `player::immersive::Mode` owns the idle deadline and its single coalesced timer.
  PlayerView supplies visibility/preference/hover eligibility and observes mode
  changes to update controls and spectrum. Disabling eligibility cancels the timer.
- `favorites::FavoritesView` owns category selection, identity deduplication and
  the latest-page request lane. It calls `AppServices::ncm().favorites_page`
  directly; provider-owned `favorites_page::KINDS` also defines tab order, so no
  desktop paging shim or mirrored category list is needed.
- `library::LibraryView` composes routes, headings and child entities.
  `tracks::Tracks` owns filtering, selection, virtual rows, dragging and batch
  mutations; `folders::FolderBrowser` owns folder identity, tree expansion,
  keyboard focus and scroll. Children emit named navigation/action intents.
  `playlist::source::Source` owns reads and immutable detail/loading/error plus
  ordered-index/duration projections; catalog changes rebuild that projection
  against the same library snapshot. Route reset invalidates publication while
  retaining the running waiter. Native probes read actual entities through
  `&App`, without maintaining a second content-status cache.
  Configuring a new route resets its search and scroll; reactivating the same
  route reacquires data while preserving them. Tracks owns list dialogs, while
  LibraryView mounts their overlays at page level, including album-only routes.
- `online::editor::Editor` owns playlist edit intent, input, focus and the accepted
  mutation waiter. Route/account invalidation hides the editor without abandoning
  that waiter. Completion is bound to collection generation and selection epoch;
  an inactive page cannot navigate away from another page. Account notifications
  invalidate the generation independently of provider notifications from an edit.
- The player toolbox owns six mutually exclusive tools, including playback speed.
  Opening one dismisses
  the previous tool synchronously before capturing destination focus, preserving
  each dialog's own close and accepted-operation lifetime.
- `cloud::upload::UploadDialog` is a separate entity owning its progress
  subscription, picker, receipt waiter and focus. CloudView supplies the typed
  account identity and open/dismiss intent. Picker results are bound to the
  initiating account revision; close, account change and page deactivation drop
  the picker waiter. Use the framework asynchronous path prompt and its native
  cancellation lifecycle. Releasing a receipt waiter does not undo a mutation
  already accepted by the upload service. Snapshot read errors clear on the next
  successful read independently of operation errors.
- Search suggestions and results use independent bounded request lanes.
  `LatestRequest<T>` permits one running request and one replaceable pending
  intent; invalidation rejects stale publication without pretending a blocking
  HTTP operation was cancelled. Hot words are an unparameterized one-shot read
  owned by one task and cached after success. Page offsets advance by raw
  provider rows, while normalized items are deduplicated by provider identity.
- Search, collection detail and song actions consume `CatalogTrack` directly;
  collections use `CatalogCollection`. Relation IDs retain their provider. The
  old `track_projection::catalog_track_entry` and mixed NCM `Entry` are removed.
  Keep selection and rendering in their views; queue projection is one-way.
- `online::data::Detail` owns one `Pager` per section: unloaded, complete or a
  next `PageRequest`. `next_request` and `accept_page` own protocol transitions;
  views own request lifetime, generation checks, selection and rendering. NCM ID
  batches advance by requested identities even when responses omit rows. Offset
  pages advance by the raw provider cursor; catalog pages retain their query-bound
  continuation. Deduplication does not control pagination. Accept a page only
  after the existing `LatestRequest` publication guard passes.
- High-frequency window-placement updates go through `JsonStore`'s background
  writer. It coalesces updates until the 250 ms quiet period and flushes the
  latest pending value when the store shuts down.
- GPUI Kit `Input::h` configures multiline input height. Use
  `Styled::h(Input::new(...), px(40.))` for the search dialog's single-line box.
  `Dialog` Confirm may precede deferred `InputEvent::PressEnter`: route both to
  the same activation method, guarded by dialog-open state, so confirmation
  cannot dismiss the dialog before submission or submit twice.

- Simultaneous `Dialog` siblings in one view need distinct stable `layer` values.
  The outer `FocusTrapContainer` supplies the effective element/a11y ID
  `dialog-{layer}`; reusing the default zero collides in both the focus registry
  and AccessKit tree. A different FocusHandle does not distinguish element IDs.
  Only the top dialog enables backdrop dismissal. Validate layered dialogs with
  Windows accessibility actually activated: GPUI 0.3.12's test platform has no
  activation callback, so ordinary draw/property snapshots do not exercise the
  duplicate-node assertion. A bounded owned-HWND WM_GETOBJECT/UiaRootObjectId
  request plus the activation log, subsequent real frames and clean exit does.
- Mutually exclusive main-window modals must hand off synchronously. External
  actions (for example desktop-lyrics Settings) bypass main-window dialog shortcut
  guards. `actions::dispatch_view` dismisses the player's output dialog before
  the destination opens/focuses. Dismiss also suppresses its exit-animation tree;
  setting `open=false` alone still renders a Presence-backed `Dialog`. Closing
  releases the observation/request owner and restores focus before the new modal
  captures it. A subsequent explicit open clears dismissal. Do not merely assign
  a higher layer to the old dialog: it could cover the newly opened settings.

### Native lifecycle ownership

- SMTC callbacks carry the media preference generation. Increment it synchronously
  in the preference observer on every off/on transition, before the coalesced
  native wake is processed. The foreground dispatcher rejects old queued or late
  callbacks even if controls have already been enabled again. Recreate the HWND
  session when that generation changes; never revive an earlier callback owner.
- Disabling SMTC, unloading its track or quitting releases the session owner,
  unregisters all handlers, disables the Windows controls and clears/updates the
  DisplayUpdater. Dropping Rust wrappers alone does not clear the HWND-scoped
  Windows object's retained thumbnail stream. Validate with a real hidden owned
  HWND and COM readback across disable/recreate/missing-art transitions.

- Main-window system close hides once the native owner is ready; startup-close
  before that point requests Quit. Custom close buttons use the stored choice or
  the reviewed close dialog. Cancel never persists a draft choice. `Quit` closes
  transient windows and the tray owner, flushes preferences, and joins runtime
  shutdown. Retain the data-directory instance lease until that join finishes.
- Windows notification callbacks must not enter GPUI or mutate HWND presentation.
  The channel owner performs mutations on the foreground executor after releasing
  App/Window borrows. Validate typed WindowHandle/WindowId before using a raw HWND;
  an old callback must not close a replacement popup or touch a recycled HWND.
- Taskbar cover previews use the current shared `Artwork` only when its media ID
  matches playback. Decode off-thread with the shared 640-pixel image bound and
  reject stale media/revision results before publishing. Keep the running decoder
  until completion and coalesce one pending replacement; cancelling a Task waiter
  cannot interrupt synchronous decoding. The HWND owner retains a
  bounded premultiplied BGRA DIB and one requested-size thumbnail; DWM callbacks
  read that cache without entering GPUI or decoding. Replacing artwork or disabling
  the preference releases cached bitmaps, updates iconic attributes and invalidates
  DWM's retained preview.
- GPUI Pre Windows 0.3.12 queues WM_ACTIVATE callbacks on its executor. Successful
  native activation does not imply that `Window::is_window_active()` is current in
  the same task. Arm popup dismissal from verified native success; use read-only
  foreground state to reject stale inactive callbacks and confirm genuine loss.
  Never add a sleep to guess when the cached state caught up.
- Tray actions close the popup before deferred dispatch. Playback/mode/lyric
  actions do not reveal a hidden main window. Only Show actions restore it.
  Root and submenu use the same snapshot; no permanent polling menu exists.
- Single-instance admission runs before audio/runtime initialization. Canonical
  directory identity names a Local mutex, ready event and versioned mapping.
  The second process validates PID/HWND, grants foreground only to that PID,
  sends a bounded targeted message and requires enqueue acknowledgement. A timed
  out/unready primary is an error, not successful wakeup.
- Main-window playback/lyric timers observe the explicit gate plus native state.
  Hidden rendering counters alone do not establish input-task cancellation.
  The pinned `vendor/gpui-base` patch cancels drag AutoScroll on visibility loss,
  deactivation and blur, retaining text, selection direction, offset and undo.
  Caret start requires visible + active + input/editor-menu logical focus.
  Lifecycle resume must be idempotent: draw-delivered on_focus may follow an
  explicit focus/start/pause gesture; restarting its timer would replace the
  300ms activity pause with the 500ms blink interval. `start_if_stopped` retains
  a running phase/deadline; explicit input focus still restarts activity.
  Keep publication provenance, license and the narrowly documented source delta;
  never edit an installed Cargo registry copy.
- Main-window Hide stops GPUI's active drag and releases native pointer capture
  before hiding. Slider visibility observers also silently cancel `SliderState`
  mouse/touch ownership while retaining its value. Clearing only an application
  preview flag leaves late MouseUp able to commit Seek/Volume. Local slider cancel
  alone cannot stop GPUI DragMove; keep the global cancel in the window owner.
  Regressions must establish a live track/thumb drag, then cancel/hide/restore,
  move without a button before late MouseUp, and prove a fresh gesture still works.
  A synthetic MouseUp is a commit, not cancellation.
- Transport sliders observe window activation too. Mouse DragMove without the
  left button cancels local and GPUI drag/pointer ownership at the shared vendor
  slider boundary. It must not change the value or emit Release. Test both track
  and thumb, late MouseUp, and a fresh successful gesture. A release coordinate
  does not repair an intervening stale drag; prevent that update at its source.
- Numeric EQ sliders also retain `observe_window_activation`; loss of activation
  calls `cancel_with_window(Some(window), cx)`. Visibility alone does not change
  on Alt+Tab, and pinned GPUI's activation callback does not stop active drags.
  Cancel clears local `SliderState` and GPUI drag/pointer ownership, emits one
  `NumericSliderEvent::Cancel`, and lets the existing EQ lane cancel its preview.
  Neither a late MouseUp nor a no-button move may revive or commit that gesture.
  `Window::release_pointer()` clears a GPUI hitbox, not Win32 capture; do not
  equate this callback-path evidence with OS capture/physical focus acceptance.
- Vendored `SliderEvent` distinguishes `Change(SliderValue)`,
  `Release(SliderValue)` and `Cancel`. `TouchPhase::Cancelled` clears the matching
  touch's ownership and emits Cancel; Ended alone releases. Keep silent
  `SliderState::cancel_drag()` for owner-driven lifecycle cleanup to avoid loops.
  Accessibility Increment/Decrement is a discrete edit: a changed value emits
  Change then one Release; an unchanged endpoint emits neither. Consumers must
  not guess the input source or persist Cancel as Release.

## 4. Validation / error matrix

Queue projection changes publish `updates::QUEUE`, independently of library
`CATALOG`. Cursor-only playback changes also publish QUEUE without clearing current
lyrics/artwork. Compare `current_queue_entry_id` for row highlighting and include
it in snapshot reply stamps, so duplicate sources cannot revive an older cursor.
Command completion does not request a second full queue read; committed domain
revisions and lag recovery own that read. Playback ticks must not clone the queue
or invalidate unrelated library routes.

| Condition | Required behavior |
|---|---|
| Application startup failure | Show failure and join acquired resources |
| Service admission/completion failure | Report typed error; do not publish success |
| Track change with missing metadata | Clear the previous title/artist/album/cover |
| Background generation failure | Retain fallback, log the rendering failure |
| Resize while background job runs | Coalesce; do not start parallel rasterizations |
| Dialog closes during suggestion work | Invalidate suggestions/hot words; results continue independently |
| Provider page contains invalid rows | Skip invalid entries, retain raw offset, deduplicate valid IDs |
| Single-song resolution completes after a newer play/pause/seek | Reject stale success/error before submitting and again before loading |
| First online load fails | Resolve fresh once using failed_source; second failure surfaces without another retry |
| Artwork exceeds source geometry/pixel/decoded-byte budget | Reject before full raster allocation; use default foreground/background |
| A larger thumbnail consumer appears while an older request runs | Preserve current pixels, supersede the request, reject its stale completion |
| Thumbnail upgrade queue is full | Keep the accepted request and retry admission on the next cover update |
| Thumbnail replacement happens on an account/favorites route | Uncached Desktop drains retired pixels through the live window |
| Missing feature / visual evidence | Keep coverage pending; do not claim parity |
| Native popup activated, GPUI cache still false | Keep it alive; await callbacks and check current native foreground |
| Old popup callback arrives after reopen | Match typed WindowId; leave the new popup intact |
| Input hidden without a blur draw | Stop drag and caret tasks directly from visibility callback |
| Input receives focus while hidden/inactive | Keep caret stopped until all presentation gates are true |
| Second process sees unready/stale PID or HWND | Fail bounded wakeup; do not launch another runtime |
| Remembered Quit plus system close | Hide; only custom close follows the stored Quit choice |
| EQ drag loses activation while still visible | Cancel preview and all drag ownership; keep committed revision unchanged |
| Matching touch sends Cancelled, then late move/end | One Cancel, no Release; a fresh gesture still works |
| Accessibility step changes a slider value | One Change and one Release; no orphan preview session |

## 5. Good / base / bad cases

- Good: a paired capture has identical client dimensions, DPI, settings, data,
  playback state and time, with independently validated visible lyrics.
- Base: a native screenshot documents implementation progress only.
- Bad: a low full-frame pixel error or an empty lyric reference is called parity.
- Good: Pause reaches the local service while URL resolution is held; only the
  latest pending song resolves after release. Base: one song resolves and loads.
  Bad: a slow provider request occupies the ordered transport worker.

- Good: a hidden window has flat render counts while real silent output advances,
  and independent input tests prove a previously advancing AutoScroll stops.
  Base: render counts alone. Bad: synthetic mouse-up ends the drag before hiding
  and the result is presented as lifecycle cancellation.

## 6. Required tests and evidence

- Add regression tests only when existing checks do not cover a concrete failure mode.
  For a newly required regression test, first encode boundary and failure cases,
  run it against the existing implementation to establish that it fails, then
  change the implementation. Do not shape assertions around the new implementation.

- Unit assertions cover typed snapshot/event ordering, transport-clock bounds, stale
  metadata clearing, lyric boundaries, and nonuniform opaque background pixels.
- The explicit embedded real-output test starts fresh data and generated silent audio,
  then verifies scan, playback, lyrics, seek/pause, filter and queue mutations.
- Online fixtures must hold resolution, verify transport delivery and latest-only
  coalescing, reject stale success/error at commit, preserve the queue, and prove
  both successful retry and terminal second failure. No upstream test traffic.
- Artwork tests cover source geometry/byte rejection, normalized dimensions and
  BGRA/RGBA color+alpha preservation. Lyric tests compare cascade trajectories and
  seek results with full integration and retain sample allocation over settled frames.
  Thumbnail regressions cover physical pixel buckets at 100/125/200% DPI,
  saturated upgrade admission, stale completion rejection, retained fallback
  pixels and explicit retirement on replacement/retry/invalidation.
- UI evidence must exercise actual input and verify service state after actions.
  Direct `SendMessage(WM_KEYDOWN)` bypasses GPUI's Windows message-pump
  accelerator path. Scoped automation must queue keyboard messages through the
  pump (for example `PostMessage`), or use actual input. `WM_CHAR` typing is not
  an actual IME acceptance test.
- Capture `GetClientRect`, not outer window dimensions. `MoveWindow` controls
  outer bounds, so account for frame offsets when matching client sizes.
  Windows capture/controller processes must be DPI aware before querying
  coordinates. At 125%, multiply logical input coordinates by `GetDpiForWindow / 96`;
  preserve raw physical captures and explicitly record any CSS-size normalization.
- Native `SetWindowPos` must execute outside any App/Window update borrow.
  Windows reports WM_SIZE synchronously; calling it inside `defer_in` can still
  leave GPUI's viewport/layout stale. Schedule the mutation on the foreground
  executor, validate the owned WindowHandle, release that borrow, then call Win32.
  Verify actual HWND dimensions, native layout/hit targets and persisted geometry.
- Captionless popup creation needs an explicit saved content-origin restore after
  removing GPUI's implicit caption. Close/reopen must not accumulate border offsets.
  Overlay drags retain their original physical rectangle, clamp width400..10000,
  derive height from font size and coalesce placement persistence.
- Verify normal and startup-close lifecycle separately, including runtime joins and directory-lease release.
  The 2026-11-09 very-early close check timed out; the subsequent close after
  captured first layout succeeded. Do not erase that unverified boundary.

- P2 evidence must cover cancel rollback, remembered/unremembered custom close,
  system-close Hide despite remembered Quit, repeated second-instance restore,
  same-data primary restart, normal Quit and icon/window cleanup. Directed
  TaskbarCreated injection is not a real Explorer restart. Preserve that limit.
- Tray evidence uses actual owned window input and service effects plus reviewed
  root/submenu pixels. An HMENU functional baseline cannot establish parity with
  Next 1.2.0's Chromium menu. Keep dark/DPI/physical-tray gaps explicit.
- Run the vendored input suite with its published lockfile and required feature:
  `cargo test --manifest-path vendor/gpui-base/Cargo.toml --locked --lib --no-default-features --features test-support input::state::tests:: -- --test-threads=1`.
  A separate verified target directory may be used. New tests must prove an
  advancing drag before cancellation, retain text/selection/undo, and exercise
  hidden-without-blur, inactive, focus-restoration and Editor-menu paths.
  TestPlatform dispatches synthetic keys/mouse without activating TestWindow;
  caret interaction fixtures must explicitly activate and await the real test
  activation callback. Preserve their visible-state and timing assertions.

- Slider cancellation tests must send the actual cancellation/activation event,
  not call the cancellation helper first. Prove an advancing drag before the
  event, unchanged desired/revision after late input, then a successful fresh
  gesture. Test both track and thumb ownership. Accessibility tests must dispatch
  the registered action and assert terminal events, including no-op endpoints.
  Directed `WM_ACTIVATE/WA_INACTIVE` exercises the Windows observer but does not
  establish physical focus transfer. Retain foreground identity and distinguish
  service preview TTL rollback from immediate UI cancellation.

## 7. Wrong versus correct

Wrong: manually cancel the test state, send a late release, and conclude that
window deactivation or touch cancellation is wired correctly.

Correct: deliver the real lifecycle/input event to the component, verify its
terminal event and persisted service state, then prove a new gesture works.

Wrong: render a screenshot as native UI, or decode a large blurred SVG through
the icon supersampling path every frame.

Correct: build native elements using original assets; prepare artwork-only
backgrounds at bounded resolution and cache by dimensions/revision. Windows blur
and mask stay on the existing D3D11 device; CPU fallback rasterization stays off-thread.

Wrong: treat SPlayer-Next package version 1.2.1 in a local checkout as evidence about
the user's installed 1.2.0 interface.

Correct: inspect the installed application's actual window and preserve the
version/hash/capture identity in the migration record.

Wrong: `show_popup()?` followed immediately by closing when the GPUI active cache
is false. The queued activation callback then addresses a destroyed window.

Correct: arm from native success, validate current native foreground at activation
callbacks, and close through the current typed popup owner on real loss.

## Page-level empty and failure surfaces

- `surface::state(icon, content, failed, cx)` owns the full-content centered
  frame, 48px icon, 14px/20px text baseline, 12px icon gap, 8px body gap and
  560px maximum body width. Empty copy uses the current muted theme color.
  Failures use `theme::tokens::ERROR`.
- Route views own state selection, icon key, copy, hints and actions. Preserve
  page-specific actions inside `content`; the shared frame must not own account,
  loading, filtering, service or retry policy.
- Use the failure surface for a first-load error when no content rows exist.
  When rows remain visible, keep the local or paged error feedback with those
  rows. Present a given failure once in the main page content.
- Keep loading, signed-out, disabled, genuinely empty and no-match states distinguishable.
  Song filtering continues to use `surface::no_matching_songs`.
- Validate the route and settled state through the isolated native probe. Use
  local fixtures and block provider traffic when capturing failure states.

```rust
crate::surface::state(
    Some("assets.my_cloud"),
    div().child(error).child(retry_action),
    true,
    cx,
)
```

## Shared virtual lists and online playback preparation

- `PagedList::sync(rows, columns, height)` owns content shape and a real footer
  row. Never reserve a footer using `UniformList::pb`: that padding reduces its
  visible-row calculation and can leave uncovered pixels before the player bar.
  Use GPUI Kit `v_virtual_list` with explicit row sizes and a final 44px item.
  The former GPUI Pre 0.3.11 `ListState` cleared its size hints on initial/width-change
  layout. Pre 0.3.12 changes this path; keep the explicit-row-size contract until
  first-layout/footer/resize checks pass across the required DPI matrix. Do not
  call `measure_all` for large lists or add a deferred reseeding workaround.
- A rendered canvas samples the `VirtualListScrollHandle`, then defers a weak
  entity update. The observer belongs to the rendered tree, not to the handle;
  never store a closure capturing a handle in that same handle. Header collapse
  observes actual pixel offset, including scrollbar drags; artist album tabs
  explicitly request the compact heading. The sample includes the maximum scroll offset
  so viewport/content changes recheck pagination. Reset, layout changes, route
  activation and accepted favorites-page completion invalidate the sample; an
  unchanged frame does not schedule another update. Provider pages that add no
  visible identities still advance the raw offset and recheck the footer.
- `Client::begin_online_preparation() -> u64` starts a playback intent.
  `online_playback::resolve(&Client, &[u64], generation)` performs bounded serial
  URL resolution away from the transport worker and returns `None` if superseded.
  A failed resolution must leave the persistent queue unchanged.
- `Client::play_online` uses its resolver with one running HTTP request, one
  replaceable pending intent and a capacity-1 wake channel. A generation-checked
  result submits directly to the typed playback load service with autoplay,
  preserving the single-song persistent-queue behavior. On first load failure,
  `failed_source` requests fresh resolution and matching cache cleanup (see
  backend NCM contract); there is at most one retry. Shutdown stops the resolver
  and discards terminal replies that return after shutdown begins.
- `Command::PreparedOnline { generation, paths, append }` rechecks generation on
  dispatch. Replace and append use typed queue services with generation checks.
  Replace-and-play carries the requested start index through queue insertion, so
  repeated source paths keep distinct queue-entry identity.
  This is client intent ordering, not a rollback of an already committed mutation. Tests must distinguish prepare cancellation from in-flight commit.
- Playlist detail IDs are normalized/deduplicated, resolved in at most 200-ID
  batches and reordered to match the requested IDs. Do not enable play-all on
  just the initial partial track list. Provider offsets still count raw rows.
- `Playback::track_id: Option<TrackId>` replaced `ncm_song_id` and clears on new
  local/incomplete track metadata, just like title/album/cover. Views observe
  identity changes, not every position tick.
- A queued online row retains its occurrence `entry_id` and typed
  `QueueEntrySource`: `OnlinePending` or a resolved `Path`, both carrying the
  provider-qualified online identity. Read `track_id()` and `source.path()`;
  never infer pending state from an empty string or parse identity from a URL.
- A user-triggered filter clear calls `InputState::replace_all`, which emits
  `InputEvent::Change` and preserves Undo. `set_value` is a silent model reset;
  using it for a clear button leaves the query and visible rows stale.

## Persistent search and playback history

- Search history uses the native data directory under the embedded runtime.
  Read before the event loop; write off-thread through one coalescing writer.
  Normalize to at most 20 nonempty unique entries. Bound input file size to 64KiB,
  replace atomically, and drain pending edits on normal close. Report failures.
- `GET /domain/playback_history/tracks` limits distinct tracks after selecting
  latest start events. NCM song identity survives URL changes; seek/pause events
  must not crowd older tracks out of the response. The existing history retention
  policy still applies; these events are not cumulative listened time.
- History reads and clear mutations share a serial lane. A refresh cannot replace
  a queued clear, and an old read cannot publish after the clear completes. Clear
  failures preserve visible records. `playback_history_updated` refreshes active
  history views; cover/track notifications only invalidate presentation.
- Prepared queue playback keeps all displayed tracks in order, carries a start
  index, resolves NCM URLs before mutation, and checks current intent before
  committing. Cancellation/failure must preserve the prior queue.

## Resource ownership and invalidation

- Worker snapshots publish through `Updates` with one capacity-1 slot per
  subscriber. Publications coalesce; subscribe before the initial snapshot read.
  Views retain the receiving `Task` and use revision checks. Do not add perpetual
  per-view snapshot timers. Slow/disposed subscribers cannot block a publisher.
- Playback mutations submit directly to sumi-application's ordered control service.
  A bounded FIFO reply worker applies terminal tickets to the UI playback
  projection. The preload-waiting `Queue.next` ticket has a separate waiter so
  it cannot stall other playback replies. Auxiliary catalog/state/queue reads
  and track metadata reads have independent workers;
  each read lane has one running request and coalesced pending intent. Explicit
  Refresh requests force a state read. Typed domain revisions trigger recovery reads; there is no periodic state
  recovery poll. Metadata failures retry after 5s. Shutdown stops client command
  admission before closing `AppRuntime`, then wakes and joins workers; outstanding
  provider/artwork requests retain bounded timeouts.
- Clear lyrics/artwork immediately on identity change. Validate both identity
  and generation while holding the playback/track guards through publication.
  Lyrics and current artwork use separate bounded, coalescing read workers, both
  joined during shutdown. Slow lyric lookup or cancellation must not delay cover
  publication; lyric-only refresh must not restart the artwork read.
  Library/filter publication holds the pending-intent guard through commit and
  recomputes against a newer filter before publishing; never hold these locks
  across HTTP or decoding.
- Full player covers decode directly to `RenderImage`, bypassing GPUI's unbounded
  application asset cache. Own source, decoded pixels and one running decoder;
  coalesce replacements until that decoder returns. Call `App::drop_image` when
  pixels are replaced or their owner is released. Background scenes allow
  current+previous during a fade; retire superseded and expired scenes explicitly.
  On Windows, ordinary blur uses decoded pixels directly and the existing D3D11
  device: centered crop, two separable blur passes, opaque composition, then GPU
  copy into the normal image atlas. Output edge is at most 640; no GPU readback
  or second device. Preserve actual legacy sRGB saturation 1.0 (usvg clamps the
  declared SVG value 1.2). The optional fullscreen mask also stays on this device:
  centered crop, the legacy cubic sampling kernel in premultiplied space, and
  horizontal alpha stops produce a straight-alpha atlas image (edge <=2048).
  Windows scenes share decoded pixels and never encode PNG for these effects;
  non-Windows still uses the CPU SVG path on demand.
  Build descriptors synchronously when Windows decoded pixels are already ready;
  they contain no pixel processing and need no worker/UI round trip. Missing-art
  decoding and non-Windows SVG work stay off-thread. Start a fade-retirement timer
  only when there is a previous scene to retire.
  One source upload is shared by blur/mask for the same image ID. Keep one current
  blur kernel and one bounded working texture set per atlas; reuse matching sizes,
  replace changed sizes, and clear the working set when the last effect is removed
  or the device resets. No per-song working-texture map or unbounded pool.
  After full-player Presence exits, keep only the current song's completed scene
  for reopening; discard the previous fade scene. Changing artwork while closed,
  hiding the whole window, disabling the background, or releasing the owner clears
  the scenes and PNG. Dimensions/revision/layout changes invalidate reuse. One
  in-flight scene job remains coalesced; revision/key/visibility checks reject
  obsolete completion, and no new jobs start while the page is closed.
  Device reset clears generated atlas entries and rebuilds from retained source
  pixels. Probe statistics report output tile bytes and working texture bytes
  separately (excluding atlas padding/driver allocations); submission duration is
  CPU preparation/submission time, not GPU completion latency. Count uploads,
  working allocations and kernel builds to verify reuse independently of timings.
  A dropped `Arc<RenderImage>` alone does not release atlas allocations.
  When release can run during a window update/render, defer `App::drop_image`
  until that update finishes (or supply the current window explicitly); the
  active window is temporarily absent from `App.windows` during the update.
- Transfer incoming encoded bytes from the client into the player via `Arc<Vec<u8>>`; do not clone/hash the full
  input on the UI thread. The common raster decoder enforces source edge <=8192,
  pixels <=16*1024*1024 and decoder.total_bytes() <=64 MiB before DynamicImage
  allocation. Image Limits additionally constrain dimensions and best-effort
  decoder allocation (not total process/temporary memory). Normalize oriented
  foreground pixels to edge 2048 (<=16 MiB BGRA) and thumbnail pixels to edge 320.
  Background receives normalized foreground pixels (or their PNG for SVG), never
  original untrusted bytes. Palette extraction borrows normalized RGBA before the same
  buffer converts to BGRA; do not re-decode that PNG for palette sampling.
  Covers are static raster posters; unsupported/invalid sources
  use fallback art. Coalesce pending revisions behind the single decoder.
- Home chooses at most 50 distinct indices using `rand::seq::index::sample`.
  Do not allocate/shuffle every track then truncate: capacity survives truncation.
  Cache library `current_row` on media identity or accepted visible/library Arc
  changes, reset it when route/folder clears visible rows, and read it in render.
- Lyric Layout owns a moving-index set and reusable visible samples. Retarget
  activates trajectories; integration removes settled rows. Rebuild visible
  samples on motion/layout/seek changes only. Settled frames reuse the buffer.
  Transition visibility still scans all trajectories to preserve cascade order;
  do not claim total O(visible) motion or alter the reference delays to optimize it.
- Moving lyric rows share one `MotionFrame` per frame: native spring propagators,
  velocity tolerances and opacity factors depend on the same delta and style.
  A row whose delayed target changes within the frame integrates both time segments
  with the native spring. Do not reuse coefficients across different frame deltas
  or change cascade delays, settling tolerances or animation-frame demand.
- Keep the thin Shell uncached and cache Sidebar and route entities as siblings.
  In Pre 0.3.12, a dirty cached ancestor refreshes its entire subtree, including
  nested caches. A row hover must not rebuild the unrelated sidebar. Cached
  internal roots fill assigned bounds with `size_full`; flex-grow alone does
  not give percent-height descendants a definite height. Validate actual rows,
  scrollbars, footer and async data after cache reuse, not only headings.
  Sidebar owns playlist observation and a retained `TransitionState` shared
  with the header. Preference changes explicitly invalidate route owners.
- Configure cached player children in playback, preferences, theme and bounds
  callbacks, before drawing. Render-time `notify` cannot invalidate the current
  cached paint or guarantee a following frame. Test paused keyboard controls
  with the pointer idle. An actual parent visibility change detected during
  draw uses a deferred notification to schedule its next render.
- Paint-time dependency tracking in Pre 0.3.12 does not replace cached-owner
  invalidation. A canvas that reads a separate data entity must retain an
  observation such as `cx.observe(&data, |_, _, cx| cx.notify())` on the cached
  owner (store the returned `Subscription`). Notifying only the data entity can
  leave the owner's cached paint unchanged even though the window is notified.
  Validate plain/deferred paint after cache reuse and after a temporary entity
  is released. The upgrade task preserves both the stale-paint negative probe
  and the explicit-observer positive control; neither proves a general speedup.
- Keep native window chrome outside `Entity::cached` after upgrading to Pre 0.3.12:
  frame reset clears window-control hitboxes but cached paint does not replay
  them. `Desktop` renders the 64px `WindowHeader` uncached above the uncached Shell;
  shared sidebar expansion keeps their widths aligned without duplicate timers.
  Use `window_chrome::drag_region() -> Div` for caption/branding and the full
  player's 56px top strip. Windows needs `WindowControlArea::Drag` because its
  `start_window_move()` is a no-op; interactive children must occlude drag hits.
  Native input checks must verify HTCAPTION plus actual displacement after
  playback-only frames, resize and minimize/restore, and HTCLIENT on controls.
- `window_chrome::toggle_maximize(&mut Window)` owns maximize/restore behavior.
  Locked Windows GPUI `zoom_window()` only maximizes despite its toggle docs:
  use `ShowWindowAsync(SW_RESTORE)` when already maximized, with the live borrowed
  native handle, and log errors. Other cases use GPUI zoom. Test both header and
  full-player buttons as well as native caption double-click. Probe processes
  must be DPI aware and move the cursor before WM_NCHITTEST: GPUI's callback
  reads current mouse hits, not just the message's screen coordinates.
- Player clock tasks exist only while playing in a visible window. Windows
  visibility excludes minimized/hidden windows, but cannot detect full occlusion
  by another app. Quality lookup depends on media identity/library revision,
  never the clock. Immersive, crossfade and manual-lyric reset each own one task.
- Thumbnail workers check request identity before I/O and again before decode.
  Transient failure deadlines wake subscribers without UI polling. HTTP 404 is
  a successful missing result, retained until eviction or explicit invalidation;
  it neither retries on a timer nor upgrades for a larger consumer. Queue capacity,
  decoded retention and decode temporaries are separate resource budgets.
  Callers supply logical display size and the current window. Decode to 64px
  physical buckets after applying DPI, capped at the existing 320px ceiling;
  collection cards include hover zoom. One entry per image identity upgrades for
  larger consumers without discarding its visible pixels while loading. Reject
  superseded completions, retire replaced pixels through the owning window, and
  leave request identity unchanged when the bounded channel rejects an upgrade.
  Retry expiry also retires any retained fallback from a failed upgrade.
  The uncached `Desktop::render` drains retired thumbnails for every route;
  individual pages must not be responsible for the shared cache's GPU lifetime.
- Once the opaque full-player entrance settles, omit the fully covered bottom
  bar's contents while preserving its 80px layout slot. Also omit the covered
  shell/header, preserving the remaining layout space. Entry and exit draw the
  shell/header/bar normally. Validate restored controls, compact layout and fixed-time
  full-player pixels; window occlusion alone does not skip element construction.
  A visible active timed lyric explicitly requests native animation frames while
  playing, independently of the covered bar. Do not count an incidental drop to
  the 33ms transport timer as a karaoke rendering optimization. Paused or scrolled
  offscreen timed lyrics must not request this continuous highlight animation.
- Regression tests use local fixture endpoints to block catalog/artwork reads,
  assert Pause delivery before releasing them, and reject stale metadata/filter
  results. A filter is no longer a FIFO barrier for transport integration tests;
  use an observable transport command on the same lane.

- For library scans, observe terminal task status before fetching the final
  catalog, and retire the scan intent only after that fetch succeeds. A status
  read after a catalog read can otherwise miss the final committed rows.
- Root management uses the shared 480px Next modal, 16px folder glyphs, muted
  row backgrounds and a full-width 36px add action. The extra status line,
  scan menu and persisted startup/watch toggles are explicit product extensions.
  Folder selection enables multiple paths and reports each rejected directory
  without dropping valid siblings. Derive queued/running/cancel state from typed
  root/task identity; an already-canceled rerun must not hide its still-running
  predecessor's cancel action. Removal confirmation describes exclusive-member
  cascades and explicitly preserves disk files and overlapping-root members.
  WebDAV folder admission captures source_key plus path after successful browse;
  source/path invalidation clears old notices and admission eligibility.
  Read-only root refreshes do not disable mutation controls. A user action may
  supersede the pending UI read reply; accepted service mutations still retain
  their completion. Continuous scan progress must never starve Cancel/Rescan.

## Volume interaction

- The service accepts linear gain; Next displays the cube root of gain and
  commits the cube of the slider position. Wheel input changes displayed
  position by 0.05 and clamps before conversion. Keep this conversion in the
  slider module, not in the service or playback clock.
- Hover opens the volume popup immediately; leaving both trigger and content
  schedules one cancellable 100ms close. Clicking toggles mute and restores
  the last nonzero gain. Bar and full player share one component implementation.
- Popup opacity/6px vertical motion follows installed Next: 200ms
  cubic-bezier(0.16,1,0.3,1) entry, 150ms ease-in exit. Keep exit content
  mounted through Presence, respect reduced motion, and verify actual hover
  crossings, Escape, wheel and release commands against service state.

- GPUI supports only one on_hover listener per element; a second registration
  replaces the first in release and asserts in debug. ActionButton owns its
  button-state listener. Attach popup lifetime hover to a containing element,
  so press/ripple handling and popup scheduling retain separate ownership.

- Volume hover lifetime uses InputModalityIndependent listeners. The installed
  reference keeps its hovered popup visible after Escape; GPUI's default
  modality-aware hover otherwise treats keyboard input as a pointer exit.
  Keep trigger and content hover regions independent so event order cannot
  close the popup while the pointer crosses between them. Popup owns placement;
  the volume entity owns visibility, without a click-toggle Popover wrapper.
- Capture hover frames without AppActivate or foreground changes after input.
  Those operations can change input modality and invalidate the state under
  measurement. Record the client rectangle and reject minimized/occluded frames.

## Shared actions, presentation preferences and navigation

- `ActionButton` owns pointer state for circular and labeled actions, including
  stable hit boxes, 200ms standard hover/press and ripple origin. Use the shared
  component for primary/tonal/text actions; do not nest another hover listener.
  GPUI overflow masks are rectangular: circular ripple paint must intersect the
  scaled button circle explicitly, including clicks away from the center.
- `JsonStore<T>` owns bounded startup reads and one coalescing writer. Normal
  close drains the latest snapshot; writes replace atomically, errors surface
  to the UI, and serialization is bounded at 64 KiB. Search history normalizes
  independently; presentation values live in `Preferences`. Audio settings stay
  service-owned. Slider previews update local state; release persists once.
- Cached shell and player subscribe to presentation preference changes. A
  global mutation without invalidation can save successfully yet leave stale
  visuals. Native `set_reduce_motion` governs shared transition primitives.
- Route fade retains the displayed route during its 100ms CSS-ease exit, then
  configures the latest requested route and enters over 150ms. Rapid navigation
  replaces the pending destination. Reduced motion commits immediately.
- `Route::page()` is the exhaustive content-page mapping used by Shell activation,
  rendering and probes. `Route::sidebar_selection()` derives the selected
  navigation item or playlist identity. Shell and Sidebar share one `Entity<History>`;
  Sidebar derives its selection directly from that authority. `displayed_route`
  is only the route-fade snapshot. Page activation is an exhaustive lifecycle
  projection, not another writable route. Keep playlist identity qualified as
  local or online.

### Shared application dispatch (2026-11-14)

1. **Scope / trigger:** keyboard, player buttons, desktop lyric transport and
   subsequent tray/media/global inputs in `apps/desktop-gpui`.
2. **Signatures:** `actions::dispatch(Action, &mut App)` is the shared entry;
   `Action::Shortcut(shortcuts::Action)` preserves all 15 persisted binding keys.
   `actions::Controller` owns the client/main handle and weak Shell/Player/Settings
   entities. Initialize it before `desktop_lyrics::init(&mut App)`.
3. **Contracts:** a window-owning callback uses `cx.defer` before dispatching a
   view action. The dispatcher obtains `&mut Window` through the main handle;
   do not retain a second shortcut executor on PlayerView. Keep key-repeat and
   text/dialog exclusion at the keyboard source. Transport buttons send relative
   `TogglePlay`, `CycleRepeat`, `ToggleShuffle`; the service computes their targets.
   Only seek and volume use the shared projected playback clock/gain.
4. **Validation / errors:** a missing main window logs the failed action; weak
   entities cannot retain closed views. Preserve bounded client admission and
   playback reply scopes. Hidden-window update, physical Ctrl+comma, Ctrl+Escape
   system interception and focus fallback remain separate runtime gates.
5. **Cases:** good: two repeat inputs received before any repaint advance twice.
   Base: a deferred Queue action reaches the main window and preserves focus.
   Bad: two handlers compute `Repeat(All)` from the same rendered Off snapshot.
6. **Tests:** retain binding persistence/conflict tests; assert stale UI state
   produces relative commands and seek/gain bounds remain intact. Run the
   service's `relative_controls_resolve_after_prior_queued_mutations` regression,
   the explicit real-output integration and owned native keyboard checks.
7. **Wrong / correct:** wrong: `playing ? Pause : Play` inside a button callback.
   Correct: dispatch `Shortcut(TogglePlay)` and let the ordered service resolve it.

## Lyrics, queue and statistics presentation

- Normalize displayed lyric whitespace without changing the service snapshot.
  Split CJK words into timed display atoms using UTF-16 non-whitespace lengths;
  whitespace contributes no duration. Shape the paragraph once and draw each
  glyph once with sampled alpha; overlapping dim/bright layers alter color.
- Settings sliders share hit testing, mark clicks, disabled semantics and
  preview/release persistence. Presets own coherent parameter updates; no
  separate per-slider persistence loops. Their track, fill and thumb use
  `value_slider::primitive`; retain the settings-specific endpoint inset and
  marks, tooltip, disabled opacity and callbacks in the settings wrapper.
- Queue uses explicit virtual spacer rows. Compact and full variants share row
  interaction ownership; compact selection/confirmed clear closes its popup.
- Queue order is projected by stable `entry_id`; the view consumes the committed
  queue snapshot and keeps no speculative shadow order. Context-menu and drag
  actions dispatch typed queue commands, then render the subscribed committed
  projection.
- Queue drag payloads carry the source view entity and `entry_id`. Compute the
  target gap from fixed row height, scroll offset, and the full-player leading
  spacer; emit `Before(anchor)` or `End`, and treat either adjacent source gap as
  a no-op. Compact and full panels share the same drop surface and `AutoScroll`.
  `queue::drag::State` owns the session's identity, gap, bounds and AutoScroll.
  Finishing, closing or changing panel mode clears the session and drag position;
  a drop must match the recorded entry. `queue::view` and `queue::row` construct
  the panel and rows while QueueView coordinates committed state and commands.
- Playback ticks must not clone or scan all queue rows. Queue row identity/status
  changes use the queue projection; a single-row committed mutation may use a
  revision-checked sparse delta, with a full read as the stale-revision fallback.
- Native acceptance for reordering must verify the context-menu and drop paths
  commit through the same service, the compact backdrop stays open during a
  drag, and a 10,000-row queue remains responsive. Source-level behavior alone
  is not visual or frame-time evidence.
- Statistics reads measured history through its own bounded LatestRequest lane.
  Catalog/cover invalidation updates presentation; cover events must not issue
  history service queries. Aggregate groups before limiting top results.
- Chart shapes are native paths. Empty state, nonempty state, responsive rules
  and motion need separate evidence. File extension is not audio codec: stats
  consumes the optional codec field populated by header probing during scanning.
- For owned Windows validation, PrintWindow with client-only/full-content flags
  captures without foreground changes or desktop occlusion. A windowsHide child
  may create a hidden main window: explicitly show the owned titled window.
  Resize asynchronously and wait for layout before recording GetClientRect;
  the immediate result of SetWindowPos can still describe the old size.

## Current resource review contracts

- The UI crate routes remote artwork through `AppServices::assets().remote_cover`.
  The application service accepts credential-free HTTP(S) URLs resolving only
  to public addresses, follows no redirects, applies a 12-second request timeout,
  and caps response bodies at 16 MiB. Download metadata applies the NCM CDN
  destination policy and its stricter 5 MiB embedded-cover limit before use.
- Within a window update, pass `Some(window)` to `App::drop_image`; that current
  window is temporarily absent from the App window table. App-only entity release
  retains `None`. QR replacement and close must retire the old image explicitly.
- `player::lyric_text::Cache` belongs to the lyric Layout and retains only the
  active line's geometry. Invalidate on lyric/layout/font/scale changes. Clock,
  color and opacity are sampled paint inputs. Index glyph associations by byte
  range; preserve visual-order lookup semantics for RTL and ligatures. The
  underlying GPUI shaping cache already exists; this is not per-frame rasterization.
- Lyric display normalization consumes the fetched vector on the lyric read worker
  before publication. Player and sliders share that Arc. Do not retain a second
  raw lyric tree or normalize while holding the UI's lyrics mutex.
- Quantize only the sampled lyric paint scale to 1/2048, preserving exact settled
  0.97 and 1.0. Springs and timing stay analytic. Relative error <=1/4096; tests
  bound identities across 100,000 samples. GPUI keys glyph caches by exact f32
  font size: unbounded float samples grow both raster-bound and atlas caches.
- Statistics derives LibrarySummary on its own one-running/one-pending lane,
  only when the accepted library Arc changes. Duration and codec histogram never
  scan the catalog in render. Normalize codec strings once per distinct spelling;
  full kind/count/lossless totals are independent of the top-four displayed slice.
- Queue render must not search the full queue to prepare Locate. Search at the
  click/open boundary; retain the full-player spacer offset.
- A sidebar nav hover and its tooltip use distinct elements: GPUI has one hover
  listener slot per element (second registration asserts in debug).
- Subscription detail reads capture the projection revision at launch. A confirmed
  write advances that revision and overrides an older read for the same collection.
  Fresh reads retain their value; unrelated collection writes cannot leak state.
- Custom ActionButton ripples check live reduced motion at creation and sampling;
  clear a running ripple when disabled/reduced motion changes. Do not request its
  decorative animation frames after it is disabled.

Resource validation records binary/source hashes, visible client size/DPI, normal
versus stress lyric shape, CPU seconds/wall seconds, RSS and private bytes. On
Windows use QueryWorkingSet for resident-page categories; psutil memory_maps
reports mapped region sizes, not per-region resident bytes. Reject RSS comparisons
under concurrent build memory pressure. Never trim the working set for acceptance.
Report private working set (QueryWorkingSet Shared=0) alongside RSS and Private
Bytes; MEM_PRIVATE region type is a different classification. Shared=1 marks
shareable pages, not multiple current users. Do not relabel Windows estimates as
precise PSS or substitute private working set for an existing RSS target.

Native visual `Inspect` is read-only: it must not dismiss player tools or change
focus before a capture. Probe actions that actually navigate or open surfaces own
their dismissal policy; they do not inherit the user-action dispatch side effects.

CPU savings require a separate smoothness check: distinguish CPU layout/paint
duration, application Present interval, displayed interval and input-to-visible
latency. Record p50/p95/p99, frame counts, actual refresh rate and active-animation
windows. Intentional idle/minimized frames are not dropped frames. Event handler
microseconds do not measure end-to-end input latency. Framework benchmarks without
matching versions/hardware/workloads do not establish application acceptance.
GPU batches are not glyph API call counts; GPU memory is separate from UI RSS.


## Collection rendering and projection contracts (2026-11-10)

### Scope and signatures

Applies to sidebar/picker, liked/cloud lists and retained local route entities.
`track_filter::TrackFilter::configure(Arc<SearchIndex>, &str, &mut Context<Self>)`
accepts source identity and normalized query as one intent. Its `Changed` event
publishes `Arc<Vec<usize>>`; `SearchIndex::remap` maps one normalized provider page
to destination indices after deduplication. `Selection::toggle_visible` updates
the cached visible count, while `all_visible(visible_len)` is constant-time.

### Ownership and scheduling

- Sidebar uses one `v_virtual_list` scroll surface, including its fixed navigation
  block and variable heading rows. Cache row geometry by data/layout changes.
  The measurement row is navigation, with no artwork admission. Picker uses
  `uniform_list`, with its fixed-height create action as the measurement row.
  Request covers only from realized playlist rows and only when enabled.
- Artwork completion notifies its consumer entities. Do not call
  `refresh_windows()` for COVERS: it sets GPUI's global refreshing flag and skips
  `Entity::cached`. Desktop owns a retained COVERS task to wake its uncached render
  and drain retired atlas images even when no page consumes them.
- Normalize liked local/provider and cloud page text on a background executor
  when data changes. Share immutable normalized pages; do not lowercase all
  metadata from InputEvent. Use one running plus one replaceable pending filter;
  stale queries/sources cannot publish. Replace source and query together. Clear
  old indices immediately on replacement before interpreting a new catalog.
- Local liked membership/index derivation also uses a bounded worker lane.
  Retain selection by checking only selected borrowed identities against existing
  membership indexes. Recount visible selection only when the accepted projection
  changes; empty selection skips the scan. Bulk action ID allocation belongs to
  that action, never to toolbar render.
- Cache local playlist duration on accepted detail/library change and online
  duration at parsing/page acceptance. Render reads the cached scalar.
- Home/Statistics release their library Arc on deactivation. Statistics invalidates
  pending derivations without claiming that already running CPU work is cancelled.
  Library deactivation releases Catalog, playlist and derived folder state and
  invalidates playlist reads; inactive subscriptions skip synchronization. Same-route
  reentry must reacquire data even if the route key itself did not change.
- Cloud finishes the current page when hidden, then stops. Activation resumes when
  `more && error.is_none()`; `load_more` still enforces user/loading/mutation gates.
  Footer distinguishes pending pages, loading, error and exhaustion.
- A collapsed playlist tooltip owns a containing element; its hover listener must
  not replace the row's hover listener.

### Validation and error matrix

| Boundary | Required behavior |
| --- | --- |
| Covers disabled, 192 playlists | Zero playlist artwork requests, including scrolling |
| Covers enabled, oversized collection | Visible rows only; request count settles at rest |
| Picker scroll to final row | Correct playlist identity and original selected track IDs |
| Rapid query/source replacement | Only latest generation publishes destination indices |
| Duplicate provider row | Raw offset advances; normalized index maps only accepted rows |
| Hidden cloud page completion | No automatic next page until reactivated |
| Failed cloud page | Preserve error; explicit retry is required |
| Hidden library/summary | Drop retained snapshot ownership; reject invalidated result |

### Cases and regression assertions

Good: 192 hidden sidebar covers cause 0 requests; visible covers settle after
loading; source replacement clears indices while pending work is coalesced.
Base: empty index/selection returns empty rows and unchecked select-all without
allocating all available IDs. Bad: a render loop calls `covers.get` for every
playlist, or builds `visible_ids()` merely to derive the checkbox state.

Tests: sidebar layout covers normal/collapsed geometry and hidden favorites;
SearchIndex tests cover page sharing, Unicode/case, dedup remapping and stale
source/query requests; Selection tests cover reorder/removal/filter-visible counts.
Native fixtures cover fixed 1280x800 logical bounds, settled DPI, hidden/enabled
covers, collapsed hover, final picker identity, liked playback after filtering and
cloud pause/reentry. Record source/binary hashes, screenshots and normal exits.
These request/functional checks do not establish CPU, RSS, GPU or frame-time budgets.

Wrong: `all = visible_ids().iter().all(...)` in every render, plus per-query
`selection.retain(all_catalog_ids.collect())`. Correct: cached visible selection
count, borrowed selected-ID membership checks on source change, and shared
background projections on query change.

## Playback snapshot ownership and cancellation

Applies to `actions.rs`, `service_adapter::state`, `service_adapter::reads`, `model` and playback
views. `Client::state` is the one owner of the published playback, catalog, lyric
and artwork projections. The read service is the only playback snapshot writer.
Playback events and successful command completions invalidate its read, and
`Playback::apply_snapshot` accepts the resulting service snapshot as a whole.

- Do not maintain client-side per-domain mutex mirrors, per-field playback reply
  merges, event-applied playback mutations, or a local seek target. Command tickets
  report failures; successful results request a fresh service snapshot. The
  service `seek_revision` remains the identity of an accepted seek for timed UI.
- Publish a new immutable root snapshot and retain large payloads through `Arc`.
  UI entities keep shared projections and subscribe to the relevant update masks.
  An unchanged service snapshot does not publish a playback update. Typed domain
  revisions invalidate reads; playback has no periodic recovery poll.
- `PlayerView` owns the root needed for shell, artwork and quality presentation.
  Transport, heading, volume and timed leaves observe their own state. Playback
  invalidation does not fan out through `sync_controls`; the parent configures
  child presentation only when layout, theme or artwork palette changes. Lyrics
  updates belong to the lyric entity and do not redraw the player shell.
- Subscribe before initial reads. Select cancellation alongside domain changes
  and playback events; shutdown must wake and join an idle subscriber. Broadcast
  lag refreshes typed playback and queue snapshots.
- Download and cloud-upload progress use service change subscriptions while their
  progress surfaces are active. Service progress notifications are throttled to
  200 ms and publish the final byte count immediately. QR login status keeps its
  one-second provider poll. The locked Windows lyric overlay keeps its 150 ms
  cursor sampling until window release.
- Download settings and job changes invalidate independent reads. A settings
  owner primes both projections once; thereafter a settings revision reads only
  settings and a downloads revision reads only active/completed jobs. Pending
  domain bits coalesce invalidations during a read. The active page refreshes its
  paged result on activation or a downloads revision, and visible progress cells
  subscribe to one job's service progress directly.
- Subscriber registry poison is visible; recovery is limited to its independent
  sender/mask entries. Do not extend this policy to partially mutated playback
  or runtime ownership state.
- `PlaybackSnapshot` carries `sumi_application::player::RepeatMode` and `ShuffleMode`
  directly. Their serialized values remain `off/all/one` and `off/on`; heartbeat
  is the separate `heartbeat` boolean and never a shuffle mode. GPUI presentation
  exhaustively maps the service enums without an unreachable Unknown state. Bar/full
  controls, keyboard shortcuts and desktop lyric transport dispatch typed relative
  actions; never derive an absolute target from those presentation modes. Heartbeat
  has its own label/icon; the service shuffle toggle disables it on activation.
- Recent-like controls use the same stable history track ID as their TrackRow;
  commands capture provider/media identity, never a visible index. Seek bars
  receive their concrete slider entity; element-ID spelling cannot select behavior.

| Boundary | Required assertion |
| --- | --- |
| Reordered command completion and playback event | Latest service snapshot remains authoritative |
| Idle subscription during close | Cancellation wakes event thread; join and normal process exit |
| Shutdown during runtime startup | Readiness/owner joined; acquired resources released |
| Repeat off → all → one → off | Correct label, active state, one marker and request mode |
| External heartbeat/one recovery | Native next action derives from recovered mode |
| Filter/reorder while like is held | Completion and button state stay with original identity |

Good: establish subscriber readiness before cancelling and verify its joined
exit. Base: shutdown before readiness also succeeds. Bad: dropping a sender is
treated as proof that every worker terminated. Keep typed-service barrier and
actual embedded close regressions; HTTP/WS checks belong to the optional adapter.
Font choices intentionally retain one shared names Arc plus bounded-per-font
field indices; do not claim a leak from the nine Arc owners. Measure capacities
and native reopen behavior before introducing release timers or generations.

## Desktop lyric cadence and online reactivation (2026-11-10)

### Scope and signatures

Applies to `desktop_lyrics`, `SearchView` and `OnlineView`.
`Projection::sync(&Playback, &Lyrics, f64, &DesktopLyric) -> &[Item]` retains the
current/next normalized lines. `Stage::render` returns `(Div, Wake)`;
`Wake::{Idle, At(f64), Frame}` expresses playback-time deadlines or wall-time
animation. The service `Playback::seek_revision` identifies accepted explicit
seek events. Position snapshots update the shared playback clock projection.

### Ownership and scheduling contracts

- Project only when source Arc/track, relevant metadata/layout or active index
  changes. `Item` owns `Rc<LyricLine>`; promotion shares the former next line.
  Stage retains geometry by line identity and canvas captures shallow clones.
  Ordinary frames must not allocate/copy String or Vec<Word> projection data.
- Continuous frames are for unsettled transitions, active karaoke sweeps and
  moving overflow only. Merge mapped word intervals once when shaping; binary
  search their timeline during paint. Quiet gaps and line boundaries own one
  cancellable wake. Suppress unreachable deadlines at/after playback duration.
  Pause/source/visibility changes must not leave a recurring animation task.
- Keep the Windows overlay's 150 ms cursor task until window release. Locked
  native windows bypass pointer dispatch, and the current GPUI backend can omit
  the visible notification after native hide/show. Cancelling this task on the
  hidden notification strands the unlock target. Non-Windows installs no cursor
  task. Visibility-based suspension needs a native regression with the body
  transparent before hiding and the unlock target interactive after showing.
  A test that leaves the target interactive before hiding is insufficient.
- Use the same preroll/overflow ranges for paint and scheduling. A timer must
  wake at line boundaries even without position notifications. Compare old/new
  playback clocks at one instant; a long interval between renders is not a seek.
  Explicit seeks, including sub-0.5-second seeks, reset overflow activation.
- Online/Search subscriptions compare online likes revision in addition to cover
  revision and current-song identity. Successful likes must repaint their entity
  without needing hover, artwork completion or a global window refresh.
- Online playlist entry and accepted page completion use the same resume method.
  Resume only when active and error-free; `load_more` also enforces active,
  loading and more. A hidden in-flight page can finish, but cannot start another.
  Returning resumes at the saved cursor even when the footer is offscreen.
  Failures retain explicit retry; route generations still reject stale results.

### Validation and error matrix

| Condition | Required behavior |
| --- | --- |
| Empty lyrics or static short line | No self-sustaining animation frames |
| No position events during quiet playback | Next line/word/scroll boundary still wakes |
| Overlapping/out-of-order word times | Merge ranges; no perpetual gap animation |
| Next row becomes current | Shared line identity and reusable shaped geometry |
| Same index with replaced lyrics | New text/timing replaces old projection |
| Small explicit seek | Reset scroll; ordinary pause/clock updates do not |
| Delayed like/unlike, mouse elsewhere | Confirmed icon changes without extra input |
| Hidden initial/page completion, 450-row playlist | Return loads remaining 200/50 batches |
| Failed page followed by reentry | No automatic retry loop |

### Cases and required assertions

Good: static overlay sleeps until one deadline; timed words redraw only while
their paint changes. Base: no source shows stable title/artist placeholders.
Bad: `if playback.playing { request_animation_frame() }` plus `line.clone()`
inside every render. Correct: borrowed retained projection, shared immutable
paint data, and one merged visual deadline.

Unit assertions cover source replacement, paint-only preference changes, row
promotion, leading/gapped/exact lyric boundaries, backward lookup, merged word
intervals, overflow hold/end and explicit seek identity. Native regressions hold
provider replies while hidden, delay like/unlike beyond ripple/hover, and disable
position events to prove that lyric deadlines work independently. Count render
calls and allocation traffic separately; neither proves Present/RSS acceptance.

## Anchored popup geometry

Context/dropdown menus share one window-owned `menu::Host`, mounted by a base
RootPlugin. Rows create neither menu entities nor focus handles. The immutable
menu tree supports recursive surfaces; `Positioner::tracked_side_bounds` records
actual submenu anchors and flips at viewport edges. Close the previous menu and
release its entity borrow before deferred callbacks run, so callbacks can open
another menu. A second press on the open dropdown trigger prevents default focus
transfer before click; the click then closes the same host. Host changes refresh
the owning window because trigger styling lives outside the host entity.

Use `Popup::flip()` when a selector should prefer the opposite side if it runs
out of space. The positioner uses measured content and current trigger bounds.
For that popup, use `on_position` to capture the trigger bounds for dismissal.
An outside mouse-down on the trigger leaves the open state to the trigger click.
Verify toggle and flip with real-window input where a scenario covers them.

## Typed reads and reusable filtering

- Obtain library/queue snapshots directly from typed application services.
  Project on read workers and share retained collections with `Arc`; do not
  serialize internal snapshots to JSON or recreate response envelopes.
- Retain `LibraryCatalogRecord`, `LibraryTrackSummaryRecord` and
  `QueueEntryRecord` through the UI catalog. Local catalog keys, queue entry
  IDs, selection and service commands use the service's signed integer domain.
  GPUI keyed elements preserve those 64-bit identities at the widget boundary.
  Queue display order is derived from `shuffle_index.unwrap_or(position_index)`,
  while provider track identity remains the provider-qualified `TrackId`.
  `QueueEntryRecord.source` already contains decoded access identity and provider
  metadata; native projections do not interpret storage strings or parse JSON.
- The read service owns the initial catalog loading transition. Publish loading
  before the first projection, then clear it on success, unchanged snapshots,
  or failure. Refreshes after an accepted snapshot retain the current view
  without re-entering the initial loading state.
- Domain revisions coalesce queue/library refresh requests. Keep catalog
  projection and filtering off the UI thread; a failed read never replaces
  the last accepted snapshot with empty data.
- Recent history builds normalized text on its read worker and filters using
  the same coalesced TrackFilter as other pages. Keep its all-words semantics.
  Local playlists share the library search pages and carry only their ordered
  indices; query changes run off-thread and retain playlist order. Replacement
  source/query results must never index an obsolete catalog. Inactive local
  routes release their filter source; Recent stores at most the API's 1000 rows.
- Online visible indices retain the TrackFilter Arc directly. Liked online rows
  use an immutable shared vector of shared entries: ID deltas fetch only missing
  metadata and reuse existing entries when reordered. Clone owned entries only
  at command boundaries that require them, not when scheduling a refresh.
- Recent quality lookup uses the existing `media_indices`, and current-row
  lookup runs on accepted visible/playback changes rather than in render.
- Full-player spectrum reads the shared `PlaybackMonitor` directly, not playback
  invalidations or WebSocket frames. Keep its fixed-buffer `Spectrum` entity gated
  by the full-player visibility, native window visibility, playing state, opt-in
  preference and reduced-motion setting; sample at no more than 60 Hz. A child
  notification may rebuild the uncached player shell, so keep `FullVisuals`
  independently cached and draw bars in one allocation-free custom element.
  Paused playback freezes the last frame without continuing monitor reads. The
  worker may retain its demand flag while paused because no audio batch arrives to
  clear it; it performs no spectrum work until playback resumes.

- Native Windows ICU imports use the system ABI (`icuuc.dll!u_strlen`). Runtime
  staging treats Windows ICU as an OS dependency, just like DWrite/DXGI. Never
  copy an unrelated PATH tool's version-suffixed ICU beside the executable:
  that shadows System32 and causes STATUS_ENTRYPOINT_NOT_FOUND before a window
  exists. Validate native startup after staging, not just PE dependency names.
- Player owns a persistent focus target in both bar/full layouts. All queue
  close paths restore that target; leaving focus on a hidden overlay breaks
  the following shortcuts. Native checks chain queue close -> player open ->
  Escape -> reopen without a pointer click to restore focus.

## Local lyric repositories (2026-11-21)

`Preferences.local_lyrics` persists the disabled-by-default enable flag and at most
`assets::MAX_LOCAL_LYRIC_DIRECTORIES` directories. Normalize/deduplicate at the
preference boundary without filesystem work. `Scope::LyricLibrary` has its own
revision; only Desktop binds it to `Client::configure_lyrics`. It does not rebuild
the theme or recreate player views. The existing worker owns one shared result
for both lyric surfaces. Explicit refresh cancels only lyrics, including stale
errors, and retains artwork generation/Arc. Do not route repository edits through
`tags_changed`. Account notifications invalidate only lyrics whose retained
`LyricsRequestControl` captured an obsolete NCM account. Local/embedded/cache and
QQ/Kugou lyrics, artwork bytes and track generation remain valid.
Comment pages use `AppServices::comments()`; closing/changing source/replacing
a pending page cancels the old read, with generation checks retained. An accepted
like mutation continues even if its dialog closes.

The 480 px repository modal uses shared Presentation/ActionButton/theme colors,
16 px folder glyphs, 14/12 px name/path text, bounded scroll and an owned folder
picker task. English/Chinese labels remain stable localization keys. The existing
full-player format badge participates in its visual cache key; known TTML/LRC/etc.
formats derive once from the service source. A repository is not a new source
badge. Native probe `lyrics` reads the actual published native snapshot and reports
its format/revision and artwork revision, without starting an independent read.

## Structural remediation

When fixing a reported GPUI defect or structural smell, verify the current code
and identify the responsible state or control-flow boundary before editing. If
duplicated ownership or repeated logic causes the issue, consolidate that
ownership or shared entry point instead of accumulating local guards,
compatibility branches, or wrappers. Keep the refactor bounded by the verified
responsibility, preserve existing caller behavior unless the requested outcome
changes it, and update this contract when a confirmed fix changes an invariant.

Each settings category owns its `Setting` descriptors: stable key, description,
parent/visibility and availability. UI rows refer to those descriptors; search
reads them directly without calling page builders. Dynamic descriptions are
read-only functions owned by the relevant category. There is no metadata-only
render mode or hidden `Rc<Cell<bool>>` context. Build controls and synchronize
their state only for the selected page. The search index owns normalization and
locale refresh; live description/availability changes invalidate its rows.

Appearance and download pages compose private section builders. DownloadPage is
an ephemeral build context, not another retained settings owner. Lyrics similarly
sample one ephemeral Frame, prepare the retained layout, and build visible lines;
this split must preserve layout caches, reusable sample storage and wake merging.
Native probe commands use an exhaustive typed dispatcher with named handlers for
multi-step operations; they retain the existing probe protocol.

Settings cache inspection and file clearing belong to `cache::Usage`, including
the operation receipt, raw service snapshot and confirmation. While a clear
confirmation is pending, refresh must not occupy its operation slot. Closing
Settings dismisses the confirmation but retains an accepted operation through
completion. Mount the confirmation at the Settings root so changing categories
cannot detach a pending decision with the usage card. Online cache budget edits
remain part of `OnlineSettings`; cache-directory changes use restart maintenance.
See the [cache lifecycle evidence](../../research/11-24-gpui-structural-audit/validation/settings-cache-followup/README.md).


## Shared ownership after the structural audit (2026-11-25)

`service_config.rs` owns confirmed service-setting lanes for Settings and Player;
`track_menu.rs` owns immutable menu contexts, action sections and clipboard
values. `recognition.rs` uses `AppServices::recognition().begin_capture` and
`recognize`; it owns dialog generation, focus and progress presentation, while
the [recognition service](../backend/application-services.md#recognition-lifecycle)
owns capture, fingerprinting, matching and cancellation. `lyric_timing.rs` and
`lyric_content::word_spans` share normalized timing and UTF-8 ranges between
lyric surfaces; each surface still owns its layout and paint geometry.

Playback failures enter `feedback::Inbox`, a FIFO with 32 retained messages and
an overflow summary, independently of playback snapshots. Successful playback
cannot acknowledge these failures. The main Notice stops consuming and cancels
its expiry timer while hidden, then resumes on visibility. Generic local UI
notices still use `feedback::show`.

NativeOwner alone holds the desired taskbar cover key. Its decode lane retains
one actual running synchronous job until completion and one replaceable pending
intent. The callback cache owns accepted pixels and lazily creates bounded DIBs;
publish pixels and release the RefCell borrow before invoking DWM. Read
WM_DWMSENDICONICTHUMBNAIL dimensions from lParam. Failure clears/disables the
preview; a new key can start a fresh request.

The service metadata `Field` enum owns field identity, numeric limits and text
limits used by native editing and tag read/write validation. UI batch/candidate
budgets additionally bound unsubmitted drafts. Settings font bindings carry
labels, groups and their persisted field with the editor; preference invalidation
uses exhaustive Scope matches rather than a parallel positional Boolean table.

The 189 finding dispositions and the native/check evidence are recorded in the
[structural audit](../../research/11-24-gpui-structural-audit.md). Retained designs
are explicit decisions, not unimplemented promises or inferred owner approvals.
