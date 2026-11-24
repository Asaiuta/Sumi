# Windows tray assets

The light and dark menu icon pairs are copied byte-for-byte from installed
SPlayer-Next 1.2.0 at
`F:/Splayer-Next/resources/app.asar.unpacked/public/icons/tray/`.
The upstream AGPL-3.0 notice is retained in
`../licenses/SPlayer-Next-AGPL-3.0.txt`.

`sumi-light.ico` and `sumi-dark.ico` are the
runtime notification icons, generated from `../icons/sumi.svg`.
The transparent icons use black artwork in light mode and white artwork in
dark mode, matching the tray menu icon pairs.
`tray.ico` retains the original SPlayer icon as provenance and is
no longer embedded by the application.

The native adapter decodes the menu icons to premultiplied-alpha bitmaps.
These assets do not establish visual parity for the runtime menu layout.
