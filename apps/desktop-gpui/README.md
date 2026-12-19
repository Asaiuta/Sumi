# Native desktop

The sole desktop application, implemented in Rust/GPUI. On 2026-11-09 the owner
explicitly retired the Tauri/SolidJS application without compatibility or old-data
migration requirements. Pending native features and visual gates remain open;
retirement does not claim functional or visual equivalence.

The user-selected installed SPlayer-Next 1.2.0 remains the visual reference.
The shared Rust application services remain the functional authority; historical frontend
behavior can be inspected in local Git history. See [coverage](reference/coverage.json)
for outstanding routes and surfaces.

The native application currently implements the main shell, a virtual local
library with background filtering, directory scanning and file opening, queue
playback, transport controls, volume, repeat/shuffle, cover loading, a full-player
surface and local lyric display. Local artist/album grids, detail pages and the
folder tree use actual catalog data with shared thumbnail resources and typed
navigation history. The queue drawer supports virtual scrolling,
play, remove, clear, locate-current, backdrop dismissal and Escape. Global search
includes persistent history, hot words, suggestions, NCM song/album/artist/playlist
results and native collection details. Playback history reads distinct recent
tracks from the service, supports filtering, queue playback and confirmed clearing;
NCM tracks resolve a fresh URL before queue replacement. Unported destinations are not implemented as
mock pages. Their navigation and related controls remain inactive.

## Settings coverage

On Windows x64, **About → Software updates** offers manual checks, a startup
check toggle, and a choice of Stable, Preview, or Follow installed build.
Preview includes stable releases. Packaged builds check GitHub at startup by
default. When a manual or startup check finds a newer compatible installer,
Sumi opens a dialog with release details, a Later button, and a link to GitHub.
The scrollable release notes format Markdown headings, lists and emphasis.
Link labels, URLs and image descriptions appear as text.
Use the header update icon or About to reopen the dialog. Development builds
start with automatic checks off and show the latest published installer for the
selected channel without comparing it with the local source build.

In the full player, artist and album links open their detail pages and collapse
the player. Track badges show the provider, confirmed quality when available,
and the active lyric format. The quality badge opens Output Information.

General offers a main-window render-rate and process-memory overlay. Playback
settings can restore the current queue entry at its last clean-exit position
and start playback automatically. The two playback options default to off.
Local & Cache includes size limits and confirmed clearing for the Apple Music
animated-cover disk cache.

Select Fluid under Appearance → Player Background to reveal the rendering engine,
flow speed, render scale, frame rate, and freeze-on-pause settings. Mesh Gradient
also offers a bass-driven beat pulse. Freeze on Pause is on by default. The
full-player background uses the current cover and stops animating when the player
is closed, the window is hidden, or reduced motion is enabled.

Search settings by an option name, a group such as “Taskbar lyrics”, or a status such as “Beta”. Uniform read-only groups display their status at the section title. Mixed groups mark the affected options. Auto-immersive mode starts enabled and NetEase scrobbling starts disabled on a fresh profile.

Appearance offers Fade, Slide and Zoom page transitions. Shared element transitions
animate the cover and crossfade the view when opening or closing Classic and AM
Style full-player layouts with artwork. When switching between any of the four
layouts in the full player, the cover moves and resizes where both layouts show
it. It fades when entering or leaving Fullscreen Lyrics. Pages such as search
and collection details show a spinner while waiting for initial results.
Collection details, Daily, Liked, Cloud and History fade in the new content
state. Cover cards and detail headers blend newly loaded artwork over its
placeholder. Reduce Motion settles transitions immediately and keeps the
loading indicator static.

Hover over the middle of the sidebar's right edge to fade in the collapse or expand handle in a wide window. Keyboard focus also reveals it. The handle fades out when the pointer or keyboard focus leaves. Narrow windows collapse automatically and remember the wide-window choice. In the expanded sidebar, the plus button at the right of My Playlists opens the playlist creation dialog. Choose Customize Sidebar from the sidebar context menu to open its editor.

Open the layout picker in the full-player toolbar and select one of four preview cards. Fullscreen Lyrics keeps transport visible when the queue replaces lyrics. AM Style places playback and volume controls beneath the artwork. Settings shows the cover/lyrics ratio and automatic cover centering in Classic mode. Click a time label in the playback bar or full player to cycle the time display. Use the playback bar or system tray to toggle desktop lyrics and the floating window's toolbar to lock or unlock it.

Playback settings provide an optional sequential track fade-in/fade-out with a 50–500 ms duration, including pause and stop. Track Transitions offers a separate, default-off 500 ms crossfade for automatic advancement between preloaded local tracks at original speed and pitch.

Loaded audio, online and download controls stay usable during background refreshes and show edits immediately while service commits remain ordered. Repeated unsent edits to one field keep the latest choice. A failed commit restores confirmed values and retains its error. Output-device discovery refreshes independently on entry or retry, without delaying unrelated audio controls or running again for each settings change.

