# Vendored dependencies

## gpui-base 0.9.1

This directory contains the complete crates.io publication of `gpui-base` 0.9.1, with the local fixes listed below. It is a single-crate patch, not a checkout of the upstream workspace.

- Upstream repository: https://github.com/longbridge/gpui-kit
- Published source commit: `39ab849a93b5f15507b969164d49891db8d5b470`
- Upstream subdirectory: `crates/base`
- Package download: https://static.crates.io/crates/gpui-base/gpui-base-0.9.1.crate
- Archive SHA-256: `f3e9ae5237737cfd110d0ff513fcd9c20f97d98ebabd0a73164068177f0aca4f`
- Original archive: 1,097,306 bytes compressed; 228 regular files / 5,326,000 uncompressed bytes.
- Original per-file sizes and SHA-256 values: [gpui-base-source.json](./gpui-base-source.json).
- Published VCS record: [gpui-base/.cargo_vcs_info.json](./gpui-base/.cargo_vcs_info.json).
- License: [Apache-2.0](./gpui-base/LICENSE-APACHE), copyright 2024–2026 Longbridge. The publication contains no separate NOTICE file. Modified source files carry local change notices.

The package was provisioned from the verified archive, with path validation and no registry writes. All original publication files are retained. Cargo's installation-only `.cargo-ok` marker is not part of the archive and is not vendored. The normalized `Cargo.toml` is retained: it has no external relative path/workspace dependency or build script. `Cargo.toml.orig` is provenance only and must not replace it.

## Local changes (2026-11-17)

The initial patch covered four source files. The current delta also includes
`popup.rs` and `positioner.rs`, documented below; original publication hashes remain the baseline.

The slider delta now also centralizes track/thumb mouse drag handling. Loss of
the held left button cancels local and GPUI ownership, emits Cancel once and
rejects a late MouseUp without committing. Transport sliders additionally cancel
on window deactivation. The complete slider module passes 23/23 tests on
2026-11-17, including button-loss cancellation followed by a fresh successful
gesture. This test result does not establish native physical-input acceptance;
the prior 4:12-preview/23:33-release failure remains in the toolbox evidence.
The run uses the documented profile/feature flags with the existing
`target/gpui-base-tests` cache. Publication hashes remain original, not patched.

1. `gpui-base/src/input/base/state.rs`: cancel transient selection dragging on blur, window deactivation and loss of visibility. Cancel AutoScroll and drag anchors without changing text, selections, scroll offset or undo history. Gate all production caret-start paths on visible + active + input/editor-menu logical focus. Preserve the editor completion/code-action menu's existing logical-focus behavior, but do not allow it to keep timers running in a hidden window. The visibility observer uses GPUI's cache after `Window::refresh_visibility` updates it. Five regressions live in the same file under `p2_input_lifecycle_tests`. Two existing caret input tests now activate their test window through the real platform callback before dispatching input; their visible-state assertions and clock advances are unchanged.
2. `gpui-base/src/input/base/blink_cursor.rs`: add the crate-private `start_if_stopped` lifecycle operation, using the existing `last_activity` ownership state. A running or idle-timeout caret keeps its phase and activity deadline; a truly stopped caret resumes. The input state's single presentation/focus gate calls this for lifecycle notifications and keeps `start` for explicit input focus. A timer regression checks repeated resume during a 300 ms pause without delaying its deadline, preserves a live hidden phase, and resumes after stop. No duplicated running flag or public API is introduced.
3. `gpui-base/src/text/text_view.rs`: make the existing stateless Markdown regression include the package's `../../README.md` instead of `../../../../README.md`, which escapes the published crate. That existing test checks render settling and has no document-content snapshot.
4. `gpui-base/src/slider.rs`: add public `SliderState::cancel_drag()` to silently clear mouse/touch interaction ownership without changing value, percentage, bounds, range or step, and without emitting Change or Release. This is separate from normal `handle_release`, whose commit semantics remain unchanged. Two new regressions exercise real track/thumb MouseDown/MouseMove events and TouchDrag events; the complete slider module passes 21/21 with no ignored tests.

The input regressions use real mouse events and the production platform visibility, activation and draw-delivered blur callbacks. They first prove AutoScroll is active and actually moves the scroll offset over two 16 ms ticks, then check cancellation, retained text/all selections (including direction), stable scrolling, Undo/Redo, and no automatic drag resumption. Caret tests count BlinkCursor notifications before and after suspension. Editor-menu setup uses the public `present_completion_items` API. No synthetic MouseUp or direct invocation of the new cancellation helper is used.

