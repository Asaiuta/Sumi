"""Prepared native close-UI runner; not executed during preparation.

Run with F:/Python/python.exe from the repository root, using a fresh --out.
The first actual close-dialog screenshot is a mandatory visual checkpoint. Write
<out>/layout-review.json while this managed job waits (default 180 seconds):
{
  "screenshot_sha256": "<sha from result.json captures.01-close-default>",
  "reviewed_default_hide_selected": true,
  "reviewed_remember_unchecked": true,
  "dialog_bounds": [430, 284, 420, 232],
  "points": {"quit": [460, 372], "hide": [460, 404], "remember": [459, 440],
             "cancel": [737, 480], "confirm": [801, 480]}
}
Coordinates in that example are hypotheses only. Use the actual captured Lyne
frame to supply centers and rectangle. No unreviewed modal coordinates are used.
The reviewed control patches are then independent visual baselines for detecting
selection changes, cancellation rollback and restored default presentation.

Only the existing Harness performs fixture setup and lifetime/second-instance
operations. All close dialog actions below use actual foreground mouse input;
no product action is invoked through a probe. Normal cleanup uses the existing
real native tray-menu owner/callback and keyboard selection, not physical tray
hit testing. Preferences are read only by this runner.
"""
import argparse
import ctypes as c
from ctypes import wintypes as w
import importlib.util
import json
from pathlib import Path
import shutil
import sys
import time
import traceback

from PIL import Image, ImageChops, ImageStat
import win32api
import win32con
import win32gui
import win32process

BASE_PATH = Path(__file__).with_name("p2-native-lifecycle.py")
SPEC = importlib.util.spec_from_file_location("p2_lifecycle", BASE_PATH)
base = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = base
SPEC.loader.exec_module(base)

CHECKS = (
    "default_dialog_cancel_without_persistence",
    "quit_and_remember_cancel_rolls_back",
    "unremembered_hide_restore_prompts_again",
    "remembered_hide_persists_and_skips_dialog",
    "real_tray_quit_and_owned_cleanup",
)
user = c.WinDLL("user32", use_last_error=True)
kernel = c.WinDLL("kernel32", use_last_error=True)
user.AttachThreadInput.argtypes = [w.DWORD, w.DWORD, w.BOOL]
user.AttachThreadInput.restype = w.BOOL
user.GetDpiForWindow.argtypes = [w.HWND]
user.GetDpiForWindow.restype = w.UINT
kernel.GetCurrentThreadId.restype = w.DWORD


def mean_difference(left, right):
    return sum(ImageStat.Stat(ImageChops.difference(left.convert("RGB"), right.convert("RGB"))).mean) / 3


