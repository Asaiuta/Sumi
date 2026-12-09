# GPUI Windows lifecycle, glyph-effect and image-effect patches

This directory vendors `gpui-pre-windows` 0.3.12, from the crates.io archive with
SHA-256 `7201762420222d5b5ce5bdf0056996199212a3349bfb2457a3a0238c688681f3`.
`upstream-manifest.json` records every original package file and its SHA-256.
The archive checksum was verified against Cargo.lock and the extracted files
against the installed registry source before applying this patch.
The original Apache-2.0 license is retained in `LICENSE-APACHE`.

Native caption button messages go to the Windows default procedure so moving a
window leaves modal dismissal to client-area input.

The local change retires window callbacks before app-driven native teardown,
including callbacks temporarily taken out of their slots and frame callbacks
saved while minimized. The native close callback remains available for OS-driven
closure. Queued visibility updates and frame work stop after retirement.

A per-window redraw gate drains in-flight VSync invalidation before retirement.
The background thread only holds it around visibility queries, frame signaling,
and `RedrawWindow(RDW_INVALIDATE)`. These operations do not synchronously call
the window procedure. Do not add `RDW_UPDATENOW`, `RDW_ERASENOW`, or synchronous
messages inside this gate. Teardown releases the gate before hiding/destroying
the window and never acquires the global window-list lock; GPU recovery may hold
that list's read lock while sending UI messages.

Both app-driven Drop and native WM_DESTROY retire the window. Native list removal
remains asynchronous; retired entries cannot request another background redraw.
The lifecycle changes do not filter or suppress errors.

The VSync thread uses the DirectComposition compositor clock when the Windows
export is available. Windows 10 uses `DwmFlush` through the same frame path.
An early return or wait error uses the remaining retry interval as a local
schedule. GPUI's frame-demand and presentation rules continue to apply.

Opaque windows can opt into `WindowOptions::opaque_fullscreen` at creation
so the HWND supports redirection. At native fullscreen bounds, the renderer
switches from its composition swap chain to an opaque HWND swap chain. Leaving
fullscreen restores the composition chain. Move, resize, display, DPI and
background-appearance changes schedule a coalesced coverage check after native
geometry settles. The switch reuses the D3D device,
atlas and pipelines and prepares the replacement before releasing the current
output. Windows and the graphics driver decide the actual presentation mode.

Activation relies on `SetForegroundWindow` and respects the OS foreground policy. If
activation is denied, GPUI flashes the requested window instead of synthesizing a
global Alt-key event.

The image atlas also realizes bounded blur and alpha-mask RenderImage descriptors using the
existing D3D11 device. A deferred command context performs source crop, two
separable filtering passes, and opaque composition, then copies the result into
the ordinary atlas. There is no production GPU readback. Completed output uses
the normal image-key lifetime; device loss clears effects and pipelines so the
retained CPU source can reconstruct them. Image-effect statistics count generated
and live outputs; submission duration is CPU time, not GPU completion time.

The alpha mask runs one GPU pass with the same cubic sampling kernel as tiny-skia,
premultiplied source interpolation and straight-alpha atlas output. Source upload
is shared by blur and mask for one decoded image ID. One current kernel and one
working set (source, three blur textures, one mask texture) are reused across
effects; size changes replace textures. The last effect removal releases this
working set, and device reset drops it. Counters distinguish source uploads,
working allocations, kernel builds, output tile bytes and working texture bytes;
these byte counts exclude atlas padding and driver allocations.

Mask outputs allow up to 4096 pixels per edge and 16 megapixels total. Blur
outputs remain limited to 2048 pixels per edge. Monochrome glyph batches support
normal, screen and plus-lighter blend modes, with an optional bounded Gaussian
blur; the renderer selects a matching D3D blend state per batch.

The kernel composes resvg's five-box Gaussian approximation into two separable
passes, with paired linear samples. Intermediates use premultiplied alpha and
sRGB values. The application preserves the legacy effective saturation of 1.0:
usvg clamps its declared SVG saturate=1.2. Pixel tests use the original SVG for
normal images and explicitly centered object-fit crops for extreme aspect ratios,
where resvg's oversized intermediate clamp introduces dark edge strips.

Validation from the repository root (all Cargo invocations use its wrapper):

```powershell
./scripts/cargo.ps1 test --locked -p gpui-pre-windows --lib lifecycle::tests
./scripts/cargo.ps1 test --locked -p sumi-desktop-gpui --features native-probe
./scripts/cargo.ps1 build --locked --release -p sumi-desktop-gpui --features native-probe
```

The owned Windows tray acceptance also checks actual hidden playback, popup
navigation, lyric window close/reopen, second-instance restore, and normal Quit.
See `.trellis/research/11-12-desktop-system-integration.md` for recorded results
and the remaining physical-input, Explorer, DPI/theme and non-Windows gates.
