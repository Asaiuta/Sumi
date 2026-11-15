# Installed 1.2.0 runtime reference

Capture date: 2026-11-15, local timezone UTC+08:00. **Requested visual reference captures completed; owned app exited normally with code0.** Extra remembered-Hide behavior trial failed and is not accepted. No production source edits or cargo commands were performed.

## Provenance and method

- Actual executable: `F:/Splayer-Next/SPlayer-Next.exe`.
- Rechecked SHA256: `9e8168719b533c0a7940ba0e68c15071ec279ee97cf5051ef7750a0a36e1cb17`.
- Owned process PID 37348; main HWND 1248054. Client size 1280×800 physical pixels, native DPI 96.
- Fresh profile and overridden APPDATA/LOCALAPPDATA/USERPROFILE/TEMP under this folder's `fixture/`. No library folder or media server was added. Isolated onboarding completed with default language/theme.
- `capture-native.py` owns launch/proxy/normal-exit collection. Its first two foreground-gated captures failed and created no PNG. `control-owned.py` attaches only to the manifest PID after executable path/hash verification, uses separate `native-commands/` and `native-results/` queues, and captures the actual main renderer with native `PrintWindow(flags=3)`. Neither helper uses CDP or recreates the UI.
- Each successful PNG has a JSON sidecar containing timestamp, HWND/PID, client/window rectangles, DPI, capture method, image size and SHA256.
- `proxy.jsonl` records rejected external HTTP/CONNECT attempts, including updater and artwork hosts. As of the initial UI captures it contained 40 requests, all denied with 503. Proxy/environment restrictions are not an OS egress sandbox; do not claim proof that every possible direct Node/native socket was blocked.
- The historical extracted `tmp/gpui-rewrite/splayer-installed/` files are not verified against this installed archive and must not override these runtime observations.

## Close dialog: actual untouched default

File: `02-close-dialog-default.png`.
SHA256: `8cd21e8b3c88f01498db795e0017ae92d21ccdd6a67f8a682756c6cc6bf13891`.

Triggered through the actual custom titlebar X, before changing any close preference. Visually inspected at original 1280×800 pixels:

- Heading: **关闭窗口**.
- Description: **选择本次关闭要执行的操作**.
- First radio: **退出应用**, unselected.
- Second radio: **最小化到托盘**, selected.
- Checkbox: **记住我的选择，不再询问**, unchecked.
- Footer controls: **取消**, **确认**. There is also an upper-right X.
- Dialog rectangle approximately x430, y285, width420, height230; centered at (640,400). White/light surface, approximately 12px corner radius, dimmed full-client backdrop.
- Left content inset approximately20px. Radio centers (460,372), (460,404); checkbox center (460,440). Labels begin around x476.
- Cancel rectangle approximately (709,462,56,36); Confirm approximately (773,462,56,36); 8px horizontal gap. Upper-right X center approximately (820,314).
- The radio controls are simple vertically stacked rows, not large selectable cards.

All geometry above is measured by visual inspection of the native screenshot, approximately ±2px; it is not a DOM/CSS measurement. No font-family or animation-duration claim is made.

Actual Cancel was clicked through native input (command0019). The subsequent General settings screen remained accessible and showed untouched Hide/off defaults. This verifies canceling did not quit or hide the main window.

## General / System Config

Files: `03-general-initial.png`, `03-general-system-config.png`, `03b-close-action-options.png`.

The settings UI itself displays **SPlayer-Next v1.2.0** in its lower-left footer. The modal is approximately x128,y100,width1024,height600; left sidebar width280. General is labeled **常规设置**, and the section heading is **系统配置**.

Observed System Config order: 记忆窗口状态; 开启无边框窗口; 任务栏播放进度; 任务栏封面预览; 通过 Orpheus 协议唤起本应用; 关闭按钮行为; 记忆关闭选择. Protocol remains off and was not toggled.

At the captured scroll position in `03-general-system-config.png` (SHA256 `24fa01e75cab5a189fd812d1298ce57b21f9e8cd3a4395281119bf5224fda1cf`):

- **关闭按钮行为** — description **点击标题栏关闭按钮时执行的操作**. Selected value **最小化到托盘**. Row approximately x441,y383,w671,h76; select approximately x896,y404,w200,h34.
- **记忆关闭选择** — description **关闭此项后，每次点击关闭都会弹窗询问**. Switch **off**. Row approximately x441,y469,w671,h76; switch approximately x1056,y496,w40,h22. Row gap approximately10px.
- Text starts at x457 (16px row inset); labels are visually about16px and descriptions about14px. These are screenshot estimates, not font metrics.

The actual select popup (`03b-close-action-options.png`, SHA256 `cdb0542b5b3213e9f2371122b2e14baa2f06c4e52d2716f4cca22d94aee89ea3`) contains **退出应用** then **最小化到托盘**, with a right-hand check on Hide. Popup approximately x896,y443,w200,h75; two roughly34px rows with4px outer inset. Escape dismissed it without a selection change; settings X then closed the modal.

## Actual native tray root