class CloseUiHarness(base.Harness):
    def __init__(self, args):
        super().__init__(args)
        self.points = self.dialog_bounds = self.baseline_dialog = self.baseline_controls = None
        self.report.update(
            scope="Actual Lyne close-dialog input, cancel persistence, hide/second-instance restore and remembered choice",
            expected_checks=list(CHECKS),
            limitations=[
                "First dialog coordinates and default radio/checkbox states require screenshot-bound visual review.",
                "Subsequent state checks compare actual control pixels; this is not a screen-reader or OCR test.",
                "The imported Harness uses generated silent audio and a native-probe build for fixture setup only.",
                "Tray Quit reuses the production notification callback plus actual native menu keyboard input; physical tray hit testing is not claimed.",
                "Remember persistence is verified in the serialized isolated preference file and across hide/restore, not a full primary-process restart.",
                "Automatic Hide timing observations cannot prove that no transient frame was ever presented.",
            ],
        )
        self.report["preference_contract"] = {
            "path": "data/preferences.json", "close_action": ["hide", "quit"],
            "remember_close_choice": "bool", "missing_defaults": {"close_action": "hide", "remember_close_choice": False},
            "source": "apps/desktop-gpui/src/preferences.rs; #[serde(default)] and CloseAction snake_case",
        }
        self.report["runner_sha256"] = base.sha(__file__)
        self.report["base_sha256_at_import"] = base.sha(BASE_PATH)

    def capture_image(self, name):
        self.capture(name, wait_seconds=3)
        record = self.report["captures"][name]
        base.require(record.get("status") == "captured", f"No valid actual frame for {name}")
        image = Image.open(self.out / record["file"]).convert("RGB")
        base.require(image.size == (1280, 800), "Screenshot dimensions changed from reviewed 1280x800")
        return image

    def geometry(self):
        hwnd = self.own()
        base.require(win32gui.IsWindowVisible(hwnd) and not win32gui.IsIconic(hwnd), "Input requires a visible unminimized owned main window")
        base.require(win32gui.GetClientRect(hwnd) == (0, 0, 1280, 800), "Client geometry no longer matches reviewed 1280x800")
        base.require(user.GetDpiForWindow(hwnd) == 96, "DPI changed; reviewed coordinates invalid")
        return hwnd

    def foreground(self):
        hwnd = self.geometry()
        if win32gui.GetForegroundWindow() != hwnd:
            current = kernel.GetCurrentThreadId()
            foreground = win32gui.GetForegroundWindow()
            target_thread = win32process.GetWindowThreadProcessId(foreground)[0] if foreground else current
            attached = bool(user.AttachThreadInput(current, target_thread, True)) if target_thread != current else False
            try:
                win32gui.BringWindowToTop(hwnd)
                win32gui.SetForegroundWindow(hwnd)
            finally:
                if attached:
                    user.AttachThreadInput(current, target_thread, False)
        base.require(win32gui.GetForegroundWindow() == hwnd, "Owned main window did not acquire foreground")
        return hwnd

    def move_away(self):
        hwnd = self.geometry()
        win32api.SetCursorPos(win32gui.ClientToScreen(hwnd, (900, 70)))

    def click(self, x, y, label):
        hwnd = self.foreground()
        base.require(0 <= x < 1280 and 0 <= y < 800, "Click lies outside reviewed client")
        point = win32gui.ClientToScreen(hwnd, (int(x), int(y)))
        win32api.SetCursorPos(point)
        hit = win32gui.WindowFromPoint(point)
        base.require(win32process.GetWindowThreadProcessId(hit)[1] == self.child.process.pid,
                     f"Another process occludes {label}; refusing mouse input")
        base.require(win32gui.GetForegroundWindow() == hwnd, "Foreground changed before mouse-down")
        pressed = False
        started = time.perf_counter_ns()
        try:
            win32api.mouse_event(win32con.MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0)
            pressed = True
            time.sleep(.04)
        finally:
            if pressed:
                win32api.mouse_event(win32con.MOUSEEVENTF_LEFTUP, 0, 0, 0, 0)
        self.report.setdefault("native_inputs", []).append({"label": label, "client": [int(x), int(y)],
                    "screen": list(point), "hwnd": hwnd, "pid": self.child.process.pid,
                    "started_qpc_ns": started, "ended_qpc_ns": time.perf_counter_ns()})
        self.save()
        time.sleep(.35)
        if self.child.process.poll() is None and win32gui.IsWindowVisible(hwnd):
            self.move_away()
            time.sleep(.1)

    def control(self, name):
        base.require(self.points is not None, "Modal coordinates have not been visually reviewed")
        self.click(*self.points[name], label=name)

    def preferences(self, name):
        path = self.out / "data" / "preferences.json"
        value = json.loads(path.read_text(encoding="utf-8"))
        close = value.get("close_action", "hide")
        remember = value.get("remember_close_choice", False)
        base.require(close in ("hide", "quit") and type(remember) is bool, "Unexpected close preference serialization")
        item = {"timestamp_ns": time.perf_counter_ns(), "file_sha256": base.sha(path),
                "close_action": close, "remember_close_choice": remember,
                "explicit_close_action": "close_action" in value,
                "explicit_remember_close_choice": "remember_close_choice" in value}
        self.report.setdefault("preference_observations", {})[name] = item
        self.save()
        return item

    def require_preferences(self, name, close="hide", remember=False, explicit=False):
        item = self.preferences(name)
        base.require((item["close_action"], item["remember_close_choice"]) == (close, remember),
                     f"Unexpected persisted close state at {name}: {item}")
        if explicit:
            base.require(item["explicit_close_action"] and item["explicit_remember_close_choice"],
                         "Remembered values were not explicitly persisted")
        return item

    def patches(self, image):
        result = {}
        for name in ("quit", "hide", "remember"):
            x, y = self.points[name]
            result[name] = image.crop((x - 5, y - 5, x + 5, y + 5))
        return result

    def control_state(self, image, *, quit_changed=False, hide_changed=False, remember_changed=False):
        current = self.patches(image)
        differences = {name: mean_difference(current[name], self.baseline_controls[name]) for name in current}
        for name, changed in (("quit", quit_changed), ("hide", hide_changed), ("remember", remember_changed)):
            delta = differences[name]
            base.require(delta >= 8 if changed else delta <= 3,
                         f"Actual {name} pixels do not match expected {'changed' if changed else 'default'} state: {delta:.3f}")
        return differences

    def require_dialog(self, image):
        left, top, width, height = self.dialog_bounds
        # A flat inner-surface strip avoids text and all clickable controls.
        box = (left + width - 38, top + 76, left + width - 25, top + height - 60)
        base.require(box[3] > box[1], "Reviewed dialog too short for background-presence evidence")
        delta = mean_difference(image.crop(box), self.baseline_dialog.crop(box))
        base.require(delta <= 3, f"Actual dialog surface is absent or changed: {delta:.3f}")
        return delta

    def no_dialog(self, name):
        image = self.capture_image(name)
        left, top, width, height = self.dialog_bounds
        box = (left + 14, top + 14, left + width - 14, top + height - 14)
        difference = mean_difference(image.crop(box), self.baseline_dialog.crop(box))
        base.require(difference >= 6, f"Dialog did not visibly dismiss after Cancel: {difference:.3f}")
        return {"capture": name, "dialog_region_difference": difference}

    def review_first_dialog(self, image):
        name = "01-close-default"
        expected_sha = self.report["captures"][name]["sha256"]
        path = self.out / "layout-review.json"
        self.report["visual_checkpoint"] = {"status": "waiting", "screenshot": name + ".png",
                   "screenshot_sha256": expected_sha, "review_file": str(path),
                   "timeout_seconds": self.args.review_timeout,
                   "required_fields": ["screenshot_sha256", "reviewed_default_hide_selected", "reviewed_remember_unchecked", "dialog_bounds", "points"]}
        self.save()
        print(json.dumps({"event": "review-first-actual-dialog", **self.report["visual_checkpoint"]}, ensure_ascii=False), flush=True)
        base.wait_for(path.is_file, "screenshot-bound layout review", seconds=self.args.review_timeout)
        reviewed = json.loads(path.read_text(encoding="utf-8-sig"))
        base.require(reviewed.get("screenshot_sha256") == expected_sha, "Layout review belongs to another screenshot")
        base.require(reviewed.get("reviewed_default_hide_selected") is True and reviewed.get("reviewed_remember_unchecked") is True,
                     "Actual first dialog defaults were not visually confirmed")
        bounds = reviewed.get("dialog_bounds")
        base.require(isinstance(bounds, list) and len(bounds) == 4 and all(type(n) is int for n in bounds), "Invalid reviewed dialog rectangle")
        left, top, width, height = bounds
        base.require(0 <= left < left + width <= 1280 and 0 <= top < top + height <= 800 and 300 <= width <= 500 and 180 <= height <= 320,
                     "Reviewed dialog geometry outside bounded expected range")
        points = reviewed.get("points", {})
        base.require(set(points) == {"quit", "hide", "remember", "cancel", "confirm"}, "Missing reviewed control centers")
        for key, point in points.items():
            base.require(isinstance(point, list) and len(point) == 2 and all(type(n) is int for n in point), f"Invalid {key} center")
            base.require(left + 6 <= point[0] < left + width - 6 and top + 6 <= point[1] < top + height - 6,
                         f"Reviewed {key} lies outside dialog")
        base.require(points["quit"][1] < points["hide"][1] < points["remember"][1] < points["confirm"][1], "Reviewed vertical order is inconsistent")
        self.points, self.dialog_bounds = points, bounds
        self.baseline_dialog = image
        self.baseline_controls = self.patches(image)
        self.report["visual_checkpoint"].update(status="reviewed", review=reviewed, review_sha256=base.sha(path))
        self.save()

    def open_default(self, name):
        self.click(1248, 32, label="custom-titlebar-close")
        image = self.capture_image(name)
        if self.points is not None:
            self.require_dialog(image)
            self.control_state(image)
        return image

    def first_cancel(self, evidence):
        self.require_preferences("before-first-close")
        image = self.open_default("01-close-default")
        self.review_first_dialog(image)
        self.control("cancel")
        evidence["dismissed"] = self.no_dialog("02-default-cancelled")
        evidence["preferences"] = self.require_preferences("after-default-cancel")

    def changed_cancel(self, evidence):
        self.open_default("03-close-before-cancel-mutation")
        self.control("quit")
        image = self.capture_image("04-quit-selected")
        self.require_dialog(image)
        evidence["quit_selection_pixels"] = self.control_state(image, quit_changed=True, hide_changed=True)
        self.control("remember")
        image = self.capture_image("05-quit-and-remember-selected")
        self.require_dialog(image)
        evidence["remember_pixels"] = self.control_state(image, quit_changed=True, hide_changed=True, remember_changed=True)
        evidence["preferences_before_cancel"] = self.require_preferences("unconfirmed-quit-and-remember")
        self.control("cancel")
        evidence["dismissed"] = self.no_dialog("06-mutated-cancelled")
        evidence["preferences_after_cancel"] = self.require_preferences("after-mutated-cancel")
        self.open_default("07-reopened-after-mutated-cancel")
        evidence["reopened_default_verified"] = True

    def observe_hidden(self, label):
        samples = []
        started = time.perf_counter()
        def hidden():
            hwnd = self.own()
            visible = bool(win32gui.IsWindowVisible(hwnd))
            samples.append({"elapsed_ms": (time.perf_counter() - started) * 1000, "visible": visible})
            return not visible
        base.wait_for(hidden, label, seconds=5)
        time.sleep(.35)
        base.require(not win32gui.IsWindowVisible(self.own()), "Hidden window reappeared")
        return {"samples": samples, "final_window": self.window.metadata(), "icon": self.icon_rect()}

    def unremembered_hide(self, evidence):
        image = self.capture_image("08-before-unremembered-hide")
        self.require_dialog(image)
        self.control_state(image)
        self.control("confirm")
        evidence["hide"] = self.observe_hidden("unremembered Confirm hides main window")
        evidence["preferences"] = self.require_preferences("after-unremembered-hide")
        self.restore_second(evidence)
        self.capture_image("09-restored-after-unremembered-hide")
        self.open_default("10-unremembered-restore-prompts-again")
        evidence["dialog_reappeared_default"] = True

    def remembered_hide(self, evidence):
        self.control("remember")
        image = self.capture_image("11-hide-and-remember-selected")
        self.require_dialog(image)
        evidence["remember_pixels"] = self.control_state(image, remember_changed=True)
        self.require_preferences("before-remember-confirm")
        self.control("confirm")
        evidence["hide"] = self.observe_hidden("remembered Confirm hides main window")
        def persisted():
            item = self.preferences("remember-write-observation")
            return item["close_action"] == "hide" and item["remember_close_choice"] and item["explicit_close_action"] and item["explicit_remember_close_choice"]
        base.wait_for(persisted, "explicit remembered Hide preferences persisted", seconds=5)
        evidence["preferences"] = self.require_preferences("remembered-hide-persisted", remember=True, explicit=True)
        self.restore_second(evidence)
        self.capture_image("12-restored-after-remembered-hide")
        self.click(1248, 32, label="custom-close-with-remembered-hide")
        evidence["direct_hide"] = self.observe_hidden("remembered custom close directly hides")
        evidence["preferences_after_direct_hide"] = self.require_preferences("after-remembered-direct-hide", remember=True, explicit=True)
        evidence["bounded_result"] = "The same custom-close click hid the window without further Confirm input; no full-process restart was performed."

    def normal_quit(self, evidence):
        self.restore_second(evidence)
        self.capture_image("13-before-normal-tray-quit")
        evidence["menu"] = self.choose_menu("退出")
        base.require(self.child.process.wait(timeout=20) == 0, "Real tray Quit did not exit0")
        evidence["windows_after_quit"] = base.owned_windows(self.child.process.pid)
        base.require(not evidence["windows_after_quit"], "Owned windows survived real tray Quit")

    def cleanup(self):
        super().cleanup()
        exits = [self.report.get("exit"), *self.report.get("secondary_exits", [])]
        clean = bool(exits) and all(value and value.get("code") == 0 and not value.get("terminated_by_harness") for value in exits)
        checks = self.report["checks"]
        complete = [item["name"] for item in checks] == list(CHECKS) and all(item["passed"] for item in checks)
        self.report["status"] = "passed_close_ui_checks" if complete and clean and not self.report.get("cleanup_errors") and "fatal" not in self.report else "failed_close_ui_checks"
        self.report["completed_check_count"] = len(checks)
        self.report["expected_check_count"] = len(CHECKS)
        self.save()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=base.ROOT / "target/debug/lyne-desktop-gpui.exe")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--review-timeout", type=float, default=180)
    args = parser.parse_args()
    base.require(10 <= args.review_timeout <= 600, "Review timeout must be 10..600 seconds")
    base.dpi_aware()
    harness = CloseUiHarness(args)
    try:
        harness.start()
        shutil.copy2(__file__, harness.out / "runner-source" / Path(__file__).name)
        harness.foreground()
        harness.key(win32con.VK_ESCAPE)
        time.sleep(.35)
        harness.capture_image("00-main-before-close")
        for name, operation in zip(CHECKS, (harness.first_cancel, harness.changed_cancel,
                                           harness.unremembered_hide, harness.remembered_hide, harness.normal_quit)):
            if not harness.check(name, operation):
                break
    except BaseException as error:
        harness.report["fatal"] = f"{type(error).__name__}: {error}"
        harness.report["traceback"] = traceback.format_exc()
    finally:
        harness.cleanup()
    print(json.dumps({"status": harness.report["status"], "result": str(harness.out / "result.json")}, ensure_ascii=False), flush=True)
    return 0 if harness.report["status"] == "passed_close_ui_checks" else 1


if __name__ == "__main__":
    raise SystemExit(main())