The playback bar supports original, translated and timed-word lyrics, with a slide and fade when the line changes. Reduced motion switches lines immediately. The main playback bar's progress tooltip can include the lyric at the displayed position. Open the song menu from the More button beside the favorite button in the title row. The full player can show the playback source and estimate a highlight for lines without word timing. The quality shortcut changes the preferred tier for subsequent NetEase stream requests. Windows can keep the display awake during playback. These controls, NetEase listening reports, the in-page list filter shortcut and draft WebDAV connection tests carry a Beta label pending broader runtime testing.

Advanced full-player lyrics preserve structured TTML duet/background voices, ruby, translation and romanisation. Two singers use paired left/right alignment; three or more use separate speaker lanes. Persisted display options include placing background vocals below the singer group, normal/screen/plus-lighter glyph blending and row-distance blur (paused while scrolling/hovering). Online resolution can order NCM, QQ and Kugou, and optionally query the AMLL TTML library by provider ID or metadata. Current QQ/Kugou lyric responses are timed LRC; encrypted QRC/KRC decoding is not claimed. See [paired lyric acceptance and its limits](../.trellis/research/11-12-advanced-lyrics/research/acceptance-20261208.md) and the [reference coverage ledger](reference/coverage.json).

## Build and run on Windows

Requires the root workspace's pinned Rust 1.100.1 toolchain, Visual Studio C++
tools and PowerShell 7.4+. The desktop links `sumi-application` directly.

```powershell
pwsh -NoProfile -File scripts/build-desktop.ps1 -Check
pwsh -NoProfile -File apps/desktop-gpui/scripts/run.ps1
```

The build script discovers Visual Studio with `vswhere`; a developer prompt or
`SUMI_VCVARS64` can supply it explicitly. `CARGO_TARGET_DIR` is honored. The
Windows launcher accepts `-DataDir` and `-Binary`; Windows data defaults to
`%LOCALAPPDATA%/Sumi`. The shared runtime honors `SUMI_DATA_DIR`; Linux defaults
to `$XDG_DATA_HOME/Sumi`, falling back to `$HOME/.local/share/Sumi`.
Startup initializes application services off the GPUI thread. Closing signals
cancellation, then joins owned adapter tasks after the window event loop exits.
The player and its GPUI interface run without Node, Python or a local listener.
The optional NetEase web sign-in window uses the Windows WebView2 Runtime and
hands its NetEase session to the same application service as manual Cookie
sign-in. QR and manual sign-in are available independently of WebView2.

## Linux status

The Linux code path uses XDG profile directories, shared-mode audio requests and a
cover-fit artwork fallback. GPUI Kit 1.0 enables Wayland through `gpui-pre`.
The Linux target also enables `x11` explicitly because the desktop disables Kit's
default features. [Linux CI](../../.github/workflows/linux.yml) builds the app
and runs focused tests. Window creation on Wayland and X11 and local playback
still require separate smoke tests.

Linux is not feature-complete. Secure credential protection returns `Unsupported`
outside Windows; global hotkeys, native file clipboard export, tray/taskbar/SMTC
and audio capture for song recognition are unavailable. Never store credentials
in plaintext. No Linux package is produced.

## Validation

`build.cmd check` runs formatting, release unit tests, strict Clippy and a locked
release build. The real audio test is opt-in and creates an embedded application
with fresh data and generated silent audio:

```powershell
cmd /c apps\desktop-gpui\scripts\build.cmd integration
```

It verifies scan, queue creation, playback, local lyrics, seek, pause, library
filtering, queue removal, re-enqueue and clearing. A failed test retains its task-owned temporary data for diagnosis.
The sample lasts 40 seconds because the existing scanner intentionally skips
untitled audio shorter than 30 seconds.

Visual acceptance requires paired actual windows using matching data, theme,
font, viewport, DPI and playback time. A bounded paired gate now passes for
classic full-player duet/background TTML with screen blend and line blur at
1280x800/96 DPI/Dark; a candidate-only three-singer lane capture also passes.
These are scoped fixtures, not a complete equivalence gate. Other themes, DPI,
fonts, interaction/motion states, lyric effects and settings dialogs, remaining
routes, OS integrations and packaging remain open. AMLL and provider resolution
were validated with local fixtures only; no live upstream request was made.

## Structure

- `runtime.rs`: explicit paths, embedded startup/readiness and joined shutdown.
- `service_adapter/`: typed service projections and bounded commands.
- `service_adapter/state.rs`, `local_catalog.rs`, `lyric_content.rs` and
  `formatting.rs`: playback snapshot, local catalog, lyric timeline and shared display formatting.
- `shell.rs`, `navigation.rs`: shell and typed route history.
- `shell/header.rs`: animated home-link brand hover scale, keyboard-focusable brand control and native caption controls.
- `tooltip.rs`: delayed hints, reference motion and collision-aware placement.
- `library/`, `collections.rs`, `folders.rs`: local views and directory navigation.
- `player/`, `background.rs`: native playback/lyrics/artwork rendering.
- `player/volume.rs`, `value_slider.rs`: shared hover volume lifecycle, native
  slider previews and cubic display-position to service-gain conversion.
