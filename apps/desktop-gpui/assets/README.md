# Asset provenance

## Temporary Sumi mark

icons/sumi.svg is based on the user-provided square SVG. Its background card and border are removed, and the foreground bars use currentColor so the native views can apply the active accent color.

## Current visual baseline: SPlayer-Next 1.2.0

`icons/next/` comes from the installed renderer at
`F:/Splayer-Next/resources/app.asar` (SHA-256
`4366361c6f9a06a7f89395fbd4d7ab5032a0f4c73a9955dd338521eefce19bc6`).
The geometry is extracted from rendered SVGs or the same installed icon modules.
Lucide icons retain their original paths and stroke attributes; the Next brand
and heart-mode marks retain their upstream geometry. These are vector assets,
not screenshots of the reference UI.
`icons/next/brand.svg` retains the installed composite as a geometry reference;
the native view embeds the split `brand-disc.svg` and `brand-note.svg` so their
colors and rotation can be controlled independently. The upstream application is AGPL-3.0;
Lucide's ISC license and applicable notices are included in `licenses/`.

`icons/next/list-minus.svg` and `square-pen.svg` were added for row menus on
2026-11-28 from the Lucide bodies in the reference checkout's
`node_modules/@iconify-json/lucide/icons.json`; viewBox, path and stroke attributes
are preserved. These use the same Lucide ISC license above.

`icons/next/clock.svg` uses the geometry in installed 1.2.0 renderer module
`clock-_4eD7DPU.js` for the statistics duration card. The historical filenames
`user.svg` and `user-round.svg` are reversed relative to Lucide's component
names: use the geometry through `assets::Icon`, not the filename's apparent name.

`logo.ttf` is the installed Next renderer's Poppins Medium font, decoded from its
WOFF2 without changing glyph outlines or names. Use the typographic family
`Poppins` at weight 500 on DirectWrite; the legacy family is `Poppins Medium`.
The font is Copyright 2020 The Poppins Project Authors and licensed under the
SIL Open Font License 1.1, included as `licenses/Poppins-OFL.txt`.

License sources:
- https://github.com/SPlayer-Dev/SPlayer-Next (local source license in `D:/AI/SPlayer-Next/LICENSE`)
- https://github.com/lucide-icons/lucide/blob/main/LICENSE
- https://github.com/google/fonts/blob/main/ofl/poppins/OFL.txt

## Full-player layout assets from SPlayer-Next 1.2.1

The Apple Music controls use the original `am-*.svg` and `lossless.svg` files from
`src/assets/icons/` at upstream revision `a8716df8`. The layout selector uses
the Lucide `layout-template` geometry from that checkout. Both sets use the
licenses listed above.

## Historical AudioPlayer assets

`artist.jpg` is decoded byte-for-byte from the installed Next 1.2.0
`CoverList-DpDw2zg4.js` artist fallback. `icons/next/folder-open.svg` preserves
the path from that installation's `download-DPaBaNZG.js` Lucide module.

The unused root-level SVGs were removed on 2026-11-25 after checking source and tooling references. Their original bytes remain available in Git history. They were extracted from the historical AudioPlayer DOM at revision
0df00e6876abc547e9f26bd16ac302d01c1373f5 by the former scripts/capture-reference.cjs.
Geometry/viewBox/stroke data is preserved; currentColor becomes an alpha mask
for native GPUI tinting. The original project asset licenses continue to apply.
These are component icons, not rasterized interface screenshots.

`song.jpg` was copied byte-for-byte from `apps/desktop/public/images/song.jpg`
at that historical Git revision. Its native copy is self-contained.
It is the application's actual default artwork; `SImage`'s generic SVG placeholder
is a different loading-state asset and must not replace it.

`wordmark.svg` contains the earlier AudioPlayer brand font's outlines
for the fixed SPlayer brand (3724 font units, 81.928 px at 22 px). It avoids a
platform font fallback changing the brand's width. The removed `icons/brand.svg` preserved the original paths with the reference theme's computed base/accent fills.

The reference's Windows Chinese text resolves to Microsoft YaHei UI, confirmed
through CDP's platform-font inspection. The native text system specifies that
fallback explicitly. Font rasterization and DPI acceptance remain separate gates.
