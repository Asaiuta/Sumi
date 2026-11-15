"""Independent GPUI tray-popup acceptance runner; prepare only, then run after build.

python -B .trellis/tasks/11-12-desktop-system-integration/research/p2-popup-lifecycle.py \
    --binary target/debug/lyne-desktop-gpui.exe --out <fresh-directory>

Uses the existing lifecycle Harness for isolated data, silent real audio, proxy,
owned processes and existing read-only observations. Menu actions use actual
keyboard input in the production popup, never a probe action or a fake HMENU.

At the final checkpoint inspect every PNG listed in visual-review-request.json.
Write visual-review.json with the same capture keys, each containing its sha256
and matches_expectation=true, plus root_and_submenu_visuals_reviewed=true and a
nonempty reviewer_notes string. This includes actual radio/like/highlight state;
keyboard offsets alone never satisfy the visual gate. No mouse coordinates are
used. The job waits at most --review-timeout seconds and otherwise fails closed.
"""
import argparse
import ctypes as c
from ctypes import wintypes as w
import importlib.util
import json
import os
from pathlib import Path
import shutil
import sys
import time
import traceback

from PIL import ImageGrab, ImageStat
import win32api
import win32con
import win32gui
import win32process

BASE_PATH = Path(__file__).with_name("p2-native-lifecycle.py")
SPEC = importlib.util.spec_from_file_location("p2_lifecycle", BASE_PATH)
base = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = base
SPEC.loader.exec_module(base)

# Enabled root items for the nonempty two-local-track fixture. This is an input
# plan derived from tray::menu_model, not an observation of the rendered popup.
ROOT_ORDER = ("show", "like", "previous", "play", "next", "shuffle", "repeat", "lyrics", "quit")
CHILDREN = {
    "shuffle": (("随机播放", "on"), ("顺序播放", "off"), ("心动模式", "heartbeat")),
    "repeat": (("列表循环", "all"), ("单曲循环", "one"), ("不循环", "off")),
}
CHECKS = (
    "popup_root_submenu_escape_reopen",
    "popup_keyboard_play_pause_previous_next",
    "popup_keyboard_like_visual_gate",
    "popup_keyboard_shuffle_service_state",
    "popup_keyboard_repeat_service_state",
    "popup_hidden_main_overlay_and_reopen",
    "popup_title_restores_hidden_main",
    "popup_external_owned_process_deactivation",
    "popup_quit_removes_process_windows_and_icon",
    "popup_required_screenshot_review",
)
user = c.WinDLL("user32", use_last_error=True)
user.GetDpiForWindow.argtypes = [w.HWND]
user.GetDpiForWindow.restype = w.UINT
HELPER_TITLE = "P2 Popup Owned Activation Target"


def focus_target():
    """A separate owned PID provides real external activation, not WM_ACTIVATE injection."""
    def procedure(hwnd, message, wparam, lparam):
        if message == win32con.WM_DESTROY:
            win32gui.PostQuitMessage(0)
            return 0
        return win32gui.DefWindowProc(hwnd, message, wparam, lparam)

    instance = win32api.GetModuleHandle(None)
    cls = win32gui.WNDCLASS()
    cls.hInstance = instance
    cls.lpszClassName = f"P2PopupFocusTarget-{os.getpid()}"
    cls.lpfnWndProc = procedure
    win32gui.RegisterClass(cls)
    win32gui.CreateWindowEx(0, cls.lpszClassName, HELPER_TITLE, win32con.WS_OVERLAPPEDWINDOW,
                            40, 40, 300, 160, 0, 0, instance, None)
    win32gui.PumpMessages()
    return 0


