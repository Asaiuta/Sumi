"""Owned P2 lifecycle acceptance preparation; execution requires a native-probe build.

Run from the repository root after review:
python -B .trellis/tasks/11-12-desktop-system-integration/research/p2-native-lifecycle.py \
    --binary target/debug/lyne-desktop-gpui.exe --out <fresh-directory>

Silent PCM proves output progress, never acoustic/engine acceptance. Directed
TaskbarCreated proves owned-icon reconstruction, not an Explorer restart.
"""
import argparse
import ctypes as c
from ctypes import wintypes as w
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import shutil
import sys
import threading
import time
import traceback

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "tools/performance/native"))
from embedded import EmbeddedEndpoint
from fixture import OwnedChild, generate_silence
from windows import NativeWindow, dpi_aware, process_sample
from PIL import ImageGrab
import win32api
import win32con
import win32gui
import win32process

# Collector aliases only; both operations already exist in the measurement EXE.
EmbeddedEndpoint.ROUTES = {
    **EmbeddedEndpoint.ROUTES,
    "/probe/render_counts": "render_counts",
    "/probe/reset_render_counts": "reset_render_counts",
}
TRAY_ID = 1
MN_GETHMENU = 0x01E1
user = c.WinDLL("user32", use_last_error=True)
shell = c.WinDLL("shell32", use_last_error=True)
kernel = c.WinDLL("kernel32", use_last_error=True)
user.AttachThreadInput.argtypes = [w.DWORD, w.DWORD, w.BOOL]
user.AttachThreadInput.restype = w.BOOL
kernel.GetCurrentThreadId.argtypes = []
kernel.GetCurrentThreadId.restype = w.DWORD


class Guid(c.Structure):
    _fields_ = [("data1", w.DWORD), ("data2", w.WORD), ("data3", w.WORD), ("data4", c.c_ubyte * 8)]


class IconIdentifier(c.Structure):
    _fields_ = [("cbSize", w.DWORD), ("hWnd", w.HWND), ("uID", w.UINT), ("guidItem", Guid)]


class NotifyData(c.Structure):
    _fields_ = [
        ("cbSize", w.DWORD), ("hWnd", w.HWND), ("uID", w.UINT), ("uFlags", w.UINT),
        ("uCallbackMessage", w.UINT), ("hIcon", w.HICON), ("szTip", w.WCHAR * 128),
        ("dwState", w.DWORD), ("dwStateMask", w.DWORD), ("szInfo", w.WCHAR * 256),
        ("uTimeoutOrVersion", w.UINT), ("szInfoTitle", w.WCHAR * 64), ("dwInfoFlags", w.DWORD),
        ("guidItem", Guid), ("hBalloonIcon", w.HICON),
    ]


shell.Shell_NotifyIconGetRect.argtypes = [c.POINTER(IconIdentifier), c.POINTER(w.RECT)]
shell.Shell_NotifyIconGetRect.restype = c.c_long
shell.Shell_NotifyIconW.argtypes = [w.DWORD, c.POINTER(NotifyData)]
shell.Shell_NotifyIconW.restype = w.BOOL
user.SendMessageTimeoutW.argtypes = [w.HWND, w.UINT, c.c_size_t, c.c_ssize_t, w.UINT, w.UINT, c.POINTER(c.c_size_t)]
user.SendMessageTimeoutW.restype = c.c_ssize_t
user.GetMenuItemCount.argtypes = [w.HMENU]
user.GetMenuItemCount.restype = c.c_int
user.GetMenuState.argtypes = [w.HMENU, w.UINT, w.UINT]
user.GetMenuState.restype = w.UINT
user.GetMenuStringW.argtypes = [w.HMENU, w.UINT, w.LPWSTR, c.c_int, w.UINT]
user.GetMenuStringW.restype = c.c_int
user.GetMenuItemID.argtypes = [w.HMENU, c.c_int]
user.GetMenuItemID.restype = w.UINT
user.GetSubMenu.argtypes = [w.HMENU, c.c_int]
user.GetSubMenu.restype = w.HMENU


def sha(path):
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def wait_for(predicate, label, seconds=12):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(.05)
    raise AssertionError(f"Timed out: {label}")


def require(value, label):
    if not value:
        raise AssertionError(label)