The slider cancellation is paired with application lifecycle handling: `ValueSlider` cancels its local preview and underlying `SliderState` on visibility loss, inactive-view transitions and its hidden-render fallback. The main-window Hide transaction also calls GPUI `App::stop_active_drag(window)` and `Window::release_pointer()` before native hiding. `stop_active_drag` clears App-wide internal drag state; its window argument does not filter drag ownership. It belongs to the single main-window Hide owner, not every slider observer. Local `cancel_drag` alone does not stop future GPUI DragMove delivery; view switching or native minimization without that owner's cancellation is not claimed as fully covered here. No synthetic MouseUp, replacement slider entity, or filtering of otherwise legitimate Release events is used by production cancellation.

The new mouse regression first proves a live GPUI drag and value-change events for both the track and thumb. It then stops the global drag, delivers the platform visibility callback to cancel the slider, restores visibility, and sends an unpressed mouse move before a late MouseUp. This ordering prevents MouseUp itself from concealing a leaked global drag. It checks retained value/percentage, no cancellation or late-release event, and one Release from a fresh gesture. The touch regression checks that cancellation rejects late Moved/Ended events from the old gesture. These deterministic test-platform events are not Windows runtime acceptance.

This patch does not replace the application's Windows native-menu cancellation or claim to own the detached task which opens a native menu.

## EQ slider terminal events (2026-11-16)

The fourth source delta, `gpui-base/src/slider.rs`, also distinguishes a cancelled touch gesture from a completed edit. `SliderEvent::Cancel` is emitted once for a claimed `TouchPhase::Cancelled`; the handler clears local mouse/touch ownership, stops GPUI's active drag and releases its pointer hitbox without changing the value. `Window::release_pointer()` clears GPUI capture state; this is not a claim about Win32 `ReleaseCapture`. Duplicate cancellation and late touch move/end events stay silent. The public `cancel_drag()` remains silent for lifecycle owners. Event consumers must handle the new Cancel variant without committing their preview.

A successful accessibility Increment/Decrement now emits Change followed by one Release. A discrete step is a complete edit, so a consumer using Change for transient preview and Release for persistence must receive both events. No-op endpoint steps and invalid values remain silent. The former `an_accessibility_step_reports_a_change` expectation intentionally changed to the complete-edit contract; the replacement checks event order, final values, endpoint silence and no extra Release from a later `handle_release` call.

Before the production change, the complete slider scope ran 22 tests: 20 passed and these two regressions failed (job `pwsh-b034dc1a06b44f9a`, exit 1):

- `a_touch_cancel_is_not_a_release_and_rejects_late_events` delivered real test-platform TouchDrag Started/Moved/Cancelled events. The old implementation produced `[change, change, release]` instead of `[change, change, cancel]`; the test does not pre-clear state through the cancellation helper. It also covers duplicate/late events, retained value and a fresh successful touch gesture.
- `an_accessibility_step_reports_one_complete_edit` called the production `step_thumb` entry used by the accessibility callbacks. The old implementation produced only `Change(100)` instead of Change followed by Release. This is not an end-to-end UIA action-dispatch test.

The former F: build cache no longer existed. This follow-up uses a separate workspace target and the unchanged published manifest/lockfile; it does not launch a native UI or rerun audio/performance validation:

```powershell
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:CARGO_PROFILE_TEST_INCREMENTAL = 'false'
$env:CARGO_BUILD_JOBS = '2'
pwsh -NoProfile -File scripts/cargo.ps1 test --manifest-path vendor/gpui-base/Cargo.toml --locked --lib --no-default-features --features test-support --target-dir target/gpui-base-tests slider::tests -- --test-threads=1
```

After the production fix, the same complete slider scope passed 22/22 tests with zero ignored (job `pwsh-05d36f1dfdf443ce`, exit 0). The failed pre-fix run remains a distinct record; the fixed tests did not weaken their event-order, late-event or retained-value assertions.

An entire-file `rustfmt --edition 2024 --check` reports five pre-existing formatting hunks in the 2026-11-15 mouse/touch regressions and no new formatting hunk. Those unrelated lines remain unchanged; `git diff --check` passes. The package manifest, lockfile, original source manifest and other vendored source files are unchanged by this follow-up.

## Anchored popup geometry (2026-11-25)

`src/popup.rs` forwards the trigger's measured bounds to its Positioner and uses
post-layout bounds to resolve corner anchors. `src/positioner.rs` reads shared
anchor bounds during prepaint, after the trigger or parent menu row has been
measured, avoiding a stale/default anchor in the opening frame. The
`tracked_side_bounds(Rc<Cell<Bounds<Pixels>>>)` builder is public so the application's
window-owned recursive menu can anchor each submenu to its measured parent row.
The default builder behavior and placement/flip policy are unchanged.