- `cover_cache.rs`, `cover_image.rs`: bounded thumbnails and masked image zoom.
- `queue.rs`: independently invalidated queue drawer and virtual rows.
- `search/`, `online/`: bounded search/detail requests and native provider views.
- `recent/`: serialized history reads/clearing and mixed local/online playback.
- `track_row.rs`, `paged_list.rs`, `filter_input.rs`: shared list geometry and states.
- `controls.rs`, `likes.rs` and `online_likes.rs`: shared action styles and local/account-bound song likes; row-like hover follows the primary-text treatment. Full-player likes retain the player foreground and circular hover/press fills, including the AM Style star button.
- `assets/`: original icons, default artwork and original brand font outlines.

The header, settings, sidebar and route content use separate GPUI view caches.
Track changes update affected list state and reuse unchanged detail-cover paint.
Playback ticks invalidate the player.
Views receive bounded, coalesced notifications instead of snapshot polling.
The player clock stops when paused or minimized; quality metadata is derived on
track/catalog changes. Large catalog and lyric snapshots are shared with `Arc`.
Ordered playback mutations run independently of catalog, lyric and artwork
reads. Domain revisions trigger coalesced reads; failed metadata reads retry after
5 seconds. Provider requests and remote artwork keep bounded deadlines. Adapter
waiters reuse the application's Tokio runtime; their owner cancels and joins them
at shutdown. Collection/lyric CPU preparation runs on its blocking pool. Manual
next-track preparation has an independent async waiter so pause remains responsive.
Single-song online playback resolves in an async task with one running and
one replaceable pending intent. The ordered transport lane rechecks intent before
loading; a failed load gets one fresh resolution/retry, preserving the persistent
queue. A matching failed cache file can be rebuilt. Already-issued loads cannot
be recalled.

Homepage picks sample at most 50 indices without shuffling the catalog. The
library derives locate-current on track/filter/catalog changes. Lyrics integrate
only unsettled rows and reuse visible samples; settled frames do not scan or
allocate a sample vector for the entire lyric. Transitions retain all trajectories
and scan visibility to preserve cascade behavior.

Search history is stored in `search-history.json` under the native data directory.
A single writer coalesces edits and drains its final snapshot on normal close.
Playback history remains backend-owned and follows the existing retention policy;
it is not a source of lifetime listening-duration statistics.

The Windows artwork background follows SPlayer-Next's centered 1.5× cover crop,
45 px pre-scale blur, 1.2× saturation and 50% black overlay, composed by the
DirectX renderer. The portable backend reuses the current cover with cover-fit;
blur and soft-mask composition remain Windows-specific.
The Windows composite's 640-pixel maximum edge limits its final texture to
1.56 MiB (about 1 MiB at 1220x780); it is not a bound on total process or temporary
filter memory. Raster sources are admitted only up to 8192 pixels per edge,
16,777,216 pixels and 64 MiB of decoder-reported pixel data, with image decoder
allocation limits. Standard foreground covers normalize off-thread to at most
2048 pixels per edge (16 MiB BGRA); palette/background processing uses that
normalized source. While the full player is visible, its cover can additionally
use one detail raster sized to 1.5x the DPI-scaled displayed cover edge, capped
at 4096 pixels per edge and still subject to the source decoder's 16 MP/64 MiB limits.
One detailed raster is retained only for the current full-player artwork and
reusable scene across reopen; artwork replacement, scene invalidation or owner
release retires it. A previous scene/detail may remain during the 500 ms transition.
These are payload limits, not a total-process or GPU-memory bound.
Covers are static raster posters; unsupported input falls back to default art.
Decoder temporaries, retained encoded input and GPU overhead are separate from
these pixel budgets. Decoding bypasses the application asset cache and explicitly
releases atlas entries on replacement or teardown. One foreground decode and one
optional detail upgrade are owned per player, with the latest encoded input shared
by Arc. Track changes and full-cover detail upgrades fade the current image over
the previous one for 500 ms; reduced motion skips the transition. At most current
and previous cover/scene images are retained, and previous GPU entries are retired
after the fade. Resize and artwork changes are coalesced so only one background
rasterization runs per player. The generated image contains artwork only, never a
screenshot of the UI.

List thumbnails have a separate cache: up to 128 decoded BGRA images, each at
most 320 pixels per edge. They are decoded off-thread and evicted GPU textures
are explicitly released by the window. The 50 MiB maximum retained pixel payload
does not include decoder temporaries, GPU overhead or full-player artwork.

Queue backdrop blur and drawer motion remain visual gaps. The full player still
needs AMLL motion, timed word masks, hover tools, and the complete settings/mode
matrix. Static geometry improvements do not close those gates.

Responsive shell/sidebar and player controls follow the installed reference's
1200px and 1024px breakpoints. Actual windows at 960x640, 1100x800 and 1280x640
exercise compact transport, seek, volume, full-player opening, card wrapping and
sidebar scrolling. These checks are recorded in the active task's research;
the complete DPI, accessibility and visual matrix remains open.