def owned_windows(pid, class_name=None, title=None):
    found = []

    def visit(hwnd, _):
        if win32process.GetWindowThreadProcessId(hwnd)[1] != pid:
            return
        if class_name is not None and win32gui.GetClassName(hwnd) != class_name:
            return
        if title is not None and win32gui.GetWindowText(hwnd) != title:
            return
        found.append(hwnd)

    win32gui.EnumWindows(visit, None)
    return found


class Harness:
    def __init__(self, args):
        self.args = args
        self.out = args.out.resolve()
        self.out.mkdir(parents=True, exist_ok=False)
        self.child = self.endpoint = self.window = self.proxy = self.proxy_thread = None
        self.seconds = []
        self.blocked = []
        self.report = {
            "scope": "P2 lifecycle only; independent of P1 and engine listening acceptance",
            "status": "running", "checks": [], "menus": [], "captures": {},
            "known_open_issues": [
                {"issue": "Overlay close logs invalid HWND; P1 had a related unresolved symptom.",
                 "status": "open", "source": "p2-native-01/child/stderr.log",
                 "observed": "2026-11-15T08:39:04.745Z: 无效的窗口句柄。 (0x80070578)",
                 "note": "Window toggle assertions do not establish that this logged error is fixed."},
            ],
            "limitations": [
                "Generated silent PCM cannot establish acoustic quality or engine reliability acceptance.",
                "Directed TaskbarCreated after deleting only our icon is not a real Explorer restart.",
                "Native tray callback injection and menu keyboard input are not physical tray hit testing.",
                "Foreground HWND is checked; control-level focus and text selection require separate review.",
                "Cookie AutoScroll dependency issue remains open; no synthetic mouse-up cancellation is used.",
                "Close-dialog/settings visual parity, all close gestures and hidden CPU budget remain separate gates.",
            ],
        }

    def save(self):
        self.report["blocked_outbound_requests"] = list(self.blocked)
        (self.out / "result.json").write_text(json.dumps(self.report, indent=2, ensure_ascii=False), encoding="utf-8")

    def own(self, hwnd=None):
        hwnd = self.window.hwnd if hwnd is None else hwnd
        require(self.child.process.poll() is None, "owned process exited")
        require(win32gui.IsWindow(hwnd), "owned HWND was destroyed")
        require(win32process.GetWindowThreadProcessId(hwnd)[1] == self.child.process.pid, "HWND ownership changed")
        return hwnd

    def activate_owned(self, hwnd=None, *, phase):
        """Fixture/cleanup input preparation only; never product activation evidence."""
        require(phase in ("fixture_startup", "cleanup"), "Activation assistance is limited to fixture startup or cleanup")
        hwnd = self.own(hwnd)
        require(win32gui.IsWindowVisible(hwnd) and not win32gui.IsIconic(hwnd),
                "Activation assistance requires a visible, unminimized owned HWND")
        record = {"phase": phase, "hwnd": hwnd, "pid": self.child.process.pid,
                  "started_qpc_ns": time.perf_counter_ns(), "foreground_before": win32gui.GetForegroundWindow(),
                  "method": "AttachThreadInput(current, foreground thread), BringWindowToTop, SetForegroundWindow, detach, verify",
                  "product_activation_evidence": False, "attached": False}
        key = "fixture_assistance" if phase == "fixture_startup" else "cleanup_assistance"
        self.report.setdefault(key, []).append(record)
        try:
            if record["foreground_before"] != hwnd:
                current = kernel.GetCurrentThreadId()
                foreground = record["foreground_before"]
                target_thread = win32process.GetWindowThreadProcessId(foreground)[0] if foreground else current
                record.update(current_thread=current, foreground_thread=target_thread)
                if target_thread != current:
                    c.set_last_error(0)
                    record["attached"] = bool(user.AttachThreadInput(current, target_thread, True))
                    if not record["attached"]:
                        record["attach_error"] = c.get_last_error()
                try:
                    win32gui.BringWindowToTop(self.own(hwnd))
                    win32gui.SetForegroundWindow(self.own(hwnd))
                finally:
                    if record["attached"]:
                        c.set_last_error(0)
                        record["detached"] = bool(user.AttachThreadInput(current, target_thread, False))
                        if not record["detached"]:
                            record["detach_error"] = c.get_last_error()
            record["foreground_after"] = win32gui.GetForegroundWindow()
            require(record.get("detached", True), "Could not detach temporary foreground input queues")
            require(record["foreground_after"] == self.own(hwnd), "Owned HWND did not acquire foreground for fixture/cleanup input")
            record["status"] = "verified"
            return hwnd
        except Exception as error:
            record.update(status="failed", error=f"{type(error).__name__}: {error}")
            raise
        finally:
            record["ended_qpc_ns"] = time.perf_counter_ns()
            self.save()

    def check(self, name, operation):
        evidence = {}
        started = time.perf_counter_ns()
        try:
            operation(evidence)
            passed = True
        except Exception as error:
            passed = False
            evidence["error"] = f"{type(error).__name__}: {error}"
            evidence["traceback"] = traceback.format_exc()
        self.report["checks"].append({"name": name, "passed": passed, "started_qpc_ns": started,
                                      "ended_qpc_ns": time.perf_counter_ns(), "evidence": evidence})
        self.save()
        return passed

    def start(self):
        binary = self.args.binary.resolve()
        require(binary.is_file(), f"Missing reviewed native-probe executable: {binary}")
        frozen = self.out / "bin"
        frozen.mkdir()
        self.binary = frozen / binary.name
        files = [binary, *binary.parent.glob("*.dll")]
        identity = []
        for source in files:
            before = sha(source)
            destination = frozen / source.name
            shutil.copy2(source, destination)
            require(before == sha(source) == sha(destination), f"Binary/runtime changed while freezing: {source}")
            identity.append({"source": str(source), "executed": str(destination), "sha256": before})
        self.report["binary_identity"] = identity
        self.report["source_identity"] = "Executable hashes frozen; checkout/source match is not inferred."
        sources = self.out / "runner-source"
        sources.mkdir()
        for source in [Path(__file__), *(ROOT / "tools/performance/native" / name for name in ("embedded.py", "fixture.py", "windows.py"))]:
            shutil.copy2(source, sources / source.name)
        data = self.out / "data"
        data.mkdir()
        (data / "preferences.json").write_text(json.dumps({"reduce_motion": True, "route_fade": False}), encoding="utf-8")
        blocked = self.blocked

        class RejectProxy(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def reject(self):
                # Do not retain credentials, URL queries or account data.
                blocked.append({"method": self.command, "at_qpc_ns": time.perf_counter_ns()})
                self.send_error(502, "Owned offline proxy; no forwarding")

            do_CONNECT = reject
            do_GET = reject
            do_POST = reject
            do_PUT = reject
            do_DELETE = reject
            do_HEAD = reject

        self.proxy = ThreadingHTTPServer(("127.0.0.1", 0), RejectProxy)
        self.proxy.daemon_threads = True
        self.proxy_thread = threading.Thread(target=self.proxy.serve_forever, name="p2-reject-proxy")
        self.proxy_thread.start()
        proxy = f"http://127.0.0.1:{self.proxy.server_port}"
        self.env = {"LYNE_DATA_DIR": str(data), "HTTP_PROXY": proxy, "HTTPS_PROXY": proxy,
                    "ALL_PROXY": proxy, "NO_PROXY": "", "http_proxy": proxy, "https_proxy": proxy,
                    "all_proxy": proxy, "no_proxy": ""}
        audio = generate_silence(self.out / "music", 300)
        self.report["fixture"] = {"path": str(audio), "sha256": sha(audio), "seconds": 300, "audible": False}
        self.child = OwnedChild(self.binary, self.out / "child", env=self.env,
                                args=("--native-probe", str(self.out / "probe")))
        self.endpoint = EmbeddedEndpoint(self.child, self.out / "probe")
        self.window = NativeWindow(self.child.process, width=1280, height=800)
        self.tray_message = win32gui.RegisterWindowMessage("Lyne.TrayCallback.v1")
        wait_for(lambda: self.icon_rect()["present"], "owned tray icon registered")
        self.endpoint.request("/domain/library/scan", {"path": str(audio.parent)}, timeout=30)
        tracks = wait_for(lambda: self.endpoint.request("/domain/library/track_summaries")["tracks"], "local fixture catalog")
        ids = [track["media_id"] for track in tracks]
        self.endpoint.request("/domain/library/queue_from_media_ids", {"media_ids": ids, "start_media_id": ids[0]}, timeout=30)
        wait_for(lambda: self.endpoint.state()["is_playing"], "silent real output starts")
        time.sleep(1)
        self.report["initial"] = {"window": self.window.metadata(), "diagnostics": self.endpoint.request("/diagnostics/runtime"), "icon": self.icon_rect()}
        self.capture("initial")
        self.activate_owned(phase="fixture_startup")
        try:
            win32api.keybd_event(win32con.VK_CONTROL, 0, 0, 0)
            self.key(win32con.VK_RETURN)
        finally:
            win32api.keybd_event(win32con.VK_CONTROL, 0, win32con.KEYEVENTF_KEYUP, 0)
        time.sleep(1)
        self.capture("full-player-setup")
        self.save()

    def icon_rect(self):
        identifier = IconIdentifier(cbSize=c.sizeof(IconIdentifier), hWnd=self.window.hwnd, uID=TRAY_ID)
        rect = w.RECT()
        status = shell.Shell_NotifyIconGetRect(c.byref(identifier), c.byref(rect))
        return {"hresult": f"0x{status & 0xffffffff:08x}", "present": status >= 0,
                "rect": [rect.left, rect.top, rect.right, rect.bottom] if status >= 0 else None}

    def capture(self, name, wait_seconds=0):
        require(0 <= wait_seconds <= 3, "Capture retry budget must be between zero and three seconds")
        started = time.perf_counter()
        deadline = started + wait_seconds
        record = {"retry_budget_seconds": wait_seconds, "attempts": [], "status": "waiting"}
        self.report["captures"][name] = record
        while True:
            self.own()
            require(win32gui.IsWindowVisible(self.window.hwnd), "Refusing hidden PrintWindow capture")
            attempt_started = time.perf_counter()
            try:
                image = self.window.capture()[0]
            except RuntimeError as error:
                if str(error) != "PrintWindow failed or returned an empty image":
                    raise
                record["attempts"].append({"started_ms": (attempt_started - started) * 1000,
                                           "ended_ms": (time.perf_counter() - started) * 1000,
                                           "error": str(error)})
                remaining = deadline - time.perf_counter()
                if remaining <= 0:
                    break
                # Only wait and observe; no click, resize, redraw or activation.
                time.sleep(min(.1, remaining))
                if time.perf_counter() >= deadline:
                    break
                continue
            elapsed = time.perf_counter() - started
            record["attempts"].append({"started_ms": (attempt_started - started) * 1000,
                                       "ended_ms": elapsed * 1000, "nonempty": True})
            if wait_seconds and elapsed > wait_seconds:
                record["error"] = "Nonempty capture completed after the three-second budget"
                break
            path = self.out / f"{name}.png"
            image.save(path)
            record.update(status="captured", file=path.name, sha256=sha(path),
                          ready_after_ms=elapsed * 1000, window=self.window.metadata())
            self.save()
            return
        record.update(status="failed", elapsed_ms=(time.perf_counter() - started) * 1000)
        if wait_seconds:
            try:
                record["screen_diagnostic"] = self.foreground_client_capture(name)
            except Exception as error:
                record["screen_diagnostic_error"] = f"{type(error).__name__}: {error}"
        self.save()
        raise AssertionError(f"{name}: no valid PrintWindow capture within {wait_seconds:.1f}s; screen capture is diagnostic only")

    def foreground_client_capture(self, name):
        hwnd = self.own()
        require(win32gui.IsWindowVisible(hwnd), "Client screenshot requires a visible owned window")
        require(win32gui.GetForegroundWindow() == hwnd, "Client screenshot requires the owned foreground HWND")
        client = win32gui.GetClientRect(hwnd)
        left, top = win32gui.ClientToScreen(hwnd, client[:2])
        right, bottom = win32gui.ClientToScreen(hwnd, client[2:])
        require(right > left and bottom > top, "Client screenshot has empty bounds")
        before = self.window.metadata()
        image = ImageGrab.grab(bbox=(left, top, right, bottom), all_screens=True)
        self.own(hwnd)
        require(win32gui.IsWindowVisible(hwnd) and win32gui.GetForegroundWindow() == hwnd,
                "Owned foreground changed during client screenshot")
        after = self.window.metadata()
        require(before["window_rect"] == after["window_rect"] and before["client"] == after["client"]
                and before["dpi"] == after["dpi"], "Window geometry changed during client screenshot")
        path = self.out / f"{name}-screen-diagnostic.png"
        image.save(path)
        return {"file": path.name, "sha256": sha(path), "client_screen_rect": [left, top, right, bottom],
                "window_before": before, "window_after": after, "method": "ImageGrab foreground client crop",
                "acceptance": False, "note": "Diagnostic screenshot does not replace the failed PrintWindow assertion."}

    def render_counts(self):
        return dict(self.endpoint.request("/probe/render_counts")["render_counts"])

    def hide(self, repeat=False):
        hwnd = self.own()
        win32gui.PostMessage(hwnd, win32con.WM_CLOSE, 0, 0)
        wait_for(lambda: not win32gui.IsWindowVisible(self.own()), "WM_CLOSE hides instead of exits")
        if repeat:
            win32gui.PostMessage(self.own(), win32con.WM_CLOSE, 0, 0)
            time.sleep(.2)
            require(not win32gui.IsWindowVisible(self.own()), "Second WM_CLOSE unexpectedly shows window")

    def restore_second(self, evidence):
        self.own()
        second = OwnedChild(self.binary, self.out / f"second-{len(self.seconds) + 1}", env=self.env)
        self.seconds.append(second)
        evidence["second_pid"] = second.process.pid
        evidence["second_arguments"] = []
        require(second.process.wait(timeout=20) == 0, "Second instance did not exit successfully")
        second.close()
        evidence["second_exit"] = second.exit
        wait_for(lambda: win32gui.IsWindowVisible(self.own()), "second launch restores first window")
        evidence["restored"] = self.window.metadata()
        wait_for(lambda: win32gui.GetForegroundWindow() == self.own(), "second launch restores foreground")
        evidence["restored"] = self.window.metadata()
        evidence["owned_windows"] = owned_windows(self.child.process.pid)

    def hidden_playback(self, evidence):
        require(not self.overlays(), "Overlay must be off for hidden render-count baseline")
        self.endpoint.request("/domain/playback/play", {})
        self.endpoint.request("/probe/reset_render_counts", {})
        visible_before = self.render_counts()
        time.sleep(1.2)
        visible_after = self.render_counts()
        evidence["visible_render_before"] = visible_before
        evidence["visible_render_after"] = visible_after
        require(any(visible_after.get(key, 0) > count for key, count in visible_before.items()),
                "Visible playback did not exercise render counters; hidden flatline would be vacuous")
        before_geometry = self.window.metadata()
        self.hide(repeat=True)
        time.sleep(.8)
        self.endpoint.request("/probe/reset_render_counts", {})
        first = self.render_counts()
        begin = self.endpoint.request("/diagnostics/runtime")["snapshot"]["playback"]
        cpu_before = process_sample(self.child.process.pid)
        started = time.perf_counter()
        observations = []
        for _ in range(10):
            time.sleep(.5)
            observations.append({"qpc_ns": time.perf_counter_ns(), "visible": bool(win32gui.IsWindowVisible(self.own()))})
        elapsed = time.perf_counter() - started
        cpu_after = process_sample(self.child.process.pid)
        end = self.endpoint.request("/diagnostics/runtime")["snapshot"]["playback"]
        last = self.render_counts()
        evidence.update(before_geometry=before_geometry, interval_seconds=elapsed, visibility=observations,
                        render_before=first, render_after=last, playback_before=begin, playback_after=end,
                        cpu_before=cpu_before, cpu_after=cpu_after,
                        cpu_percent=(cpu_after["cpu_seconds"] - cpu_before["cpu_seconds"]) / elapsed * 100)
        require(first and set(first) == set(last), "Missing or changed render-count schema")
        require(first == last, "Hidden render counters increased")
        require(all(not item["visible"] for item in observations), "Window became visible during hidden interval")
        for value in (begin, end):
            require(value["is_playing"] and not value["is_loading"] and value["active_stream_running"]
                    and value["active_stream_matches_current"], "Hidden output was not actively playing")
        require(end["position_frames"] > begin["position_frames"], "Hidden output position did not advance")
        require(end["current_time_secs"] - begin["current_time_secs"] >= 4, "Hidden progress was substantially shorter than five seconds")
        require(end["output_callback_activity_count"] > begin["output_callback_activity_count"], "Output callbacks did not continue")
        self.hidden_pause_diagnostic(evidence)
        self.restore_second(evidence)
        require(evidence["restored"]["window_rect"] == before_geometry["window_rect"], "Restore changed window geometry")
        require(evidence["restored"]["client"] == before_geometry["client"], "Restore changed client geometry")
        self.capture("first-restore", wait_seconds=3)

    def hidden_pause_diagnostic(self, evidence):
        diagnostic = {"purpose": "Compare hidden playing and paused process cost; no CPU budget or thread-level attribution",
                      "status": "collecting"}
        evidence["hidden_paused_diagnostic"] = diagnostic
        try:
            self.endpoint.request("/domain/playback/pause", {})
            wait_for(lambda: self.endpoint.state()["is_paused"], "hidden paused diagnostic state")
            time.sleep(.3)
            before = self.endpoint.request("/diagnostics/runtime")["snapshot"]["playback"]
            counts_before = self.render_counts()
            cpu_before = process_sample(self.child.process.pid)
            started = time.perf_counter()
            observations = []
            for _ in range(6):
                time.sleep(.5)
                observations.append({"qpc_ns": time.perf_counter_ns(),
                                     "visible": bool(win32gui.IsWindowVisible(self.own()))})
            elapsed = time.perf_counter() - started
            cpu_after = process_sample(self.child.process.pid)
            counts_after = self.render_counts()
            after = self.endpoint.request("/diagnostics/runtime")["snapshot"]["playback"]
            cpu_delta = cpu_after["cpu_seconds"] - cpu_before["cpu_seconds"]
            diagnostic.update(
                status="collected", interval_seconds=elapsed, visibility=observations,
                playback_before=before, playback_after=after,
                render_before=counts_before, render_after=counts_after,
                render_deltas={key: counts_after[key] - value
                               if key in counts_after and counts_after[key] >= value else None
                               for key, value in counts_before.items()},
                render_schema_matches=set(counts_before) == set(counts_after),
                cpu_before=cpu_before, cpu_after=cpu_after, cpu_seconds_delta=cpu_delta,
                cpu_percent=cpu_delta / elapsed * 100,
                playing_minus_paused_cpu_percentage_points=evidence["cpu_percent"] - cpu_delta / elapsed * 100,
                paused_workload_verified=before["is_paused"] and after["is_paused"]
                    and not before["is_loading"] and not after["is_loading"]
                    and all(not item["visible"] for item in observations),
                note="Whole-process diagnostics only. A warm shared stream can still dispatch callbacks while paused; the difference is not an isolated UI/DSP measurement.",
            )
        finally:
            diagnostic["resume_response"] = self.endpoint.request("/domain/playback/play", {})
            wait_for(lambda: self.endpoint.state()["is_playing"], "restore playing after hidden paused diagnostic")

    def repeat_hide_restore(self, evidence):
        before = self.window.metadata()
        require(win32gui.IsWindowVisible(self.own()), "First restore did not leave visible window")
        self.hide(repeat=True)
        evidence["before"] = before
        evidence["hidden_icon"] = self.icon_rect()
        self.restore_second(evidence)
        require(evidence["restored"]["window_rect"] == before["window_rect"], "Repeated restore changed geometry")
        self.capture("second-restore", wait_seconds=3)

    def menu_tree(self, menu, depth=0):
        require(depth <= 4, "Native menu nesting exceeds fixture bound")
        count = user.GetMenuItemCount(menu)
        require(0 <= count <= 64, "Invalid or oversized native menu")
        items = []
        for index in range(count):
            text = c.create_unicode_buffer(1024)
            user.GetMenuStringW(menu, index, text, len(text), win32con.MF_BYPOSITION)
            flags = user.GetMenuState(menu, index, win32con.MF_BYPOSITION)
            require(flags != 0xffffffff, "Native menu item disappeared")
            submenu = user.GetSubMenu(menu, index)
            items.append({"index": index, "text": text.value, "id": user.GetMenuItemID(menu, index),
                          "flags": flags, "enabled": not bool(flags & 3), "checked": bool(flags & 8),
                          "separator": bool(flags & win32con.MF_SEPARATOR),
                          "children": self.menu_tree(submenu, depth + 1) if submenu else []})
        return items

    def key(self, vk):
        foreground = win32gui.GetForegroundWindow()
        self.own(foreground)
        try:
            win32api.keybd_event(vk, 0, 0, 0)
            time.sleep(.03)
        finally:
            win32api.keybd_event(vk, 0, win32con.KEYEVENTF_KEYUP, 0)
        time.sleep(.06)

    def dismiss_menu(self):
        if self.child and self.child.process.poll() is None:
            if owned_windows(self.child.process.pid, class_name="#32768"):
                self.key(win32con.VK_ESCAPE)

    def choose_menu(self, label):
        self.dismiss_menu()
        hwnd = self.own()
        # This is the registered production shell callback, not a probe action.
        # Version-4 lParam carries the notification in LOWORD and icon ID in HIWORD.
        rect = win32gui.GetWindowRect(hwnd)
        x, y = rect[0] + 100, rect[1] + 100
        packed = (x & 0xffff) | ((y & 0xffff) << 16)
        win32gui.PostMessage(hwnd, self.tray_message, packed, (TRAY_ID << 16) | win32con.WM_CONTEXTMENU)
        menu_hwnd = wait_for(lambda: next(iter(owned_windows(self.child.process.pid, class_name="#32768")), None), "owned native tray popup")
        self.own(menu_hwnd)
        result = c.c_size_t()
        require(user.SendMessageTimeoutW(menu_hwnd, MN_GETHMENU, 0, 0, 3, 2000, c.byref(result)), "Cannot retrieve live HMENU")
        menu = result.value
        require(menu, "Popup returned no HMENU")
        tree = self.menu_tree(menu)
        record = {"menu_hwnd": menu_hwnd, "owner_hwnd": hwnd, "hmenu": menu, "items": tree, "requested_label": label}
        self.report["menus"].append(record)
        self.save()
        matches = [entry for entry in tree if entry["text"] == label]
        require(len(matches) == 1 and matches[0]["enabled"], f"Expected one enabled native menu item: {label}")
        require(any(entry["children"] for entry in tree), "Native submenu evidence missing")
        index = matches[0]["index"]
        image_path = self.out / f"menu-{len(self.report['menus'])}.png"
        ImageGrab.grab(bbox=win32gui.GetWindowRect(menu_hwnd), all_screens=True).save(image_path)
        record["capture"] = {"file": image_path.name, "sha256": sha(image_path)}
        self.key(win32con.VK_HOME)
        for _ in range(len(tree) + 2):
            self.own(menu_hwnd)
            flags = user.GetMenuState(menu, index, win32con.MF_BYPOSITION)
            require(flags != 0xffffffff, "Menu closed before selection")
            if flags & win32con.MF_HILITE:
                record["selected_index"] = index
                record["selected_id"] = matches[0]["id"]
                record["highlight_verified"] = True
                self.save()
                self.key(win32con.VK_RETURN)
                return record
            self.key(win32con.VK_DOWN)
        raise AssertionError("Native menu keyboard selection did not reach the requested item")

    def overlays(self):
        return owned_windows(self.child.process.pid, title="SPlayer Next Desktop Lyric")

    def overlay_toggle(self, evidence):
        evidence["before"] = self.overlays()
        require(not evidence["before"], "Fresh data unexpectedly has an overlay")
        evidence["open_menu"] = self.choose_menu("开启桌面歌词")
        evidence["opened"] = wait_for(self.overlays, "native menu opens desktop lyrics")
        evidence["visible"] = [bool(win32gui.IsWindowVisible(hwnd)) for hwnd in evidence["opened"]]
        require(all(evidence["visible"]), "Overlay HWND exists but is hidden")
        evidence["close_menu"] = self.choose_menu("关闭桌面歌词")
        wait_for(lambda: not self.overlays(), "native menu closes desktop lyrics")
        evidence["after"] = self.overlays()

    def recreate_tray(self, evidence):
        self.own()
        evidence["before"] = self.icon_rect()
        require(evidence["before"]["present"], "Owned icon was not registered")
        data = NotifyData(cbSize=c.sizeof(NotifyData), hWnd=self.window.hwnd, uID=TRAY_ID)
        require(shell.Shell_NotifyIconW(2, c.byref(data)), "Cannot remove our icon for reconstruction test")
        wait_for(lambda: not self.icon_rect()["present"], "owned icon deletion observable")
        evidence["removed"] = self.icon_rect()
        message = win32gui.RegisterWindowMessage("TaskbarCreated")
        win32gui.PostMessage(self.own(), message, 0, 0)
        wait_for(lambda: self.icon_rect()["present"], "directed TaskbarCreated re-adds owned icon")
        evidence["after"] = self.icon_rect()
        evidence["message"] = {"id": message, "target_hwnd": self.window.hwnd, "broadcast": False}

    def quit(self, evidence):
        evidence["menu"] = self.choose_menu("退出")
        require(self.child.process.wait(timeout=20) == 0, "Native menu Quit returned nonzero exit")
        evidence["pid"] = self.child.process.pid
        evidence["exit_code"] = self.child.process.poll()
        evidence["windows"] = owned_windows(self.child.process.pid)
        wait_for(lambda: not self.icon_rect()["present"], "Quit removes owned tray icon")
        evidence["icon_after"] = self.icon_rect()
        require(not evidence["windows"], "Owned process windows remained after Quit")

    def cleanup_quit(self):
        if not self.window:
            return
        recovery = {}
        self.report["cleanup_normal_quit"] = recovery
        if not win32gui.IsWindowVisible(self.own()):
            try:
                self.restore_second(recovery)
            except Exception as error:
                recovery["restore_error"] = str(error)
        self.dismiss_menu()
        recovery["menu"] = self.choose_menu("退出")

    def cleanup(self):
        errors = []
        if self.child:
            try:
                self.child.close(graceful=self.cleanup_quit)
            except Exception as error:
                errors.append(f"Primary cleanup: {error}")
            self.report["exit"] = self.child.exit
        for second in self.seconds:
            try:
                second.close()
            except Exception as error:
                errors.append(f"Second cleanup: {error}")
        self.report["secondary_exits"] = [second.exit for second in self.seconds]
        if self.endpoint:
            try:
                self.endpoint.close()
            except Exception as error:
                errors.append(f"Probe cleanup: {error}")
        if self.proxy:
            self.proxy.shutdown()
            self.proxy.server_close()
            self.proxy_thread.join(timeout=3)
            if self.proxy_thread.is_alive():
                errors.append("Rejecting proxy thread did not stop within three seconds")
        if self.window:
            try:
                self.report["icon_after_cleanup"] = self.icon_rect()
            except Exception as error:
                errors.append(f"Icon cleanup observation: {error}")
        self.report["cleanup_errors"] = errors
        exits = [self.report.get("exit"), *self.report["secondary_exits"]]
        clean = all(value and value["code"] == 0 and not value["terminated_by_harness"] for value in exits)
        checks = self.report["checks"]
        self.report["status"] = "passed_bounded_p2_checks" if len(checks) == 5 and all(item["passed"] for item in checks) and clean and not errors and "fatal" not in self.report else "failed"
        self.save()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/lyne-desktop-gpui.exe")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    dpi_aware()
    harness = Harness(args)
    try:
        harness.start()
        harness.check("hidden_playback_5s_and_second_instance_restore", harness.hidden_playback)
        harness.check("repeated_hide_restore_focus_geometry", harness.repeat_hide_restore)
        harness.check("real_tray_menu_overlay_toggle", harness.overlay_toggle)
        harness.check("directed_taskbar_created_reconstruction", harness.recreate_tray)
        harness.check("real_tray_menu_quit_and_icon_removal", harness.quit)
    except BaseException as error:
        harness.report["fatal"] = f"{type(error).__name__}: {error}"
        harness.report["traceback"] = traceback.format_exc()
    finally:
        harness.cleanup()
    print(json.dumps({"status": harness.report["status"], "result": str(harness.out / "result.json")}, ensure_ascii=False))
    return 0 if harness.report["status"] == "passed_bounded_p2_checks" else 1


if __name__ == "__main__":
    raise SystemExit(main())