All manual Cargo commands now run through `scripts/cargo.ps1` from the repository
root with the MSVC environment initialized by the desktop build scripts. Cargo
home, temporary files and targets stay inside the main checkout. The older test
results below are historical receipts, not validation of the current delta.
Current application/native evidence is linked from
[the structural audit completion record](../.trellis/research/11-24-gpui-structural-audit/completion.md).

## Integration and validation

The integrating agent owns root `[patch.crates-io]` and workspace `exclude` changes. The expected target is `gpui-base = { path = "vendor/gpui-base" }`; exclude that crate from the application workspace so its published lockfile can drive standalone tests. Keep the original package manifest and lockfile unchanged unless an independently diagnosed compatibility issue requires an explicitly documented patch.

No Cargo command was run by the vendor implementation agent. The integrating agent's first standalone test compilation without `--features test-support` failed with five E0433 errors: existing tests in a11y_disabled, dialog, slider and toolbar refer to `crate::test_support`, which `lib.rs` gates on the crate's own feature. This is a test-facility configuration error, not a production regression; no source or test expectations were changed to make it pass. The earlier claim that the gpui dev dependency's test-support feature alone was sufficient is withdrawn. Even a name-filtered `--lib` test compiles the other test modules, so every command below explicitly enables `gpui-base/test-support`.

The integrating agent reports all five new lifecycle regressions passing. The first whole `input::state::tests` run passed 226 of 228 tests; the two failing existing tests were `test_consumed_keystrokes_keep_cursor_visible` and `test_mouse_down_shows_cursor_like_a_cursor_move`. Static inspection classified these failures as missing fixture preconditions: `TestWindow::is_active` returns false at construction, `Window::new` copies that value into its active cache, and `TestPlatform::open_window` does not activate the window. `setup_cursors` only sets text/selection. Both keyboard dispatch and simulated mouse input deliver directly to the target window without activation. Thus these caret tests were sending input to an inactive window while expecting a visible caret.

Only those two setups now call `window.activate_window()`, drain the executor with `run_until_parked`, and assert `window.is_window_active()` before the original cursor setup. This exercises `TestPlatform::set_active_window` and the production activation callback, which updates the active cache before observers run. No caret expectation, clock duration, production gate, or common fixture was weakened.

The second centralized module run still passed only 226/228: both failures moved to the original 300 ms / 400 ms hidden-phase assertions. Activation was necessary but did not fully fix the tests. Source inspection identified a further callback-ordering defect: `Window::focus` updates focus and requests a refresh, while `Window::draw` dispatches `on_focus` at the end of the frame. Explicit input focus first starts the cursor, and an input gesture pauses it for 300 ms; the later `on_focus` starts it again, clearing `paused` and replacing that delay with the default 500 ms interval. The original publication also unconditionally starts the cursor in `on_focus`; an inactive test window suppressed that callback and concealed the conflict. This is an existing upstream ordering defect exposed by the corrected fixture, not evidence that the 300/400 ms assertions should change. The fixture uses Base `Theme::default` (500 ms blink, 300 ms pause), not a system caret policy.

The local production correction now uses `start_if_stopped` for lifecycle synchronization. The state helper has one unchanged visible/active/logical-focus condition: a false condition stops the caret; explicit focus (`restart=true`) still calls `start`; focus/activation/visibility/menu-blur notifications (`restart=false`) call `start_if_stopped`. This preserves a queued input pause and makes repeated resume notifications idempotent. The original assertions and clock durations remain unchanged. The added timer regression exercises the original pause boundary and stop/resume behavior directly. The centralized third run passed all 228 input-state tests, all 20 BlinkCursor tests, and the one Markdown fixture test (249 total, zero failures/ignored in these scopes). Logs are retained under the desktop system integration task as `research/p2-input-{module,blink,markdown}-03.log`; managed job `pwsh-8d94de1878594d3e` exited 0. The source audit at that validated snapshot found all 228 publication files present, no extras or missing files, and exactly the first three source deltas listed above. This 249-test result predates the slider patch and does not validate it. Real Windows Cookie-drag/hide subsequently passes five bounded checks in `research/p2-cookie-03/result.json`: actual numbered-text autoscroll, hide while held, release on an owned helper, second-instance restore, five-second visible stability, retained Undo/Redo, and normal popup Quit. Native accessibility is explicitly activated. The first real run exposed an application bug: sibling login dialogs reused layer 0, duplicating the effective `dialog-0` accessibility/focus-trap ID. Two application layer assignments fix it; no fifth vendor source file is modified. Failed runs remain preserved. This runtime evidence does not establish the exact hidden-boundary scroll offset or selection direction.