class PopupHarness(base.Harness):
    def __init__(self, args):
        super().__init__(args)
        self.activation_child = None
        self.activation_hwnd = None
        self.hidden_expected = False
        self._cleanup_quit_active = False
        self.visuals = {}
        self.report.update(
            scope="Independent GPUI popup keyboard/lifecycle checks; historical HMENU evidence is not reused as acceptance",
            expected_checks=list(CHECKS),
            popup_contract={"title": args.popup_title, "root_and_child_share_hwnd": True,
                            "root_keyboard_order_with_loaded_track": list(ROOT_ORDER),
                            "model_source": "apps/desktop-gpui/src/platform/tray.rs",
                            "navigation_source": "apps/desktop-gpui/src/platform/popup.rs",
                            "nominal_96dpi_geometry_for_review_only": {
                                "hwnd": [376, 392], "root_surface": [184, 344], "child_surface": [144, 108],
                                "root_left_depends_on_child_direction": [24, 168],
                                "note": "Compare actual surfaces with the reference, not entire HWND widths; reference uses a separate child HWND. These dimensions are not input coordinates."},
                            "input_plan_is_not_rendered_menu_evidence": True},
            runner_sha256=base.sha(__file__), base_sha256_at_import=base.sha(BASE_PATH),
            limitations=[
                "The production tray notification callback opens the popup; physical shell icon hit testing is not covered.",
                "Existing native-probe operations set up silent fixtures and read service state; no popup action probe exists here.",
                "Root/submenu are real GPUI surfaces in one owned HWND. This runner never reads or fabricates HMENU data.",
                "Input positions follow the stable model; service state/window effects and mandatory screenshot review independently verify results.",
                "No mouse positions or mouse events are used. The pointer is left where the user placed it.",
                "Screen capture is an actual foreground window crop and can include transparent margins or unrelated always-on-top occlusion; review must reject obscured controls.",
                "Whole-process CPU, engine acoustics, real Explorer restart, UIA accessibility and empty-track disabled-item behavior remain separate gates.",
                "External deactivation uses a separately owned helper PID and real foreground activation; OS denial fails the check.",
            ],
        )

    def start(self):
        super().start()
        shutil.copy2(__file__, self.out / "runner-source" / Path(__file__).name)
        self.report["current_source_hashes_not_build_attestation"] = {
            str(path.relative_to(base.ROOT)): base.sha(path)
            for path in (base.ROOT / "apps/desktop-gpui/src/platform/tray.rs",
                         base.ROOT / "apps/desktop-gpui/src/platform/popup.rs")
        }
        # Reuse real local audio; a distinct media ID makes Next/Previous observable.
        music = self.out / "music"
        shutil.copy2(music / "silence.wav", music / "second.wav")
        shutil.copy2(music / "silence.lrc", music / "second.lrc")
        self.endpoint.request("/domain/library/scan", {"path": str(music)}, timeout=30)

        def catalog():
            tracks = self.endpoint.request("/domain/library/track_summaries")["tracks"]
            return tracks if len(tracks) == 2 else None

        tracks = base.wait_for(catalog, "two distinct local fixture media IDs")
        ids = sorted(track["media_id"] for track in tracks)
        base.require(len(set(ids)) == 2, "Next/Previous fixture identities are not distinct")
        self.endpoint.request("/domain/library/queue_from_media_ids", {"media_ids": ids, "start_media_id": ids[0]}, timeout=30)
        def ready():
            state = self.endpoint.state()
            return state["is_playing"] and not state["is_loading"] and state["media_id"] == ids[0]

        base.wait_for(ready, "two-track fixture playing with first media identity settled")
        state = self.endpoint.state()
        base.require(state["repeat_mode"] == "off" and state["shuffle_mode"] == "off",
                     "Fresh mode defaults differ from initial visual expectations")
        self.report["popup_fixture"] = {"media_ids": ids, "silent": True, "state": state}
        self.activation_child = base.OwnedChild(
            Path(sys.executable), self.out / "activation-child", env=self.env,
            args=("-B", str(Path(__file__).resolve()), "--focus-target"),
        )
        self.activation_hwnd = base.wait_for(
            lambda: next(iter(base.owned_windows(self.activation_child.process.pid, title=HELPER_TITLE)), None),
            "owned hidden external activation window",
        )
        self.save()

    def popups(self):
        return base.owned_windows(self.child.process.pid, title=self.args.popup_title)

    def popup(self):
        matches = self.popups()
        base.require(len(matches) == 1, f"Expected exactly one owned popup, observed {matches}")
        hwnd = self.own(matches[0])
        base.require(win32gui.IsWindowVisible(hwnd), "Popup HWND is not visible")
        base.require(win32gui.GetForegroundWindow() == hwnd, "Popup is not the actual foreground window")
        return hwnd

    def observe_hidden(self, label):
        visible = bool(win32gui.IsWindowVisible(self.own()))
        record = {"label": label, "qpc_ns": time.perf_counter_ns(), "main_hwnd": self.window.hwnd,
                  "visible": visible, "required_hidden": self.hidden_expected}
        self.report.setdefault("main_visibility", []).append(record)
        if self.hidden_expected:
            base.require(not visible, f"Hidden main window became visible at {label}")
        return record

    def popup_key(self, vk, observe_after=True):
        hwnd = self.popup()
        self.observe_hidden(f"before-key-{vk}")
        self.report.setdefault("popup_keyboard_inputs", []).append(
            {"hwnd": hwnd, "pid": self.child.process.pid, "vk": vk, "qpc_ns": time.perf_counter_ns()})
        self.key(vk)
        if observe_after and self.child.process.poll() is None:
            self.observe_hidden(f"after-key-{vk}")

    def dismiss_menu(self):
        if not self.child or self.child.process.poll() is not None:
            return
        for _ in range(2):
            if not self.popups():
                return
            self.popup_key(win32con.VK_ESCAPE)
            time.sleep(.15)
        base.wait_for(lambda: not self.popups(), "Escape closes owned GPUI popup", seconds=3)

    def open_popup(self, *, cleanup_assistance=False):
        base.require(not cleanup_assistance or self._cleanup_quit_active,
                     "Popup activation assistance is forbidden outside cleanup")
        if cleanup_assistance and self.popups():
            matches = self.popups()
            base.require(len(matches) == 1, "Cleanup found multiple owned popup windows")
            self.activate_owned(matches[0], phase="cleanup")
        self.dismiss_menu()
        hwnd = self.own()
        self.observe_hidden("before-open-popup")
        # Reuse the actual shell icon rectangle as an anchor. No pointer movement
        # or click is synthesized, and no guessed control coordinate is used.
        icon = self.icon_rect()
        base.require(icon["present"], "Owned notification icon is absent")
        left, top, right, bottom = icon["rect"]
        x, y = (left + right) // 2, (top + bottom) // 2
        base.require(-32768 <= x <= 32767 and -32768 <= y <= 32767, "Tray anchor exceeds version-4 signed coordinate range")
        packed = (x & 0xffff) | ((y & 0xffff) << 16)
        win32gui.PostMessage(hwnd, self.tray_message, packed, (base.TRAY_ID << 16) | win32con.WM_CONTEXTMENU)
        base.wait_for(lambda: len(self.popups()) == 1, "real GPUI popup HWND appears")
        if cleanup_assistance:
            popup_hwnd = self.popups()[0]
            base.wait_for(lambda: win32gui.IsWindowVisible(self.own(popup_hwnd)), "cleanup popup becomes visible")
            self.activate_owned(popup_hwnd, phase="cleanup")
        base.wait_for(lambda: win32gui.GetForegroundWindow() == self.popups()[0] if self.popups() else False,
                      "real GPUI popup acquires foreground")
        self.popup()
        self.observe_hidden("after-open-popup")
        return self.popups()[0]

    def capture_popup(self, name, expectation):
        time.sleep(.15)
        hwnd = self.popup()
        bounds = win32gui.GetWindowRect(hwnd)
        dpi = user.GetDpiForWindow(hwnd)
        base.require(0 < bounds[2] - bounds[0] <= 2048 and 0 < bounds[3] - bounds[1] <= 2048,
                     "Popup capture dimensions exceed bounds")
        image = ImageGrab.grab(bbox=bounds, all_screens=True)
        base.require(self.popup() == hwnd and win32gui.GetWindowRect(hwnd) == bounds
                     and user.GetDpiForWindow(hwnd) == dpi, "Popup ownership/foreground/geometry changed during capture")
        base.require(sum(ImageStat.Stat(image.convert("RGB")).stddev) >= 5, "Popup screen capture is empty or flat")
        path = self.out / f"{name}.png"
        image.save(path)
        record = {"file": path.name, "sha256": base.sha(path), "hwnd": hwnd,
                  "pid": self.child.process.pid, "window_rect": list(bounds), "dpi": dpi,
                  "title": win32gui.GetWindowText(hwnd), "class": win32gui.GetClassName(hwnd),
                  "foreground": True, "main_visible": bool(win32gui.IsWindowVisible(self.own())),
                  "method": "ImageGrab actual popup HWND screen crop", "expectation": expectation,
                  "visual_review": "pending"}
        self.report["captures"][name] = record
        self.visuals[name] = record
        self.save()
        return record

    def root_target(self, role):
        base.require(role in ROOT_ORDER, f"Unknown model root item: {role}")
        if role == "quit":
            self.popup_key(win32con.VK_END)
            return
        base.require(self.endpoint.state().get("title"), "Loaded-title fixture required for root index plan")
        self.popup_key(win32con.VK_HOME)
        for _ in range(ROOT_ORDER.index(role)):
            self.popup_key(win32con.VK_DOWN)

    def child_target(self, family, label):
        self.root_target(family)
        self.popup_key(win32con.VK_RIGHT)
        self.popup_key(win32con.VK_HOME)
        labels = [item[0] for item in CHILDREN[family]]
        base.require(label in labels, f"Unknown {family} submenu label {label}")
        for _ in range(labels.index(label)):
            self.popup_key(win32con.VK_DOWN)

    def choose_menu(self, label):
        roots = {"显示主窗口": "show", "添加到我喜欢": "like", "从我喜欢中移除": "like",
                 "上一曲": "previous", "暂停": "play", "播放": "play", "下一曲": "next",
                 "开启桌面歌词": "lyrics", "关闭桌面歌词": "lyrics", "退出": "quit"}
        family = next((key for key, values in CHILDREN.items() if label in [item[0] for item in values]), None)
        role = roots.get(label)
        base.require(family is not None or role is not None, f"Unsupported menu input plan: {label}")
        before = self.endpoint.state() if role != "quit" and self.endpoint and not self.endpoint.failed else None
        hwnd = self.open_popup()
        if family:
            self.child_target(family, label)
        else:
            self.root_target(role)
        number = len(self.report["menus"]) + 1
        expected = f"Keyboard highlight is on {label!r}; " + (
            f"the {family} submenu is visible with three options and the radio mark matches service state {before.get(family + '_mode')!r}."
            if family else "the real root popup has the expected text/icon and selected row."
        )
        if role == "show":
            expected = "Keyboard highlight is on the loaded track title, the first enabled root row (Show main window)."
        record = {"hwnd": hwnd, "requested_label": label, "input_plan_root_role": role or family,
                  "input_plan_child": label if family else None, "state_before": before,
                  "selection_verification": "Independent effect plus screenshot review required; keyboard plan is not observed selection."}
        self.report["menus"].append(record)
        record["capture"] = self.capture_popup(f"selection-{number:02}", expected)
        self.save()
        if role == "show":
            self.hidden_expected = False
        self.popup_key(win32con.VK_RETURN, observe_after=role != "quit")
        base.wait_for(lambda: not self.popups() if self.child.process.poll() is None else True,
                      "action closes popup")
        record["popup_closed_after_return"] = True
        return record

    def inspect_mode(self, family, expected, name):
        labels = dict((mode, label) for label, mode in CHILDREN[family])
        self.open_popup()
        self.child_target(family, labels[expected])
        result = self.capture_popup(name,
            f"{family} submenu has three options. Actual checked radio is {labels[expected]!r}; keyboard highlight is on the same row. Root mode label agrees.")
        self.dismiss_menu()
        return result

    def navigation(self, evidence):
        self.open_popup()
        self.root_target("show")
        evidence["root"] = self.capture_popup("root-initial", "Actual root contains the loaded title, Like, Previous, Pause, Next, Shuffle, Repeat, Desktop lyrics and Quit with separators/icons; title is highlighted.")
        self.root_target("shuffle")
        self.popup_key(win32con.VK_RIGHT)
        evidence["shuffle"] = self.capture_popup("submenu-shuffle-initial", "Shuffle submenu is visible beside root, in order 随机播放/顺序播放/心动模式; 随机播放 highlighted, 顺序播放 radio selected.")
        hwnd = self.popup()
        self.popup_key(win32con.VK_ESCAPE)
        base.require(self.popup() == hwnd, "First Escape should return from child to the same root HWND")
        evidence["escaped_child"] = self.capture_popup("root-after-child-escape", "Shuffle child surface is gone; root remains visible with shuffle row selected.")
        self.root_target("repeat")
        self.popup_key(win32con.VK_RIGHT)
        evidence["repeat"] = self.capture_popup("submenu-repeat-initial", "Repeat submenu is visible, in order 列表循环/单曲循环/不循环; 列表循环 highlighted, 不循环 radio selected.")
        self.popup_key(win32con.VK_LEFT)
        evidence["left_child"] = self.capture_popup("root-after-child-left", "Repeat child surface is gone after Left; root remains visible with repeat row selected.")
        self.popup_key(win32con.VK_ESCAPE)
        base.wait_for(lambda: not self.popups(), "Escape closes root popup")
        self.open_popup()
        evidence["reopened"] = self.capture_popup("root-reopened", "Real root popup reopened after Escape, with full uncorrupted menu and correct current state.")
        self.dismiss_menu()

    def playback(self, evidence):
        evidence["before"] = self.endpoint.state()
        base.require(evidence["before"]["is_playing"], "Fixture must be playing before menu Pause")
        evidence["pause"] = self.choose_menu("暂停")
        base.wait_for(lambda: self.endpoint.state()["is_paused"], "popup Pause reaches service state")
        evidence["paused"] = self.endpoint.state()
        evidence["play"] = self.choose_menu("播放")
        base.wait_for(lambda: self.endpoint.state()["is_playing"], "popup Play reaches service state")
        original = self.endpoint.state()["media_id"]
        ids = self.report["popup_fixture"]["media_ids"]
        base.require(original == ids[0], "Transport test did not begin at the first queued fixture")

        def settled(media_id):
            state = self.endpoint.state()
            return state["media_id"] == media_id and state["is_playing"] and not state["is_loading"]

        evidence["next"] = self.choose_menu("下一曲")
        base.wait_for(lambda: settled(ids[1]), "popup Next settles on second distinct media ID")
        evidence["after_next"] = self.endpoint.state()
        evidence["previous"] = self.choose_menu("上一曲")
        base.wait_for(lambda: settled(original), "popup Previous settles on original media ID")
        evidence["after_previous"] = self.endpoint.state()

    def likes(self, evidence):
        evidence["add"] = self.choose_menu("添加到我喜欢")
        time.sleep(.5)
        self.open_popup()
        self.root_target("like")
        evidence["liked"] = self.capture_popup("like-added", "Like item now reads 从我喜欢中移除 with the liked icon; this must be independently verified from pixels.")
        self.dismiss_menu()
        evidence["remove"] = self.choose_menu("从我喜欢中移除")
        time.sleep(.5)
        self.open_popup()
        self.root_target("like")
        evidence["unliked"] = self.capture_popup("like-removed", "Like item returns to 添加到我喜欢 with the unliked icon.")
        self.dismiss_menu()
        evidence["verification"] = "Provisional until required screenshot review; service playback snapshot does not expose likes."

    def modes(self, family, evidence):
        field = family + "_mode"
        order = ("on", "heartbeat", "off") if family == "shuffle" else ("all", "one", "off")
        labels = dict((mode, label) for label, mode in CHILDREN[family])
        evidence["transitions"] = []
        for mode in order:
            before = self.endpoint.state()
            base.require(before[field] != mode, f"{family} transition would not change state")
            record = {"before": before, "expected": mode}
            evidence["transitions"].append(record)
            record["menu"] = self.choose_menu(labels[mode])
            base.wait_for(lambda: self.endpoint.state()[field] == mode, f"popup {family} sets service state to {mode}")
            record["after"] = self.endpoint.state()
            record["radio_capture"] = self.inspect_mode(family, mode, f"{family}-checked-{mode}")

    def hidden_overlay(self, evidence):
        self.hide(repeat=True)
        self.hidden_expected = True
        self.observe_hidden("hidden-before-popup")
        self.open_popup()
        evidence["hidden_root"] = self.capture_popup("hidden-main-root", "Popup is visible and complete while the main window remains hidden; current track/root labels are intact.")
        self.dismiss_menu()
        evidence["overlay_on"] = self.choose_menu("开启桌面歌词")
        evidence["opened"] = base.wait_for(self.overlays, "popup action opens actual desktop lyric window")
        base.require(all(win32gui.IsWindowVisible(self.own(hwnd)) for hwnd in evidence["opened"]), "Desktop lyric HWND is not visible")
        self.observe_hidden("after-overlay-open")
        evidence["overlay_off"] = self.choose_menu("关闭桌面歌词")
        base.wait_for(lambda: not self.overlays(), "popup action closes actual desktop lyric window")
        self.observe_hidden("after-overlay-close")
        self.open_popup()
        evidence["reopened"] = self.capture_popup("hidden-main-popup-reopened", "Root popup reopens after overlay closes; item reads 开启桌面歌词 and main window remains hidden.")
        self.dismiss_menu()
        self.observe_hidden("after-hidden-popup-dismiss")

    def show_hidden(self, evidence):
        base.require(self.hidden_expected, "Show test requires preceding hidden main window")
        self.observe_hidden("before-title-restore")
        # Keep hidden assertions through popup opening and navigation; only the
        # actual title activation may show main. Verify its effect independently.
        evidence["menu"] = self.choose_menu("显示主窗口")
        base.wait_for(lambda: win32gui.IsWindowVisible(self.own()), "popup title restores main visibility")
        base.wait_for(lambda: win32gui.GetForegroundWindow() == self.own(), "popup title restores main foreground")
        evidence["window"] = self.window.metadata()
        self.capture("main-restored-by-popup", wait_seconds=3)

    def activation_owned(self):
        child, hwnd = self.activation_child, self.activation_hwnd
        base.require(child is not None and child.process.poll() is None and win32gui.IsWindow(hwnd), "Activation helper exited")
        base.require(win32process.GetWindowThreadProcessId(hwnd)[1] == child.process.pid,
                     "Activation target no longer belongs to owned helper PID")
        return hwnd

    def deactivation(self, evidence):
        self.hide()
        self.hidden_expected = True
        self.open_popup()
        evidence["before"] = self.capture_popup("popup-before-external-activation", "Popup is visible before a different owned process takes foreground; main remains hidden.")
        hwnd = self.activation_owned()
        win32gui.ShowWindow(hwnd, win32con.SW_SHOWNORMAL)
        win32gui.SetForegroundWindow(hwnd)
        base.wait_for(lambda: win32gui.GetForegroundWindow() == self.activation_owned(), "external owned process acquires foreground")
        base.wait_for(lambda: not self.popups(), "real external activation dismisses popup")
        self.observe_hidden("after-external-deactivation")
        evidence["external_pid"] = self.activation_child.process.pid
        evidence["external_hwnd"] = hwnd
        evidence["foreground"] = win32gui.GetForegroundWindow()
        evidence["popup_windows"] = self.popups()
        self.open_popup()
        evidence["reopened"] = self.capture_popup("popup-after-external-activation", "Popup reopens normally after external activation; main is still hidden.")
        self.dismiss_menu()
        win32gui.ShowWindow(self.activation_owned(), win32con.SW_HIDE)

    def visual_review(self, evidence):
        base.require(self.visuals, "No actual popup images to review")
        request = {"status": "waiting", "timeout_seconds": self.args.review_timeout,
                   "review_file": "visual-review.json",
                   "captures": {name: {"file": item["file"], "sha256": item["sha256"],
                                       "expectation": item["expectation"]}
                                for name, item in self.visuals.items()},
                   "required_top_level": {"root_and_submenu_visuals_reviewed": True, "reviewer_notes": "Nonempty visual findings"},
                   "required_per_capture": ["sha256", "matches_expectation"]}
        self.report["visual_checkpoint"] = request
        (self.out / "visual-review-request.json").write_text(json.dumps(request, ensure_ascii=False, indent=2), encoding="utf-8")
        self.save()
        print(json.dumps({"event": "review-actual-popup-images", "out": str(self.out),
                          "request": "visual-review-request.json", "count": len(self.visuals)}, ensure_ascii=False), flush=True)
        path = self.out / "visual-review.json"
        base.wait_for(path.is_file, "mandatory screenshot-bound popup review", seconds=self.args.review_timeout)
        reviewed = json.loads(path.read_text(encoding="utf-8-sig"))
        evidence["review"] = reviewed
        evidence["review_sha256"] = base.sha(path)
        base.require(reviewed.get("root_and_submenu_visuals_reviewed") is True, "Actual root/submenu visual review missing")
        base.require(isinstance(reviewed.get("reviewer_notes"), str) and reviewed["reviewer_notes"].strip(), "Visual review needs findings")
        captures = reviewed.get("captures", {})
        base.require(set(captures) == set(self.visuals), "Visual review must cover every actual popup capture")
        for name, item in self.visuals.items():
            verdict = captures[name]
            base.require(verdict.get("sha256") == item["sha256"] == base.sha(self.out / item["file"]),
                         f"Visual review hash mismatch for {name}")
            base.require(verdict.get("matches_expectation") is True, f"Actual popup image does not satisfy {name}: {item['expectation']}")
            item["visual_review"] = "passed"
        request["status"] = "reviewed"
        request["review_sha256"] = evidence["review_sha256"]

    def cleanup_quit(self):
        self.hidden_expected = False
        if self.window:
            record = {"method": "Actual popup keyboard End then Return; cleanup is not acceptance evidence",
                      "activation_assistance_allowed": True}
            self.report["cleanup_normal_quit"] = record
            self._cleanup_quit_active = True
            try:
                record["hwnd"] = self.open_popup(cleanup_assistance=True)
                self.root_target("quit")
                try:
                    record["capture"] = self.capture_popup("cleanup-quit", "Quit is highlighted before cleanup activation.")
                except Exception as error:
                    record["capture_error"] = f"{type(error).__name__}: {error}"
                self.popup_key(win32con.VK_RETURN, observe_after=False)
            finally:
                self._cleanup_quit_active = False

    def cleanup(self):
        helper_error = None
        if self.activation_child:
            try:
                self.activation_child.close(graceful=lambda: win32gui.PostMessage(self.activation_owned(), win32con.WM_CLOSE, 0, 0))
            except Exception as error:
                helper_error = f"{type(error).__name__}: {error}"
            self.report["activation_exit"] = self.activation_child.exit
        super().cleanup()
        if helper_error:
            self.report["cleanup_errors"].append("Activation helper cleanup: " + helper_error)
        exits = [self.report.get("exit"), *self.report.get("secondary_exits", [])]
        if self.activation_child:
            exits.append(self.report.get("activation_exit"))
        clean = bool(exits) and all(item and item.get("code") == 0 and not item.get("terminated_by_harness") for item in exits)
        checks = self.report["checks"]
        complete = [item["name"] for item in checks] == list(CHECKS) and all(item["passed"] for item in checks)
        reviewed = self.report.get("visual_checkpoint", {}).get("status") == "reviewed"
        self.report["status"] = "passed_popup_checks_and_visual_review" if complete and clean and reviewed and not self.report.get("cleanup_errors") and "fatal" not in self.report else "failed_popup_checks"
        self.report["completed_check_count"] = len(checks)
        self.report["expected_check_count"] = len(CHECKS)
        self.save()