`04-tray-probe.png` is failed evidence: Windows returned the hidden-icons chevron rectangle for the hidden app icon, so the initial right-click did not open an app menu. Do not use this image as tray UI evidence.

After clicking the observed Windows overflow chevron and re-querying the same owned icon ID3 / host HWND527918, `04-tray-root.png` shows the actual installed menu. SHA256 `d1293aa90b5e01cbba2b8591a0fb90f63dc20a000fe49ab0f42b8b624c24faf7`. The native menu is HWND7866962, rectangle [2130,823,2362,1271], DPI96; those bounds include transparent/shadow margins. The visible rounded white surface is approximately184×400 pixels, with roughly28px ordinary rows.

Actual visible order: SPlayer-Next; 添加到我喜欢; separator; 上一曲; 播放; 下一曲; separator; 顺序播放 (submenu arrow); 列表循环 (submenu arrow); separator; 开启桌面歌词; 开启灵动岛; 开启任务栏歌词; separator; 退出. No Settings item is present. The first two labels appear muted; exact enabled state is awaiting native UIA evidence. The screenshot itself contains surrounding desktop context; the UIA capture script will produce tightly bounded menu images for primary comparison.

This actual installed tray has shuffle/repeat submenus. The historical extracted bundle's checkbox shuffle / three repeat modes / Settings item are not this runtime's behavior.

## Actual native submenus

Primary tightly bounded tray captures are `04c-tray-root-native.png`, `05-tray-shuffle-submenu.png`, and `06-tray-repeat-submenu.png`. These were captured in one native operation after opening the real owned tray icon. Each submenu was independently verified as a visible HWND belonging to PID37348 before screenshot capture. The main menu root was HWND790252, screen rectangle [2130,823,2362,1271], client232×448, DPI96.

- Root PNG232×448: SHA256 `5e9361c33c118f73e97516a92618d7a977063f3f46e17c9d06f744f25e178cc6`.
- Shuffle PNG368×448: SHA256 `8ffc5014f45b531bfb383a09222e0a56ec7938f637da9c1500027cc3cbdee7d2`. The submenu visibly contains **随机播放** (empty gray radio) followed by **顺序播放** (blue selected radio). Owned submenu HWND266030, screen rectangle [2322,993,2498,1117], client176×124 including margins/shadow. In the composite screenshot the visible white surface is approximately x208,y186,w144,h80; radio centers approximately (236,212) and (236,240). Ordinary row spacing28px. The selected radio precedes the icon, followed by text.
- Repeat PNG368×448: SHA256 `ddad130ba73108e49481f3db3ca69da28ea2a441fe4a38cf89839629825cc124`. The submenu visibly contains **列表循环** (blue selected radio) followed by **单曲循环** (empty gray radio). No Off item is visible. Owned submenu HWND266056, screen rectangle [2322,1021,2498,1145], client176×124 including margins/shadow. Visible white surface approximately x208,y214,w144,h80; radio centers approximately (236,240) and (236,268).

The root's visible surface is approximately x24,y12,w184,h400 within its232×448 capture. Root text begins approximately x72; icon centers are x52. Item centers are y38,66,111,139,167,212,240,285,313,341,387. Hover row is a light-gray horizontal fill. The submenu opens rightward adjacent to the root's visible right edge at composite x208; rounded corners and soft shadows are native Chromium/Electron menu rendering. These are screenshot measurements, not implementation CSS.

UIA attempt `tray-uia.ps1` was executed but rejected with **No actual owned menu is accessible; no capture accepted**. It yielded no accepted UIA state dump. Checked radio states above are visually inspected; exact programmatic enabled/disabled state remains unverified. The muted first two root labels alone do not prove disabled state.

## Close behavior boundaries and cleanup

Accepted: default Hide selection and remember-off visuals; actual Cancel dismissed the dialog and left the main window available; actual Exit application radio selection followed by Confirm terminated the owned process normally.

Not accepted: `close-behavior.py` attempted unremembered Hide and reported `main_visible=true`, then stopped before any remember-on trials. Its fallback tray cleanup also failed. The input/precondition failure was not isolated, so this is failed automation evidence **not proof of an installed-app defect**. `close-behavior.json` preserves the failure. No remember persistence conclusion is made; `07-*`/`08-*` images were not produced.

Cleanup was then performed through separately observed real states: `09-current-before-normal-exit.png` showed Home; actual custom X opened `10-cleanup-close-dialog.png` with default Hide/off; actual Exit application radio produced `11-cleanup-quit-selected.png` (SHA256 `0ba879e9b6908bf9442d672704a160b94a2b4b241478a6ee748184ec13846246`), visibly Quit selected/remember unchecked; native command0037 clicked Confirm.

`exit.json`: timestamp2026-11-15T16:35:24+0800, PID37348, `exit_code:0`, `normal_exit_observed:true`, `remaining_owned_windows:[]`, `forced_termination:false`. `native-manifest.json` independently reports exit_code0. The original controller and attached controller naturally finish after this normal exit; their managed job outputs are collected by the parent. No force kill was used.

The isolated profile is retained as evidence. No real-user profile was loaded, no real music library/server was added, and no OS protocol/autostart control was toggled. The proxy restriction limitation remains as stated above.