The final bounded review subsequently found that clearing only the application's slider `dragging` flag left `SliderState` and GPUI's active drag alive. An unpressed mouse move after restoring the window could resume value changes, and a late MouseUp could commit a seek or volume command. The fourth source delta and paired application changes address that path. The implementation agent ran no Cargo command for this correction. The first slider module run passed 20/21: the new touch fixture never established a drag. Diagnostic output proved that its ordinary block layout placed the absolute touch hitbox at y=40 below the 0..40 track, so the start at (40,20) could not hit it. The fixture now uses the application's centered-flex track layout; no production touch behavior or cancellation assertion was changed, and temporary diagnostics were removed. The second complete module run passes 21/21 (job `pwsh-af03fa97a7ce4995`, log `research/p2-slider-tests-02.log`). All 228 publication files remain, with exactly the four declared source changes. The slider application snapshot passes formatting and strict Clippy, then 566 lyne-app and 120 desktop tests with `--test-threads=1` (two device-dependent tests remain ignored), and builds the native-probe executable (job `pwsh-f014c7ab06c54c08`, exit 0). An earlier parallel run failed the unchanged load-admission stress test at 49/50; the original assertion passed in an isolated recheck and in the complete serial run. That scheduling-sensitive failure is preserved in the P2 validation record, not represented as fixed. The prior 249 input tests remain evidence for the unchanged input sources. Real hide/restore during a slider drag remains unverified on Windows.

`#[gpui::test]` uses the test platform and deterministic executor; these regressions do not launch a native window/GPU. The full published dev-dependency set is still resolved/compiled (including Criterion, gpui-fast-platform and reqwest-client), so the first build can download more dependencies and consume significant disk space.

From the application workspace root, after the root workspace exclusion is installed, keep the same target directory and profile settings across all invocations to reuse the centralized build artifacts:

```powershell
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:CARGO_PROFILE_TEST_INCREMENTAL = 'false'
pwsh -NoProfile -File scripts/cargo.ps1 test --manifest-path vendor/gpui-base/Cargo.toml --locked --lib --no-default-features --features test-support --target-dir target/gpui-base-tests p2_input_lifecycle_ -- --list
pwsh -NoProfile -File scripts/cargo.ps1 test --manifest-path vendor/gpui-base/Cargo.toml --locked --lib --no-default-features --features test-support --target-dir target/gpui-base-tests p2_input_lifecycle_ -- --test-threads=1
```

The first command must list exactly five lifecycle tests. Recheck the entire 228-test input-state module after the fixture and production corrections, then the BlinkCursor test module (including the new timer regression), followed by the existing Markdown fixture test:

```powershell
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:CARGO_PROFILE_TEST_INCREMENTAL = 'false'
pwsh -NoProfile -File scripts/cargo.ps1 test --manifest-path vendor/gpui-base/Cargo.toml --locked --lib --no-default-features --features test-support --target-dir target/gpui-base-tests input::state::tests -- --test-threads=1
pwsh -NoProfile -File scripts/cargo.ps1 test --manifest-path vendor/gpui-base/Cargo.toml --locked --lib --no-default-features --features test-support --target-dir target/gpui-base-tests input::blink_cursor::tests -- --test-threads=1
```

```powershell
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:CARGO_PROFILE_TEST_INCREMENTAL = 'false'
pwsh -NoProfile -File scripts/cargo.ps1 test --manifest-path vendor/gpui-base/Cargo.toml --locked --lib --no-default-features --features test-support --target-dir target/gpui-base-tests stateless_markdown_with_rebuilt_parser_settles -- --test-threads=1
```

The additional slider check passes and uses the same feature, profile and target directory:

```powershell
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:CARGO_PROFILE_TEST_INCREMENTAL = 'false'
pwsh -NoProfile -File scripts/cargo.ps1 test --manifest-path vendor/gpui-base/Cargo.toml --locked --lib --no-default-features --features test-support --target-dir target/gpui-base-tests slider::tests -- --test-threads=1
```

The target path remains inside the main checkout, as required by the repository cache policy. Keep `--locked` to expose resolution changes instead of silently rewriting the publication's lockfile. Do not format the whole vendor crate: preserve unrelated published source formatting. After the targeted tests, run the existing input-state test module to check focus, selection and undo compatibility, then validate the application through its patched dependency graph.
