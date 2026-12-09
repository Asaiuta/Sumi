# GPUI generated image patch

This directory vendors gpui-pre 0.3.12, Apache-2.0, from the Cargo registry
package with SHA-256
`29db89613527079737f53752eab27fb65c9a7dd94979256c65a0e590c9fd34d8`.
`upstream-manifest.json` records the original package files before modification.

The local patch lets a RenderImage describe a bounded GPU blur or horizontal
alpha mask derived from an existing decoded image. Its output has a normal unique image ID and one frame,
but no CPU pixel allocation. Painting asks the platform atlas to generate/cache
the effect; App::drop_image uses the same image key to release it. The retained
source allows reconstruction after device loss. Nested effects and invalid or
unbounded parameters are rejected. Masks accept 2..=16 ordered [position, alpha]
stops covering 0..1. Blur outputs are limited to 2048 pixels per edge; masks
are limited to 4096 pixels per edge and 16 megapixels total.

Windows implements this operation in the separately vendored gpui-pre-windows
atlas. Other backends report unsupported effects; the desktop app requests these
effects only on Windows. Image-effect statistics distinguish CPU submission
time from GPU execution.

`Window::with_glyph_effects` applies normal, screen, or plus-lighter blending
and a bounded Gaussian blur to monochrome glyph sprites in a painted subtree.
Blur is quantized to half-pixel steps and capped at six logical pixels; affected
text uses grayscale glyph rendering instead of subpixel rendering. Scene batches
keep sprites with different blend modes separate.

The local test-support patch keeps `VisualTestContext` values owned by their
`TestAppContext`; helper borrows no longer rely on raw pointers or a forged
static lifetime. System-window tab groups use ordered IDs for next/previous
navigation and merge order.

The modal backdrop can block client pointer and scroll input while retaining
native window drag regions. The window-control hit test looks through that
backdrop for drag regions and still respects ordinary blocking controls.

The in-tree threaded, Windows, Apple and Linux dispatchers finalize task
polls with an unwind-safe guard. Nested task polls restore the enclosing task
when they return or unwind. The Apple and Linux crate snapshots are vendored
in this tree so all supported native dispatchers share the same task poll
accounting.

`Window::with_element_transform` applies a positive uniform scale around an
element's layout center during prepaint and paint. It leaves layout and text
measurement unchanged. Scene primitives, clips, hit testing, pointer and
gesture coordinates, accessibility bounds, deferred drawing, cached views and
native text-input geometry use the same transform. Input points are mapped back
to element coordinates before dispatch, including IME character-index queries.
Internal drag previews retain a window-space cursor offset while drag render
callbacks receive the element-local offset. `Hitbox::is_hovered_at` takes a
window-space point; `is_hovered_at_untransformed_position` maps a logical
window point before the paint transform. The point keeps the window origin and
uses the same coordinate system as untransformed layout bounds.
Inspector picking highlights use the transformed window bounds. Invalid or
non-positive factors resolve to identity. `PaintTransform` exposes the affine
point and bounds mapping used by the wrapper.

These guards restore turn depth and task accounting; they do not roll back
`WindowProfiler` activity stacks or a partially mutated `Window` after a caught
panic.

Cached paint replays native window-control hitboxes alongside its mouse
listeners. A pointer press invalidates its owning view. Explicit window
refresh still invalidates all paint caches. Entity-backed leaves that opt into
`independently_cached` can replay unchanged paint after an ancestor rebuild.

The application uses the library, so the upstream example targets and their
assets are omitted. The EXIF JPEG under `examples/image` remains because the
library unit tests include it. Build and test from the repository workspace;
its lockfile owns resolution. The original publication manifest and the exact
current delta are indexed in [the vendor maintenance guide](../README.md).
