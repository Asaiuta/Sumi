# Vendored dependencies

## Active patch set

The Windows desktop patches four published crates through the root
`[patch.crates-io]` table:

| Package | Version | Local purpose |
| --- | --- | --- |
| `gpui` | 0.3.0 | Paint-space transforms, glyph and image effects, ordered system-window tabs, image release, owned visual test contexts, and a feature-gated hitbox fixture constructor. |
| `gpui_platform_windows` | 0.3.0 | Native window callback retirement, redraw teardown synchronization, activation, and lifecycle tests. |
| `gpui_renderer_d3d11` | 0.3.0 | D3D11 blur and alpha-mask effects, glyph blending, local shader compilation, and pixel tests. |
| `gpui-base` | 1.0.0 | Input lifecycle cancellation, caret visibility, slider cancellation, anchored popup geometry, and presence timing. |

`gpui-kit` and `gpui-component` 1.0.0 are resolved from crates.io. The desktop
enables the `gpui-kit` `gpui-pre` and `component` features. The old vendored
`gpui-pre`, platform-specific GPUI crates, and `gpui-component` snapshots are no
longer active workspace patches.

Each active directory retains its Apache-2.0 license, normalized build manifest,
original manifest, and `upstream-manifest.json`. `patches.json` records each
archive URL and checksum plus hashes for every intentional local change. The
source manifests remain the immutable archive baseline.

## Patch boundaries

- `gpui` carries application-required paint transforms and image/glyph effect
  support, including padded atlas masks for blurred glyph shadows and linear
  alpha masks on transformed glyphs, emoji and quads. Raster bounds and wrapper
  pools are bounded. The window tracks glyph and shadow pages independently of
  image residency, reclaims unused tiles after cached scene replay, and clears
  stale glyph lookups after eviction. It also carries lifecycle
  and test-context changes that are absent upstream. Its
  `test-support` feature provides `Hitbox::new_for_test` for downstream fixtures
  whose tests need a placeholder ID and identity transform.
- `gpui_platform_windows` retires callbacks before app-driven window teardown,
  drains in-flight redraw invalidation, and preserves native caption behavior.
  Activation defers modifier dispatch while minimized and checks window retirement
  before delivering the deferred callback.
- `gpui_renderer_d3d11` owns the local blur and mask shaders and their Direct3D
  resource lifecycle. Frosted quads sample a mipmapped copy of the already
  painted region plus a three-sigma margin. Other renderers use the solid
  tint. The build compiles the local shaders instead of fetching
  upstream precompiled blobs. GPUI groups monochrome sprites by atlas and blend
  mode. D3D11 reads the mode from the first sprite in each nonempty batch.
  Keep the upstream `MonochromeSprites { texture_id, range }` shape because the
  WGPU and Metal renderers match these fields exhaustively.
- `gpui-base` retains the desktop's input, slider and popup contracts and its
  asymmetric presence reversal behavior.

Keep each patch documented in the matching package README or this file. Do not
edit the source manifests to describe local changes.

## Verification

Run the vendor integrity check from the workspace root:

```powershell
python scripts/check-vendor.py
```

After reviewing an intentional source change, update its patch description,
record the reviewed file hashes, then inspect the generated `patches.json` diff:

```powershell
python scripts/check-vendor.py --record
git diff -- vendor/patches.json
python scripts/check-vendor.py
```

Use `scripts/cargo.ps1` for workspace Cargo commands so all linked worktrees
share the configured D: drive cache and repository-local target directory. The
migration validation also includes renderer blur/mask tests, Windows lifecycle
tests, `gpui-base` input/slider/motion tests, desktop tests and Clippy, a Release
build, Windows runtime acceptance, and Linux CI. A successful compile alone does
not satisfy those runtime and test gates.
