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

The settings dialog and its search results show the same availability labels. Search by a setting name, a group such as “Taskbar lyrics”, or a status such as “Beta”. Read-only entries show their dependency at the group heading.

Appearance → Player layout and the full-player toolbar select Classic, Fullscreen Cover, Full Lyrics or Apple Music. Full Lyrics keeps transport visible when the queue replaces lyrics. Apple Music places playback and volume controls beneath the artwork. The layout setting carries a Beta label pending the multi-DPI and installed-reference checks.

The playback bar supports original, translated and timed-word lyrics. The full player can show the playback source and estimate a highlight for lines without word timing. The quality shortcut changes the preferred tier for subsequent NetEase stream requests. Windows can keep the display awake during playback. These controls, NetEase listening reports, the in-page list filter shortcut and draft WebDAV connection tests carry a Beta label pending broader runtime testing.

## Build and run on Windows

Requires the root workspace's pinned Rust 1.99.1 toolchain, Visual Studio C++
tools and PowerShell 7.4+. The desktop links `sumi-application` directly.

```powershell
pwsh -NoProfile -File scripts/build-desktop.ps1 -Check
pwsh -NoProfile -File apps/desktop-gpui/scripts/run.ps1
```

The build script discovers Visual Studio with `vswhere`; a developer prompt or
`SUMI_VCVARS64` can supply it explicitly. `CARGO_TARGET_DIR` is honored. The
launcher accepts `-DataDir` and `-Binary`; data defaults to
`%LOCALAPPDATA%/Sumi`.
Startup initializes application services off the GPUI thread. Closing signals
cancellation, then joins owned workers after the window event loop exits.
There is no runtime dependency on Node, Python, a WebView, or a local listener.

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
font, viewport, DPI and playback time. Current screenshots are iteration
evidence, not a passed equivalence gate. AMLL word masks, wrapping, spring
motion, blur, translation/romanization, background modes, overlay lyrics,
remaining routes, settings, OS integrations and packaging remain pending.

## Structure

- `runtime.rs`: explicit paths, embedded startup/readiness and joined shutdown.
- `service_adapter/`: typed service projections and bounded commands.
- `service_adapter/state.rs`, `local_catalog.rs`, `lyric_content.rs` and
  `formatting.rs`: playback snapshot, local catalog, lyric timeline and shared display formatting.
- `shell.rs`, `navigation.rs`: shell and typed route history.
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
- `assets/`: original icons, default artwork and original brand font outlines.

The shell has an explicit GPUI view cache; playback ticks invalidate the player.
Views receive bounded, coalesced notifications instead of snapshot polling.
The player clock stops when paused or minimized; quality metadata is derived on
track/catalog changes. Large catalog and lyric snapshots are shared with `Arc`.
Ordered playback mutations run independently of catalog, lyric and artwork
reads. Domain revisions trigger coalesced reads; failed metadata reads retry after
5 seconds. Provider requests and remote artwork keep bounded deadlines. Manual
next-track preparation has a separate completion worker so pause remains responsive.
Single-song online playback resolves on a separate worker with one running and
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

The blurred artwork background is rasterized off the UI thread with a maximum
640-pixel edge, then drawn as a native image. This limits the final texture to
1.56 MiB (about 1 MiB at 1220x780); it is not a bound on total process or temporary
filter memory. Raster sources are admitted only up to 8192 pixels per edge,
16,777,216 pixels and 64 MiB of decoder-reported pixel data, with image decoder
allocation limits. Foreground covers normalize off-thread to at most 2048 pixels
per edge (16 MiB BGRA); palette/background processing uses that normalized source.
Covers are static raster posters; unsupported input falls back to default art.
Decoder temporaries, retained encoded input and GPU overhead are separate from
these pixel budgets. Decoding bypasses the application asset cache and explicitly
releases atlas entries on replacement or teardown. Only one foreground decode
runs at a time, with the latest encoded input shared by Arc. Resize and
artwork changes are coalesced so only one background rasterization runs per
player. Crossfades own at most current and previous scenes and explicitly retire
the previous texture after the fade. The generated image contains artwork only,
never a screenshot of the UI.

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
