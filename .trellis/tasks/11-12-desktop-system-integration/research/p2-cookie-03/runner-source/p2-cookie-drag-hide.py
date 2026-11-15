"""Bounded P2 Cookie-input drag/hide runner; preparation requires AST parsing only.

F:/Python/python.exe -B <this-file> --binary target/debug/lyne-desktop-gpui.exe \
    --out <fresh-directory> --review-timeout 600

Uses the existing GPUI PopupHarness (not HMENU) for owned startup, rejecting proxy,
helper PID, source/binary manifests, second-instance restoration and cleanup.
Profile -> QR -> Manual necessarily attempts anonymous QR creation; the inherited
local proxy rejects without forwarding. Never submit login or use real cookies,
user data, registry or clipboard. Input is numbered digit rows plus Shift+Enter.

Each setup checkpoint prints its request and writes <gate>.request.json. Inspect
its PNG(s), then atomically publish <gate>.review.json with the following shape:
{
  "reviewed": true,
  "captures": {"<capture-key>": {"sha256": "<actual sha>", "matches_expectation": true}},
  "<every requested boolean field>": true,
  "points": {"<requested point>": [<actual client x>, <actual client y>]},
  "rectangles": {"<requested rectangle>": [<x>, <y>, <width>, <height>]}
}
Omit points/rectangles when none are requested. Coordinates are actual 1280x800
client pixels at 96 DPI. No product coordinates have defaults. Review timeout is
10..600 seconds per gate. Reject a wrong screenshot or unestablished prerequisite.

The held-button interval has NO human review: two automatically differing text
frames -> immediate directed WM_CLOSE -> target-thread capture==0 -> actual
MouseUp on the existing owned blank helper -> same-data second-instance restore.
The helper release point is its live native client center, verified by hit-test;
it is not a product-control coordinate. No user window is activated or clicked.
Then six passive frames span at least five seconds; Ctrl+Home/Z/Y operate without
refocusing the input. The final review covers drag, restoration, history and the
production GPUI popup Quit screenshot, after normal process exit.

Pixel differences establish bounded visible behavior, not byte-exact selection,
selection direction, exact hidden scroll offset, or internal AutoScroll task state.
Any failed assertion stops later acceptance actions. Emergency MouseUp only resets
our held input and is recorded as recovery, never as a successful off-window release.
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

from PIL import ImageChops, ImageStat
import win32api
import win32con
import win32gui
import win32process


def load_runner(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


CLOSE_PATH = Path(__file__).with_name("p2-close-ui.py")
POPUP_PATH = Path(__file__).with_name("p2-popup-lifecycle.py")
close_ui = load_runner("p2_cookie_close_ui", CLOSE_PATH)
popup = load_runner("p2_cookie_popup", POPUP_PATH)
base = popup.base
CHECKS = (
    "reviewed_manual_fixture_and_drag_geometry",
    "held_drag_hides_releases_elsewhere_and_restores",
    "retained_input_history_actual_undo_redo",
    "production_gpui_popup_quit",
    "posthoc_screenshot_review",
)


class GuiThreadInfo(c.Structure):
    _fields_ = [("cbSize", w.DWORD), ("flags", w.DWORD),
                ("hwndActive", w.HWND), ("hwndFocus", w.HWND),
                ("hwndCapture", w.HWND), ("hwndMenuOwner", w.HWND),
                ("hwndMoveSize", w.HWND), ("hwndCaret", w.HWND), ("rcCaret", w.RECT)]


user = c.WinDLL("user32", use_last_error=True)
user.GetGUIThreadInfo.argtypes = [w.DWORD, c.POINTER(GuiThreadInfo)]
user.GetGUIThreadInfo.restype = w.BOOL


def difference(left, right, box):
    delta = ImageChops.difference(left.crop(box).convert("RGB"), right.crop(box).convert("RGB"))
    return {"mean": sum(ImageStat.Stat(delta).mean) / 3,
            "changed_fraction": sum(delta.convert("L").point(lambda n: 255 if n > 16 else 0).histogram()[1:]) / (delta.width * delta.height)}


class CookieHarness(popup.PopupHarness):
    geometry = close_ui.CloseUiHarness.geometry
    capture_image = close_ui.CloseUiHarness.capture_image
    click = close_ui.CloseUiHarness.click

    def move_away(self):
        # Keep the pointer at the reviewed control instead of the base's fixed point.
        self.geometry()

    def __init__(self, args):
        super().__init__(args)
        self.left_held = False
        self.input_assistance = True
        self.layout = None
        self.stage = "fixture_startup"
        self.review_images = []
        self.report.update(
            scope="P2 real Cookie Textarea drag -> hide without MouseUp -> owned helper release -> product restore -> visible stability and retained undo history",
            expected_checks=list(CHECKS), runner_sha256=base.sha(__file__),
            prior_settings_and_fullplayer_acceptance="Independent; not rerun or replaced",
            clipboard_used=False, real_cookie_used=False, login_submitted=False,
            qr_policy="Anonymous QR attempts may reach only the inherited rejecting local proxy; zero attempted requests is not claimed",
            review_timeout_seconds=args.review_timeout,
            thresholds={"drag_mean_min": 0.4, "drag_changed_fraction_min": 0.005,
                        "passive_mean_max": 0.6, "history_changed_mean_min": 0.4,
                        "history_redo_mean_max": 0.6, "held_visible_budget_seconds": 3},
            limitations=[
                "No native-probe input-state endpoint exists; no probe is modified or used to close, focus, type or select.",
                "Images and real keyboard effects do not establish byte-exact selection, direction or hidden internal task state.",
                "The last visible drag frame precedes actual hide; in-flight scroll ticks can occur between them.",
                "Pixel changes are an automatic prerequisite; the independent final review must confirm numbered text actually scrolled.",
                "Held-drag frames are foreground client screen crops, without target-thread PrintWindow; review must reject any occlusion.",
                "The three-second visible-drag budget is checked on return; it is not a hard watchdog for OS, screen-capture or storage stalls.",
                "Foreground preparation is permitted only before the held drag; product restoration receives no activation or input-focus assistance.",
                "A plain owned helper uses its current native client center for release, verified by ownership, foreground and hit testing; event delivery has no helper receipt.",
                "Actual popup keyboard Quit follows the production tray callback; physical notification-icon hit testing is not covered.",
                "Current source hashes are provenance observations, not proof that a frozen binary contains those sources.",
                "Emergency MouseUp and force cleanup are recovery only and can never satisfy acceptance.",
            ],
        )

    def start(self):
        super().start()
        for source in (Path(__file__), CLOSE_PATH):
            destination = self.out / "runner-source" / source.name
            shutil.copy2(source, destination)
            base.require(base.sha(source) == base.sha(destination), "Runner changed while freezing")
        self.report["input_source_hashes_not_build_attestation"] = {
            name: base.sha(base.ROOT / name) for name in (
                "apps/desktop-gpui/src/account/mod.rs", "apps/desktop-gpui/src/account/view.rs",
                "apps/desktop-gpui/src/native_probe.rs", "vendor/gpui-base/src/input/base/state.rs",
                "vendor/gpui-base/src/auto_scroll.rs")}
        self.foreground()
        self.chord([], win32con.VK_ESCAPE, "leave-startup-full-player")
        self.layout = self.window.metadata()
        self.save()

    def foreground(self):
        hwnd = self.geometry()
        if self.input_assistance and win32gui.GetForegroundWindow() != hwnd:
            self.activate_owned(phase="fixture_startup")
        base.require(win32gui.GetForegroundWindow() == hwnd, "Owned main foreground lost; input refused")
        self.same_layout()
        return hwnd

    def same_layout(self):
        if self.layout:
            current = self.window.metadata()
            base.require(all(current[key] == self.layout[key] for key in ("hwnd", "window_rect", "client", "dpi")),
                         "Main geometry changed from the reviewed screenshots")

    def snap(self, name, expectation, *, posthoc=False):
        self.geometry()
        self.same_layout()
        if self.left_held:
            # Screen capture does not ask the held target UI thread to render.
            hwnd = self.foreground()
            before = self.window.metadata()
            client = win32gui.GetClientRect(hwnd)
            left, top = win32gui.ClientToScreen(hwnd, client[:2])
            right, bottom = win32gui.ClientToScreen(hwnd, client[2:])
            image = popup.ImageGrab.grab(bbox=(left, top, right, bottom), all_screens=True).convert("RGB")
            base.require(self.foreground() == hwnd, "Owned foreground changed during held capture")
            after = self.window.metadata()
            base.require(all(before[key] == after[key] for key in ("hwnd", "window_rect", "client", "dpi")),
                         "Owned client geometry changed during held capture")
            base.require(image.size == (1280, 800), "Held capture dimensions changed")
            path = self.out / f"{name}.png"
            image.save(path)
            self.report["captures"][name] = {
                "status": "captured", "file": path.name, "sha256": base.sha(path),
                "client_screen_rect": [left, top, right, bottom],
                "window_before": before, "window_after": after,
                "method": "ImageGrab actual foreground client crop; no target-thread PrintWindow",
            }
        else:
            image = self.capture_image(name)
        self.report["captures"][name].update(expectation=expectation, captured_qpc_ns=time.perf_counter_ns())
        if posthoc:
            self.review_images.append(name)
        self.save()
        return image

    def review(self, gate, names, fields, *, points=(), rectangles=(), live=True):
        request = {
            "status": "waiting", "review_file": str(self.out / f"{gate}.review.json"),
            "timeout_seconds": self.args.review_timeout,
            "required_fields": ["reviewed", "captures", *fields],
            "required_true_fields": ["reviewed", *fields],
            "required_points": list(points), "required_rectangles": list(rectangles),
            "required_per_capture": ["sha256", "matches_expectation"],
            "captures": {name: {key: self.report["captures"][name][key]
                                 for key in ("file", "sha256", "expectation")} for name in names},
        }
        if points:
            request["required_fields"].append("points")
        if rectangles:
            request["required_fields"].append("rectangles")
        self.report.setdefault("reviews", {})[gate] = request
        (self.out / f"{gate}.request.json").write_text(json.dumps(request, indent=2, ensure_ascii=False), encoding="utf-8")
        self.save()
        print(json.dumps({"event": "review-cookie-drag", "gate": gate, **request}, ensure_ascii=False), flush=True)
        path = self.out / f"{gate}.review.json"

        def ready():
            if live:
                self.own()
            return path.is_file()

        try:
            base.wait_for(ready, f"screenshot-bound {gate} review", seconds=self.args.review_timeout)
            with path.open("rb") as stream:
                raw = stream.read(65537)
            base.require(len(raw) <= 65536, "Review exceeds 64 KiB")
            value = json.loads(raw.decode("utf-8-sig"))
            base.require(isinstance(value, dict), "Review must be an object")
            for field in request["required_true_fields"]:
                base.require(value.get(field) is True, f"Missing visual prerequisite: {field}")
            captures = value.get("captures", {})
            base.require(isinstance(captures, dict) and set(captures) == set(names), "Review must cover exactly the requested captures")
            for name in names:
                actual, verdict = self.report["captures"][name], captures[name]
                base.require(isinstance(verdict, dict) and verdict.get("sha256") == actual["sha256"] == base.sha(self.out / actual["file"]),
                             f"Screenshot SHA mismatch: {name}")
                base.require(verdict.get("matches_expectation") is True, f"Visual expectation failed: {name}")
            for group, keys, count in (("points", points, 2), ("rectangles", rectangles, 4)):
                entries = value.get(group, {})
                base.require(isinstance(entries, dict) and set(entries) == set(keys), f"Unexpected or missing {group}")
                for name, coordinates in entries.items():
                    base.require(isinstance(coordinates, list) and len(coordinates) == count
                                 and all(type(n) is int for n in coordinates), f"Invalid reviewed {name}")
                    x, y = coordinates[:2]
                    base.require(0 <= x < 1280 and 0 <= y < 800, f"{name} starts outside the client")
                    if count == 4:
                        width, height = coordinates[2:]
                        base.require(width > 0 and height > 0 and x + width <= 1280 and y + height <= 800,
                                     f"{name} rectangle exceeds the client")
            if live:
                self.geometry()
                self.same_layout()
            request.update(status="reviewed", value=value, review_sha256=base.hashlib.sha256(raw).hexdigest())
            self.save()
            return value
        except BaseException as error:
            request.update(status="rejected", error=f"{type(error).__name__}: {error}")
            self.save()
            raise

    def chord(self, modifiers, key, label):
        base.require(not self.left_held, "Keyboard acceptance input during held drag is forbidden")
        hwnd = self.foreground()
        for modifier in (win32con.VK_CONTROL, win32con.VK_SHIFT, win32con.VK_MENU,
                         win32con.VK_LWIN, win32con.VK_RWIN):
            base.require(not (win32api.GetAsyncKeyState(modifier) & 0x8000),
                         "An external modifier is held; fixture input refused")
        pressed = []
        try:
            for value in (*modifiers, key):
                base.require(win32gui.GetForegroundWindow() == hwnd, "Foreground changed before keyboard input")
                pressed.append(value)
                win32api.keybd_event(value, 0, 0, 0)
            time.sleep(.03)
        finally:
            release_errors = []
            for value in reversed(pressed):
                try:
                    win32api.keybd_event(value, 0, win32con.KEYEVENTF_KEYUP, 0)
                except Exception as error:
                    release_errors.append(f"VK {value}: {error}")
            if release_errors:
                self.report.setdefault("keyboard_release_errors", []).extend(release_errors)
                raise RuntimeError("Could not release all owned keys: " + "; ".join(release_errors))
        self.report.setdefault("keyboard_inputs", []).append(
            {"label": label, "hwnd": hwnd, "modifiers": list(modifiers), "key": key, "qpc_ns": time.perf_counter_ns()})
        time.sleep(.03)

    def digits(self, text):
        base.require(text.isascii() and text.isdecimal(), "Only fixture ASCII digits may be typed")
        for digit in text:
            self.chord([], ord(digit), "fixture-digit")

    @staticmethod
    def box(rectangle):
        x, y, width, height = rectangle
        return x, y, x + width, y + height

    def setup(self, evidence):
        self.stage = "reviewed_fixture_setup"
        self.snap("00-main", "Actual logged-out profile button is visible; no real account is loaded.")
        value = self.review("00-profile", ["00-main"], ["reviewed_logged_out_profile"], points=("profile",))
        self.click(*value["points"]["profile"], label="reviewed-profile")
        self.snap("01-login", "Actual QR login dialog is open with Manual input; anonymous requests are locally rejected.")
        value = self.review("01-manual-entry", ["01-login"], ["reviewed_manual_entry"], points=("manual",))
        self.click(*value["points"]["manual"], label="reviewed-manual-input")
        self.activate_accessibility(evidence)
        self.snap("02-manual", "Actual empty Cookie Textarea with native accessibility activated; reviewed point is inside text input, not Login.")
        value = self.review("02-input", ["02-manual"], ["reviewed_empty_manual_input"], points=("input",))
        self.click(*value["points"]["input"], label="reviewed-empty-textarea")
        self.digits("0001")
        self.snap("03-first-row", "Fixture digits 0001 are in the focused Textarea; no login was submitted.")
        self.review("03-typing", ["03-first-row"], ["reviewed_fixture_digits_in_textarea"])
        # Re-establish only native foreground after parent review; no click or focus action.
        self.foreground()
        for line in range(2, self.args.fixture_lines + 1):
            self.chord([win32con.VK_SHIFT], win32con.VK_RETURN, "fixture-newline-Shift-Enter")
            self.digits(f"{line:04}")
        self.chord([win32con.VK_CONTROL], win32con.VK_HOME, "fixture-document-start")
        self.digits("9999")
        self.chord([], win32con.VK_LEFT, "separate-marker-undo-transaction")
        self.chord([], win32con.VK_RIGHT, "finish-marker-position")
        self.chord([win32con.VK_CONTROL], win32con.VK_HOME, "review-marker-at-document-start")
        self.snap("04-fixture", "Numbered multiline fixture starts with 99990001; marker 9999 is the last edit, with many rows below the viewport.")
        value = self.review("04-drag-plan", ["04-fixture"],
                            ["reviewed_numbered_fixture", "reviewed_marker_9999", "reviewed_scroll_room",
                             "reviewed_motion_region_excludes_caret_and_scrollbar"],
                            points=("drag_start", "drag_edge"), rectangles=("input", "motion", "marker"))
        self.drag_points, self.rectangles = value["points"], value["rectangles"]
        left, top, right, bottom = self.box(self.rectangles["input"])
        start, edge = self.drag_points["drag_start"], self.drag_points["drag_edge"]
        base.require(left + 2 <= start[0] < right - 2 and top + 2 <= start[1] < bottom - 18,
                     "Drag must start inside text above the bottom trigger zone")
        base.require(left + 2 <= edge[0] < right - 2 and bottom - 12 <= edge[1] < bottom - 2,
                     "Drag endpoint must be in the reviewed input bottom inner zone")
        motion = self.box(self.rectangles["motion"])
        base.require(left <= motion[0] < motion[2] <= edge[0] - 6 and start[1] + 4 <= motion[1] < motion[3] <= bottom - 2,
                     "Motion region must cover selected numbered text below anchor and left of endpoint, excluding caret/scrollbar")
        base.require(motion[2] - motion[0] >= 24 and motion[3] - motion[1] >= 20,
                     "Motion region is too small to distinguish scrolling from a caret")
        marker = self.box(self.rectangles["marker"])
        base.require(left <= marker[0] < marker[2] <= right and top <= marker[1] < marker[3] <= bottom,
                     "Marker region must be inside the reviewed input")
        self.motion_box, self.marker_box = motion, marker
        self.foreground()
        self.input_assistance = False
        evidence.update(fixture_lines=self.args.fixture_lines, fixture_text_sha256=base.hashlib.sha256(
            ("9999" + "\n".join(f"{line:04}" for line in range(1, self.args.fixture_lines + 1))).encode()).hexdigest(),
            clipboard_used=False, coordinates=value, marker_last_edit="9999")
        self.save()

    def activate_accessibility(self, evidence):
        hwnd = self.foreground()
        stderr_path = self.child.directory / "stderr.log"
        record = {"hwnd": hwnd, "message": "WM_GETOBJECT", "object_id": -25,
                  "timeout_ms": 2000, "started_qpc_ns": time.perf_counter_ns()}
        evidence["native_accessibility"] = record
        self.save()
        result = c.c_size_t()
        base.require(base.user.SendMessageTimeoutW(hwnd, 0x003D, 0, -25, 2, 2000, c.byref(result)),
                     "Owned native accessibility request failed or timed out")
        record["provider_result"] = result.value

        def activated():
            self.own(hwnd)
            return "Accessibility activated" in stderr_path.read_text(encoding="utf-8", errors="replace")

        base.wait_for(activated, "production accessibility activation log", seconds=3)
        self.foreground()
        record.update(activation_log_observed=True, ended_qpc_ns=time.perf_counter_ns(),
                      evidence_scope="Native activation confirmed; subsequent frames and input must remain alive")
        self.save()

    def gui_info(self, hwnd):
        if hwnd == self.window.hwnd:
            self.own(hwnd)
        else:
            base.require(hwnd == self.activation_owned(), "GUI query target is not an owned window")
        thread, pid = win32process.GetWindowThreadProcessId(hwnd)
        value = GuiThreadInfo(cbSize=c.sizeof(GuiThreadInfo))
        c.set_last_error(0)
        if not user.GetGUIThreadInfo(thread, c.byref(value)):
            raise c.WinError(c.get_last_error())
        return {"thread": thread, "pid": pid, "hwnd": hwnd, "capture": int(value.hwndCapture or 0),
                "active": int(value.hwndActive or 0), "focus": int(value.hwndFocus or 0),
                "qpc_ns": time.perf_counter_ns()}

    def require_held(self):
        base.require(self.left_held and bool(win32api.GetAsyncKeyState(win32con.VK_LBUTTON) & 0x8000),
                     "Left button was released before the directed hide sequence completed")

    def emergency_release(self):
        if self.left_held:
            record = {"qpc_ns": time.perf_counter_ns(), "acceptance": False,
                      "method": "Global LEFTUP for our held input only; no user HWND manipulation; routing not accepted"}
            self.report.setdefault("emergency_input_cleanup", []).append(record)
            try:
                win32api.mouse_event(win32con.MOUSEEVENTF_LEFTUP, 0, 0, 0, 0)
                self.left_held = False
                record["left_button_down_after"] = bool(win32api.GetAsyncKeyState(win32con.VK_LBUTTON) & 0x8000)
            except Exception as error:
                record["error"] = f"{type(error).__name__}: {error}"
            # A release failure must never prevent the existing owned cleanup.
            try:
                self.save()
            except Exception as error:
                print(f"Emergency input report save failed: {error}", file=sys.stderr, flush=True)

    def release_to_helper(self, evidence):
        self.require_held()
        base.require(not win32gui.IsWindowVisible(self.own()), "Primary must be hidden before MouseUp")
        before = self.gui_info(self.window.hwnd)
        evidence["primary_gui_before_helper"] = before
        base.require(before["capture"] == 0, "Hidden primary retained mouse capture; off-window release cannot be accepted")
        hwnd = self.activation_owned()
        win32gui.ShowWindow(hwnd, win32con.SW_SHOWNORMAL)
        win32gui.SetForegroundWindow(hwnd)
        base.wait_for(lambda: win32gui.GetForegroundWindow() == self.activation_owned(), "owned release helper foreground", seconds=3)
        left, top, right, bottom = win32gui.GetClientRect(hwnd)
        base.require(right > left and bottom > top, "Owned release helper has no client area")
        point = win32gui.ClientToScreen(hwnd, ((left + right) // 2, (top + bottom) // 2))
        win32api.SetCursorPos(point)
        hit = win32gui.WindowFromPoint(point)
        base.require(win32process.GetWindowThreadProcessId(hit)[1] == self.activation_child.process.pid,
                     "Owned helper release point is occluded")
        primary, helper = self.gui_info(self.window.hwnd), self.gui_info(hwnd)
        evidence.update(primary_gui_before_mouseup=primary, helper_gui_before_mouseup=helper,
                        helper_release_screen=list(point), helper_pid=self.activation_child.process.pid,
                        helper_hit_hwnd=hit, helper_foreground=win32gui.GetForegroundWindow())
        base.require(primary["capture"] == 0 and helper["capture"] == 0,
                     "Capture changed before helper MouseUp")
        base.require(win32gui.GetForegroundWindow() == hwnd and not win32gui.IsWindowVisible(self.own()),
                     "Foreground/hidden state changed before MouseUp")
        self.require_held()
        base.require(win32gui.GetCursorPos() == point
                     and win32process.GetWindowThreadProcessId(win32gui.WindowFromPoint(point))[1] == self.activation_child.process.pid,
                     "Pointer or helper hit-test changed before MouseUp")
        win32api.mouse_event(win32con.MOUSEEVENTF_LEFTUP, 0, 0, 0, 0)
        evidence["helper_mouseup_qpc_ns"] = time.perf_counter_ns()
        base.wait_for(lambda: not (win32api.GetAsyncKeyState(win32con.VK_LBUTTON) & 0x8000), "physical left button released", seconds=1)
        self.left_held = False
        self.save()

    def drag_hide_restore(self, evidence):
        self.stage = "held_drag_hide"
        hwnd = self.foreground()
        base.require(not (win32api.GetAsyncKeyState(win32con.VK_LBUTTON) & 0x8000), "An existing left-button hold is not owned by this runner")
        start = win32gui.ClientToScreen(hwnd, tuple(self.drag_points["drag_start"]))
        edge = win32gui.ClientToScreen(hwnd, tuple(self.drag_points["drag_edge"]))
        win32api.SetCursorPos(start)
        base.require(win32process.GetWindowThreadProcessId(win32gui.WindowFromPoint(start))[1] == self.child.process.pid,
                     "Drag start is occluded")
        self.foreground()
        began = time.monotonic()
        try:
            self.left_held = True
            win32api.mouse_event(win32con.MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0)
            evidence["mousedown_qpc_ns"] = time.perf_counter_ns()
            time.sleep(.04)
            win32api.SetCursorPos(edge)
            self.require_held()
            self.foreground()
            base.require(win32process.GetWindowThreadProcessId(win32gui.WindowFromPoint(edge))[1] == self.child.process.pid,
                         "Drag endpoint became occluded")
            time.sleep(.08)
            first = self.snap("05-drag-a", "Left button held, stationary endpoint inside bottom edge; numbered text is selected and has scroll room.", posthoc=True)
            time.sleep(.16)
            self.foreground()
            self.require_held()
            base.require(win32gui.GetCursorPos() == edge, "Pointer moved during stationary drag evidence")
            second = self.snap("06-drag-b", "Same held pointer, later numbered text/selection proves real auto-scroll; it has not reached the document end.", posthoc=True)
            metrics = difference(first, second, self.motion_box)
            evidence["drag_pixel_difference"] = metrics
            base.require(metrics["mean"] >= .4 and metrics["changed_fraction"] >= .005,
                         "Stationary held drag did not visibly advance the reviewed text region")
            base.require(time.monotonic() - began <= 3, "Visible held interval exceeded three seconds")
            self.require_held()
            evidence["wm_close_qpc_ns"] = time.perf_counter_ns()
            self.hide()
            self.hidden_expected = True
            evidence["hidden_qpc_ns"] = time.perf_counter_ns()
            self.require_held()
            evidence["hidden_icon"] = self.icon_rect()
            base.require(evidence["hidden_icon"]["present"], "Owned tray icon disappeared while primary was hidden")
            self.stage = "hidden_release_to_owned_helper"
            self.release_to_helper(evidence)
        finally:
            self.emergency_release()
        self.stage = "product_second_instance_restore"
        self.restore_second(evidence)
        self.hidden_expected = False
        self.foreground()
        self.stage = "passive_restored_observation"
        baseline = self.snap("07-restored-0", "Product restored the original Cookie input, visible selection and scroll context without a refocus click.", posthoc=True)
        started = time.monotonic()
        evidence["passive_observations"] = []
        for second in range(1, 6):
            remaining = started + second - time.monotonic()
            if remaining > 0:
                time.sleep(remaining)
            self.foreground()
            current = self.snap(f"07-restored-{second}", f"Restored input after at least {second}s: no spontaneous text scrolling or selection expansion.", posthoc=True)
            metrics = difference(baseline, current, self.motion_box)
            evidence["passive_observations"].append({"elapsed_seconds": time.monotonic() - started, **metrics})
            base.require(metrics["mean"] <= .6, "Restored reviewed text region changed during passive observation")
        base.require(evidence["passive_observations"][-1]["elapsed_seconds"] >= 5, "Passive observation did not span five seconds")
        self.save()

    def history(self, evidence):
        self.stage = "retained_history_keyboard"
        self.chord([win32con.VK_CONTROL], win32con.VK_HOME, "restored-input-Ctrl-Home")
        time.sleep(.15)
        before = self.snap("08-history-before", "Without clicking/refocusing, Ctrl+Home reaches the original fixture beginning with 99990001.", posthoc=True)
        self.chord([win32con.VK_CONTROL], ord("Z"), "retained-history-Ctrl-Z")
        self.chord([win32con.VK_CONTROL], win32con.VK_HOME, "show-undo-document-start")
        time.sleep(.15)
        undone = self.snap("09-history-undo", "Ctrl+Z removes only pre-hide marker 9999; numbered fixture remains and begins 0001.", posthoc=True)
        evidence["undo_difference"] = difference(before, undone, self.marker_box)
        base.require(evidence["undo_difference"]["mean"] >= .4, "Undo did not visibly change the reviewed marker region")
        self.chord([win32con.VK_CONTROL], ord("Y"), "retained-history-Ctrl-Y")
        self.chord([win32con.VK_CONTROL], win32con.VK_HOME, "show-redo-document-start")
        time.sleep(.15)
        redone = self.snap("10-history-redo", "Ctrl+Y restores the same pre-hide marker and numbered text, beginning 99990001.", posthoc=True)
        evidence["redo_difference"] = difference(before, redone, self.marker_box)
        base.require(evidence["redo_difference"]["mean"] <= .6, "Redo did not restore the reviewed marker pixels")
        self.save()

    def normal_quit(self, evidence):
        self.stage = "production_popup_quit"
        evidence["menu"] = self.choose_menu("退出")
        evidence["exit_code"] = self.child.process.wait(timeout=20)
        base.require(evidence["exit_code"] == 0, "Production GPUI popup Quit did not exit 0")
        self.child.close()
        evidence["exit"] = dict(self.child.exit)
        base.require(not evidence["exit"]["terminated_by_harness"], "Popup Quit required force cleanup")
        evidence["windows_after"] = base.owned_windows(self.child.process.pid)
        base.require(not evidence["windows_after"], "Owned windows survived popup Quit")
        base.wait_for(lambda: not self.icon_rect()["present"], "Popup Quit removes owned tray")
        evidence["icon_after"] = self.icon_rect()
        base.require(not evidence["icon_after"]["present"], "Tray survived popup Quit")

    def posthoc_review(self, evidence):
        self.stage = "posthoc_visual_review"
        names = [*self.review_images, *self.visuals]
        value = self.review("11-final", names,
                            ["reviewed_actual_scrolling_before_hide", "reviewed_not_at_document_end_before_hide",
                             "reviewed_restored_selection_and_scroll_context", "reviewed_no_autoscroll_for_five_seconds",
                             "reviewed_original_input_keyboard_focus", "reviewed_pre_hide_undo_redo", "reviewed_popup_quit"], live=False)
        evidence["review"] = value
        evidence["scope"] = "Bounded visible preservation and keyboard history; no exact range/direction/hidden task assertion"

    def cleanup(self):
        self.report["last_acceptance_stage"] = self.stage
        self.report["cleanup_is_acceptance"] = False
        self.stage = "owned_cleanup"
        try:
            self.emergency_release()
        finally:
            super().cleanup()
        checks = self.report["checks"]
        exits = [self.report.get("exit"), self.report.get("activation_exit"), *self.report.get("secondary_exits", [])]
        clean = all(item and item.get("code") == 0 and not item.get("terminated_by_harness") for item in exits)
        complete = [item["name"] for item in checks] == list(CHECKS) and all(item["passed"] for item in checks)
        passed = complete and clean and not self.report.get("cleanup_errors") and not self.report.get("emergency_input_cleanup") and "fatal" not in self.report
        self.report.update(status="passed_bounded_cookie_drag_checks" if passed else "failed_cookie_drag_checks",
                           completed_check_count=len(checks), expected_check_count=len(CHECKS),
                           failure_interpretation=None if passed else "Inspect failed prerequisites and stage; a runner/environment failure is not automatically a product failure")
        self.save()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=base.ROOT / "target/debug/lyne-desktop-gpui.exe")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--popup-title", default="SPlayer-Next Tray Menu")
    parser.add_argument("--review-timeout", type=float, default=600)
    parser.add_argument("--fixture-lines", type=int, default=120)
    args = parser.parse_args()
    base.require(10 <= args.review_timeout <= 600, "Review timeout must be 10..600 seconds")
    base.require(80 <= args.fixture_lines <= 300, "Fixture must have 80..300 numbered lines")
    base.dpi_aware()
    harness = CookieHarness(args)
    try:
        harness.start()
        operations = (harness.setup, harness.drag_hide_restore, harness.history, harness.normal_quit, harness.posthoc_review)
        for name, operation in zip(CHECKS, operations):
            if not harness.check(name, operation):
                break
    except BaseException as error:
        harness.report["fatal"] = f"{type(error).__name__}: {error}"
        harness.report["traceback"] = traceback.format_exc()
    finally:
        harness.cleanup()
    print(json.dumps({"status": harness.report["status"], "result": str(harness.out / "result.json")}, ensure_ascii=False), flush=True)
    return 0 if harness.report["status"] == "passed_bounded_cookie_drag_checks" else 1


if __name__ == "__main__":
    raise SystemExit(main())
