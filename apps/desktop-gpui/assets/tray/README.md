# Windows tray assets

Source: installed **SPlayer-Next 1.2.0**, directory
`F:/Splayer-Next/resources/app.asar.unpacked/public/icons/tray/`.
Assets are copied byte-for-byte from that installation, not the local 1.2.1 source checkout.
The application's AGPL-3.0 notice is retained in `../licenses/SPlayer-Next-AGPL-3.0.txt`.

`tray.ico` is the original Windows notification icon (SHA-256
`e046167c253d2389fcadf8ad08e39812210aff41c60dcc1f5e3bed0a0b77f351`).
The `*-light.png` / `*-dark.png` files are the original menu icon pairs; the
native adapter decodes them to premultiplied-alpha menu bitmaps. They are asset
artwork, not screenshots of the reference interface.

The embedded set includes only icons used by the native tray menu. Runtime
menu layout and interaction evidence are tracked by the desktop system
integration task; copying these assets does not establish visual parity.
