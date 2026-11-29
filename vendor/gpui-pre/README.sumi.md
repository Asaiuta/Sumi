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
stops covering 0..1; output dimensions are limited to 2048 per edge.

Windows implements this operation in the separately vendored gpui-pre-windows
atlas. Other backends report unsupported effects; Sumi uses its existing CPU
path on those platforms. The scene and sprite layouts remain unchanged.
Image-effect statistics distinguish CPU submission time from GPU execution.