def main():
    if sys.argv[1:] == ["--focus-target"]:
        return focus_target()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=base.ROOT / "target/debug/lyne-desktop-gpui.exe")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--popup-title", default="SPlayer-Next Tray Menu")
    parser.add_argument("--review-timeout", type=float, default=300)
    args = parser.parse_args()
    base.require(10 <= args.review_timeout <= 600, "Review timeout must be 10..600 seconds")
    base.dpi_aware()
    harness = PopupHarness(args)
    try:
        harness.start()
        operations = (harness.navigation, harness.playback, harness.likes,
                      lambda evidence: harness.modes("shuffle", evidence),
                      lambda evidence: harness.modes("repeat", evidence),
                      harness.hidden_overlay, harness.show_hidden, harness.deactivation,
                      harness.quit, harness.visual_review)
        for name, operation in zip(CHECKS, operations):
            if not harness.check(name, operation):
                break
    except BaseException as error:
        harness.report["fatal"] = f"{type(error).__name__}: {error}"
        harness.report["traceback"] = traceback.format_exc()
    finally:
        harness.cleanup()
    print(json.dumps({"status": harness.report["status"], "result": str(harness.out / "result.json")}, ensure_ascii=False), flush=True)
    return 0 if harness.report["status"] == "passed_popup_checks_and_visual_review" else 1


if __name__ == "__main__":
    raise SystemExit(main())
