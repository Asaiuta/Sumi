<div align="center">
  <img alt="Sumi" width="96" src="apps/desktop-gpui/assets/icons/sumi.svg" />
  <h1>Sumi</h1>
  <p><strong>A native, lightweight desktop music player that pairs a modern look with a high-fidelity audio engine</strong></p>
  <p>
    <img alt="Platform" src="https://img.shields.io/badge/Platform-Windows%2010%2F11-0078D4?style=flat-square" />
    <img alt="Built with" src="https://img.shields.io/badge/Built%20with-Rust%20%2B%20GPUI-DEA584?style=flat-square" />
    <img alt="Status" src="https://img.shields.io/badge/Status-Development%20Preview-orange?style=flat-square" />
    <img alt="License" src="https://img.shields.io/badge/License-AGPL--3.0-blue?style=flat-square" />
  </p>
</div>

<p align="center">English · <a href="README.md">简体中文</a></p>

> **Current build is a preview**: download the Windows installer straight from the [Releases](https://github.com/Asaiuta/Sumi/releases) page.
>
> **Project use preference**: the developers intend this project for personal study and research and do not wish it to be used commercially. This states a project preference only and does not add restrictions to rights granted by AGPL-3.0. See the [license](LICENSE) and [User Agreement and Disclaimer](docs/en/user-agreement.md).

[Changelog (Chinese)](CHANGELOG.md)

## Screenshots

| Local library (light) | Full-screen player (classic layout) |
| :---: | :---: |
| ![Sumi local library](docs/images/library-light.png) | ![Sumi full-screen player, classic layout](docs/images/player-classic.png) |

<details>
<summary>More screenshots (home / Apple Music style player / dark mode with English UI / settings)</summary>

| Home and shortcuts | Full-screen player (Apple Music style) |
| :---: | :---: |
| ![Sumi home](docs/images/home-light.png) | ![Sumi Apple Music style player](docs/images/player-apple.png) |

| Dark mode with English UI | Appearance and modular settings center |
| :---: | :---: |
| ![Sumi dark mode in English](docs/images/library-dark-en.png) | ![Sumi settings in dark mode](docs/images/settings-dark.png) |

</details>

## Why Sumi?

Most good-looking music players run inside Electron or a WebView: smooth, but with a high idle memory cost. Classic lightweight native players save resources, yet their UI and interactions stopped evolving a decade ago.

Sumi is rewritten from scratch in **Rust + GPUI**: the UI and all of its transitions are drawn natively by the GPU, with no browser engine inside. Long audio is decoded as it plays, so a whole track is never read into memory at once.

### Resource usage (measured on one machine)

Same machine, same 1280×800 foreground window, same 51.3 MiB local FLAC, same 592-track library; 60 s of sampling after settling, median of two rounds. The primary memory metric is the **private working set** — the number Windows Task Manager shows in its "Memory" column. RSS includes shared system pages and is reference only:

| Scenario | Sumi | SPlayer-Next 1.2.1 (Electron) | Ratio |
| --- | ---: | ---: | ---: |
| Idle · private working set | 32–33 MiB | 217–220 MiB | 6.5× |
| Playing · private working set | 47–53 MiB | 229 MiB | 4.3–4.9× |
| Idle / playing · RSS (reference) | 94 / 118–129 MiB | 528–533 / 541–545 MiB | — |
| Playing · CPU (single core %) | 6 % | 28–36 % | 4.6–6× |
| Processes / threads / handles | 1 / 59–77 / 650–870 | 4 / 210–214 / 2750+ | — |
| Cold start to stable frame | 1.2–2.0 s | 2.1–3.3 s | — |
| Playing · GPU dedicated memory | 30 MiB | 36 MiB | — |

Test setup: i5-12500H / 15.68 GiB / 2560×1440 @ 96 DPI.

## Highlights

- **Audiophile output chain** — native decoding of FLAC / APE / WV and other lossless formats, with CUE sheet splitting; exclusive output bypasses the system mixer and hands audio straight to the sound card.
- **A full tuning toolbox** — 10-band equalizer (IIR / FIR), loudness normalization, gapless next-track preloading, with sample rate and bit depth always visible.
- **More than play and pause** — speed and pitch control, A-B loop, sleep timer, and audio recognition.
- **Four full-screen player layouts** — classic, full cover, full lyrics and Apple Music style, with artwork-derived colors and a live spectrum.
- **Word-level lyrics, on your desktop** — word-level highlighting, translations and romanization, spring-driven scrolling; desktop lyrics float above other windows with per-language fonts for Chinese, Japanese, Korean and English.
- **A library that manages itself** — add a folder and Sumi scans it and watches for changes; batch-edit tags and covers, browse by artist / album / folder, with listening-footprint stats.
- **Native to Windows** — system media controls, taskbar playback progress, global hotkeys, light and dark themes, live Chinese/English switching, configuration backup and restore.

<details>
<summary>Full capability list (including online music and AI control)</summary>

### Audio engine and toolbox

- Supports FLAC, MP3, WAV, AAC, M4A, OGG, Opus, ALAC, APE, WV, AIFF and other common lossless and lossy formats, plus local **CUE sheet splitting** (UTF-8 / GB18030 / Shift-JIS detected automatically).
- **Windows WASAPI exclusive mode**: bypasses the system mixer so system volume, effects and resampling never touch the output.
- 64-bit floating-point DSP chain, **IIR / FIR 10-band equalizer** (with preamp and presets), loudness normalization, and gapless next-track preloading, with live sample rate, bit depth and output device status.
- **Speed and pitch control** (0.5x–2.0x rate with ±12 semitones, pitch sync supported), **A-B loop**, **sleep timer** (including "stop after the current track"), and **audio recognition** (system loopback or microphone).

### Player and lyrics

- **Four full-screen layouts** — classic, full cover, full lyrics and Apple Music style, with blurred artwork backdrops, automatic immersive mode and a live spectrum.
- Click the lyric format badge (such as TTML or NO-LRC) in any full-screen layout to change the online lyrics source preference shared with Settings.
- Word-level highlighting, translations and per-line romanization, spring scrolling with tunable physics, timing offset, and credits filtering; a **local lyrics folder** can be added (TTML / LRC preferred).
- **Standalone desktop lyrics, Dynamic Island and taskbar lyrics** — desktop lyrics float on top with one-click lock, two-line display, word-level highlighting, outline, translucent backdrop, and per-language fonts for Chinese, Japanese, Korean and English; Dynamic Island and taskbar lyric surfaces are also supported.

### Library, tags and statistics

- Add a music folder and Sumi scans it and watches for changes; browse by song, artist, album or folder tree with multi-disc grouping, plus pinyin and natural numeric sorting, in-page filtering, batch actions, playlists / queue / playback history.
- **Network media sources** — WebDAV folders can be added as library sources, and Subsonic / Navidrome / Jellyfin / Emby media servers can be configured and tested in Media Sources settings before saving.
- **Built-in metadata editor** — edit title, artist, album, cover and embedded lyrics for a single track or a batch (up to 200), with online tag and cover matching.
- A 90-day listening heatmap, preferred listening hours, lossless track ratio, and rankings of your most-played songs / albums / artists.

### Desktop integration

- Light / dark / follow-system / artwork-derived themes, custom window wallpaper, a customizable sidebar, live Chinese/English switching, global hotkeys, HTTP / HTTPS / SOCKS5 proxy settings, selective local cache management, and v3 portable configuration backup and restore.
- **Last.fm integration** — supports account authorization, Now Playing, scrobbling and love sync (real-account verification still requires configured API credentials).
- Windows integration includes system media controls (SMTC), taskbar playback progress and thumbnail controls. The taskbar and Alt+Tab use the standard Windows preview of the player window instead of album artwork.
- **Local AI playback control (MCP)** — off by default, with encrypted key storage and configuration for mainstream AI clients. Search the local library, read track details, replace the queue and play, append, or schedule a track next. Read-only resources expose playback status, the queue, lyrics, artwork, the library overview, and local playlists.
- **VCP integration** — enable the Sumi music node under Settings → AI Integration → VCP to give VCPToolBox agents access to local search, queue context, and playback controls. Queue replacement requires its own grant. [Setup and commands](docs/vcp-integration-design.md)

### Online music (still evolving)

- NetEase Cloud Music account login (QR code or official web login), daily recommendations (with archive), personal FM, heartbeat mode, cloud drive management, song comments, and download management with embedded cover / tags / lyrics.
- QQ Music and Kugou support search, album / artist / playlist details, and online lyrics. Sumi uses QQ's inline translation when available and requests it separately if missing. Kugou defaults to word-timed KRC and falls back to LRC when the content is unusable. Existing preferences keep their saved order. To prefer word timing, move KRC above LRC in the lyric format settings.
- Online features use **unofficial interfaces** and may break as providers change them. Review and follow each provider’s terms.

</details>

## Requirements and current boundaries

- **System**: Windows 10 / 11, 64-bit.
- **No extra runtime needed**: playback itself does not depend on WebView2 (only the "official web login" entry uses the WebView2 Runtime installed on the system).
- **Bring your own music**: Sumi ships no catalog and offers no music downloads; the local library must point at your own music folders.
- **Windows only**: there is no macOS / Linux / mobile build yet; online features depend on third-party services, and their availability is not guaranteed by this project.
- **Windows N editions**: motion covers rely on the system Media Foundation, so N editions need Microsoft's Media Feature Pack installed first; everything else is unaffected.

## Status

### Ready

| Module | Details |
| --- | --- |
| Local playback and audio | Multi-format decoding, CUE splitting, WASAPI exclusive mode, IIR/FIR EQ, loudness normalization, speed and pitch, A-B loop, sleep timer, audio recognition |
| Library and organization | Multi-folder watching, playlists / queue / history, batch metadata editing, listening statistics, WebDAV and media server configuration/testing |
| Lyrics | Word-level highlighting, translations and romanization, four full-screen layouts, desktop / Dynamic Island / taskbar lyrics, local lyrics folder |
| System integration | Themes and artwork-derived colors, custom window wallpaper, Chinese/English UI, global hotkeys, HTTP/HTTPS/SOCKS5 proxy, SMTC and taskbar, local MCP / VCP control, Last.fm integration |
| Online music | NetEase login, daily recommendations, personal FM, heartbeat mode, cloud drive, comments and download management, plus QQ Music / Kugou search, details and lyrics |

### Being polished

- **Library and player details** — row menus, multi-DPI scaling, keyboard focus and audio device switching are being aligned item by item.
- **Live spectrum** — it already renders; performance baselines and visual calibration across scaling factors are in progress.
- **QQ / Kugou sign-in & playback** — separate Rust crates for [QQ Music](crates/sumi-qq-api/) and [Kugou](crates/sumi-kugou-api/) handle unofficial QR sign-in, manual credential import and refresh. Kugou supports Standard and Lite editions. Sumi protects credentials per platform with Windows DPAPI and supports queue playback, preload, expired URL refresh, quality selection and download resolution. Live account verification is pending. Personal playlists and likes are not yet supported.
- QQ / Kugou lyrics passed live checks against public anonymous samples with the current release. QQ translations remain dependent on what the provider returns for each song.
- **Online lyrics** — RC2 checks cross-provider matches against the lyrics, corrects consistent timing offsets and fills missing translations and romanization when possible. It also reads translations and romanization embedded in Kugou KRC files.
- **Windows x64 updates** — To upgrade from RC1, download the installer from the release page. RC2 supports channel selection and manual or startup checks in About. Once you choose to update, you can cancel the download. Sumi verifies the size and SHA-256 digest before exiting and launching the installer. A successful installation reopens Sumi.

### Roadmap (TODO)

| Area | Notes |
| --- | --- |
| Advanced lyrics | More testing of cross-provider matching, annotations, per-word romanization and backing vocals, plus additional rendering modes |
| Media servers | Subsonic / Navidrome / Jellyfin / Emby library browsing and aggregation (server setup, testing, and queue playback resolution are already in place) |
| Distribution | Live Windows upgrade verification, code signing, automatic rollback and macOS / Linux release builds. Linux platform adapters and CI are in place. |
| AutoMix | Currently a fixed 500 ms crossfade; automatic cue points, beat alignment and mix component management are not implemented |
| Listening ecosystem | Last.fm real-account verification, Discord presence |
| Plugins | Native plugin host, permission model and third-party extensions |

## Get it and try it

> **Before upgrading to RC2**, quit Sumi completely and back up the entire data folder (default on Windows: `%LOCALAPPDATA%\Sumi`, unless `SUMI_DATA_DIR` is set). On first launch, Sumi automatically upgrades databases from v6–v9 to v10. RC1 already uses v10. Preview.4 cannot open a v10 database. To roll back, restore the folder you backed up before upgrading. Portable settings backups do not include the database.

Three options right now:

1. **Download it** — get the [RC2 Windows x64 installer](https://github.com/Asaiuta/Sumi/releases/tag/v0.1.0-rc.2). Builds are unsigned, so SmartScreen shows an unknown-publisher prompt; choose **More info → Run anyway**.
2. **Build it yourself** — see the section below; it needs a development environment.
3. **File a request** — tell us in Issues what you want or what broke; that is more effective than waiting.

<details>
<summary>Build from source (Windows, needs a development environment)</summary>

You need:

- Visual Studio C++ build tools
- PowerShell 7.4+
- `rustup` (this repository pins the Rust version through `rust-toolchain.toml`)

```powershell
# Build the native desktop app and verify its Windows runtime dependencies
pwsh -NoProfile -File scripts/build-desktop.ps1

# Build a per-user Windows installer (requires Inno Setup 6.7+)
pwsh -NoProfile -File scripts/package-installer.ps1

# Launch the app
pwsh -NoProfile -File apps/desktop-gpui/scripts/run.ps1
```

For the detailed development boundaries, run parameters and test instructions, see [apps/desktop-gpui/README.md](apps/desktop-gpui/README.md) and [docs/testing.md](docs/testing.md).

</details>

## Audio engine

Audio processing and resampling are built on [audio-engine-core](https://github.com/Asaiuta/audio-engine-core), our own pure-Rust audio engine. If you are interested in low-level DSP algorithms or lock-free realtime audio pipelines, it is worth a look.

## Acknowledgements

- [SPlayer](https://github.com/SPlayer-Dev/SPlayer) / [SPlayer-Next](https://github.com/SPlayer-Dev/SPlayer-Next) — reference for the project design, the player experience and the UI interactions
- [GPUI](https://www.gpui.rs/) — the native GPU-accelerated desktop UI framework
- [NeteaseCloudMusicApi](https://github.com/neteasecloudmusicapienhanced/api-enhanced) — reference for the NetEase Cloud Music API
- [KuGouMusicApi](https://github.com/MakcRe/KuGouMusicApi) / [qq-music-api](https://github.com/yakult-green-tea/qq-music-api) — references for Kugou and QQ Music protocols
- [applemusic-like-lyrics](https://github.com/Steve-xmh/applemusic-like-lyrics) — reference for the Apple Music style lyrics display

## License

Sumi is released under the [GNU Affero General Public License v3.0 (AGPL-3.0)](https://www.gnu.org/licenses/agpl-3.0.html). The UI design derives from [SPlayer](https://github.com/SPlayer-Dev/SPlayer), which is also AGPL-3.0; a copy of that license is included at `apps/desktop-gpui/assets/licenses/SPlayer-Next-AGPL-3.0.txt`.

- **Modification and distribution**: distributed modified versions must also be licensed under AGPL-3.0, and the complete corresponding source code must be provided.
- **Derivative works**: the whole work remains bound by AGPL-3.0, and this project's license and copyright notices must be retained.
- **Attribution**: keep the Sumi and SPlayer author and copyright notices; you may add your own, but the original notices must not be removed or altered.
- **Warranty**: the software is provided "as is", without warranty of any kind; see sections 15–17 of AGPL-3.0.

## Disclaimer

Some online features use unofficial interfaces or depend on third-party services such as NetEase Cloud Music. Those platforms operate independently; interfaces and services may change or become unavailable, and integration does not imply approval or endorsement. Sumi does not include a music catalog or grant rights to third-party content.

The developers intend Sumi for personal study and research and do not wish it to be used for commercial purposes. This expresses the project’s preference only and does not add restrictions to rights granted by AGPL-3.0. The software license remains AGPL-3.0.

Users are responsible for confirming that they may access and process the content they use and for complying with applicable laws, copyright requirements, and third-party terms. The software is provided under AGPL-3.0; except where applicable law does not permit exclusion, the project makes no guarantee that the software or third-party services will be continuously available, error-free, or fit for a particular purpose. See the [User Agreement and Disclaimer](docs/en/user-agreement.md).
