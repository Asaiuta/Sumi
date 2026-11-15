"""Windows collectors. Read-only process accounting; no working-set trimming."""

import ctypes as c
import ctypes.wintypes as w
import math
import platform
import time

import psutil
import win32api
import win32con
import win32gui
import win32process
import win32ui
from PIL import Image, ImageStat

kernel = c.WinDLL("kernel32", use_last_error=True)
psapi = c.WinDLL("psapi", use_last_error=True)
user = c.WinDLL("user32", use_last_error=True)
kernel.OpenProcess.argtypes = [w.DWORD, w.BOOL, w.DWORD]
kernel.OpenProcess.restype = w.HANDLE
kernel.CloseHandle.argtypes = [w.HANDLE]
psapi.QueryWorkingSet.argtypes = [w.HANDLE, c.c_void_p, w.DWORD]
psapi.QueryWorkingSet.restype = w.BOOL
user.GetDpiForWindow.argtypes = [w.HWND]
user.GetDpiForWindow.restype = w.UINT
user.PrintWindow.argtypes = [w.HWND, w.HDC, w.UINT]
user.PrintWindow.restype = w.BOOL


def dpi_aware():
    if c.sizeof(c.c_void_p) != 8:
        raise RuntimeError("64-bit Python required for working-set/PDH structures")
    user.SetProcessDpiAwarenessContext.argtypes = [c.c_void_p]
    user.SetProcessDpiAwarenessContext(c.c_void_p(-4))


def hardware_metadata():
    adapters = []
    for index in range(32):
        try:
            device = win32api.EnumDisplayDevices(None, index)
        except win32api.error:
            break
        adapters.append(
            dict(
                device_name=device.DeviceName,
                description=device.DeviceString,
                device_id=device.DeviceID,
                state_flags=device.StateFlags,
            )
        )
    return dict(
        cpu=platform.processor(), total_ram_bytes=psutil.virtual_memory().total, display_adapters=adapters
    )


def private_working_set(pid):
    handle = kernel.OpenProcess(0x410, False, pid)
    if not handle:
        raise c.WinError(c.get_last_error())
    try:
        count = max(8192, psutil.Process(pid).memory_info().rss // 4096 + 4096)
        for _ in range(5):
            buf = (c.c_size_t * count)()
            if psapi.QueryWorkingSet(handle, buf, c.sizeof(buf)):
                entries = buf[0]
                if entries >= count:
                    raise RuntimeError("QueryWorkingSet returned oversized entry count")
                private = sum(not (buf[i] & (1 << 8)) for i in range(1, entries + 1))
                return dict(
                    resident_bytes=entries * 4096,
                    private_working_set_bytes=private * 4096,
                    shareable_working_set_bytes=(entries - private) * 4096,
                )
            error = c.get_last_error()
            if error not in (24, 122):
                raise c.WinError(error)
            count *= 2
        raise RuntimeError("QueryWorkingSet buffer unstable after five attempts")
    finally:
        kernel.CloseHandle(handle)


class PdhValue(c.Structure):
    _fields_ = [("status", w.DWORD), ("value", c.c_double)]


class PdhItem(c.Structure):
    _fields_ = [("name", w.LPWSTR), ("value", PdhValue)]


class GpuCounters:
    PATHS = {
        "engine_utilization_percent": r"\GPU Engine(*)\Utilization Percentage",
        "dedicated_allocation_bytes": r"\GPU Process Memory(*)\Dedicated Usage",
        "shared_allocation_bytes": r"\GPU Process Memory(*)\Shared Usage",
    }

    def __init__(self, pid):
        self.pid = pid
        self.query = w.HANDLE()
        self.counters = {}
        self.errors = {}
        self.dll = c.WinDLL("pdh")
        self.dll.PdhOpenQueryW.argtypes = [w.LPCWSTR, c.c_size_t, c.POINTER(w.HANDLE)]
        self.dll.PdhAddEnglishCounterW.argtypes = [w.HANDLE, w.LPCWSTR, c.c_size_t, c.POINTER(w.HANDLE)]
        self.dll.PdhCollectQueryData.argtypes = [w.HANDLE]
        self.dll.PdhCloseQuery.argtypes = [w.HANDLE]
        self.dll.PdhGetFormattedCounterArrayW.argtypes = [
            w.HANDLE,
            w.DWORD,
            c.POINTER(w.DWORD),
            c.POINTER(w.DWORD),
            c.c_void_p,
        ]
        status = self.dll.PdhOpenQueryW(None, 0, c.byref(self.query))
        if status:
            raise OSError(f"PdhOpenQueryW: 0x{status & 0xFFFFFFFF:08x}")
        for key, path in self.PATHS.items():
            counter = w.HANDLE()
            status = self.dll.PdhAddEnglishCounterW(self.query, path, 0, c.byref(counter))
            if status:
                self.errors[key] = f"PdhAddEnglishCounterW: 0x{status & 0xFFFFFFFF:08x}"
            else:
                self.counters[key] = counter
        self.dll.PdhCollectQueryData(self.query)  # rate counters require a previous sample

    def sample(self):
        status = self.dll.PdhCollectQueryData(self.query)
        if status:
            return dict(status="unavailable", reason=f"PdhCollectQueryData: 0x{status & 0xFFFFFFFF:08x}")
        result = {}
        for key, counter in self.counters.items():
            size, count = w.DWORD(), w.DWORD()
            status = self.dll.PdhGetFormattedCounterArrayW(
                counter, 0x200 | 0x8000, c.byref(size), c.byref(count), None
            )
            if (status & 0xFFFFFFFF) != 0x800007D2:
                result[key] = dict(status="unavailable", reason=f"PDH size: 0x{status & 0xFFFFFFFF:08x}")
                continue
            # Wildcard membership can change between size and data calls.
            for _ in range(3):
                buffer = c.create_string_buffer(size.value)
                status = self.dll.PdhGetFormattedCounterArrayW(
                    counter, 0x200 | 0x8000, c.byref(size), c.byref(count), buffer
                )
                if (status & 0xFFFFFFFF) != 0x800007D2:
                    break
            if status:
                result[key] = dict(status="unavailable", reason=f"PDH data: 0x{status & 0xFFFFFFFF:08x}")
                continue
            items = c.cast(buffer, c.POINTER(PdhItem))
            values = {
                items[i].name: items[i].value.value
                for i in range(count.value)
                if items[i].name.startswith(f"pid_{self.pid}_")
                and items[i].value.status in (0, 1)
                and math.isfinite(items[i].value.value)
            }
            result[key] = dict(
                status="collected" if values else "unavailable",
                instances=values,
                reason=None if values else "no valid instances for target PID",
            )
        result.update({key: dict(status="unavailable", reason=error) for key, error in self.errors.items()})
        return result

    def close(self):
        if self.query:
            self.dll.PdhCloseQuery(self.query)
            self.query = w.HANDLE()


def host_load():
    builds = []
    for process in psutil.process_iter(["name"]):
        if (process.info["name"] or "").lower() in ("cargo.exe", "rustc.exe", "link.exe", "cl.exe"):
            builds.append(dict(pid=process.pid, name=process.info["name"]))
    return dict(available_bytes=psutil.virtual_memory().available, build_processes=builds)


def process_sample(pid):
    process = psutil.Process(pid)
    cpu = process.cpu_times()
    mem = process.memory_info()
    return dict(
        pid=pid,
        cpu_seconds=cpu.user + cpu.system,
        rss_bytes=mem.rss,
        private_bytes=getattr(mem, "private", None),
        threads=process.num_threads(),
        handles=process.num_handles(),
    )


class NativeWindow:
    def __init__(self, process, width=1280, height=800):
        self.process = process
        deadline = time.perf_counter() + 30
        self.hwnd = None
        while time.perf_counter() < deadline:
            matches = []

            def visit(hwnd, _):
                if win32process.GetWindowThreadProcessId(hwnd)[1] == process.pid and win32gui.GetWindowText(
                    hwnd
                ):
                    rect = win32gui.GetClientRect(hwnd)
                    if rect[2] > 200 and rect[3] > 200:
                        matches.append(hwnd)

            win32gui.EnumWindows(visit, None)
            if matches:
                self.hwnd = matches[0]
                break
            if process.poll() is not None:
                raise RuntimeError(f"UI exited before window creation: {process.returncode}")
            time.sleep(0.1)
        if not self.hwnd:
            raise TimeoutError("owned native window did not appear")
        win32gui.ShowWindow(self.hwnd, win32con.SW_RESTORE)
        scale = user.GetDpiForWindow(self.hwnd) / 96
        target = (round(width * scale), round(height * scale))
        for _ in range(4):
            left, top, right, bottom = win32gui.GetWindowRect(self.hwnd)
            _, _, cw, ch = win32gui.GetClientRect(self.hwnd)
            win32gui.MoveWindow(
                self.hwnd, 80, 80, right - left + target[0] - cw, bottom - top + target[1] - ch, True
            )
            time.sleep(0.2)
            if win32gui.GetClientRect(self.hwnd)[2:] == target:
                break
        if win32gui.GetClientRect(self.hwnd)[2:] != target:
            raise RuntimeError("native client dimensions did not settle")

    def metadata(self):
        monitor = win32api.GetMonitorInfo(
            win32api.MonitorFromWindow(self.hwnd, win32con.MONITOR_DEFAULTTONEAREST)
        )
        mode = win32api.EnumDisplaySettings(monitor["Device"], win32con.ENUM_CURRENT_SETTINGS)
        return dict(
            hwnd=self.hwnd,
            title=win32gui.GetWindowText(self.hwnd),
            client=list(win32gui.GetClientRect(self.hwnd)),
            dpi=user.GetDpiForWindow(self.hwnd),
            monitor=monitor,
            nominal_refresh_hz=mode.DisplayFrequency,
            refresh_source="EnumDisplaySettings integer mode rate, not measured VRR cadence",
            window_rect=list(win32gui.GetWindowRect(self.hwnd)),
            foreground=win32gui.GetForegroundWindow() == self.hwnd,
            minimized=bool(win32gui.IsIconic(self.hwnd)),
            cursor=list(win32gui.GetCursorPos()),
        )

    def click(self, x, y):
        scale = user.GetDpiForWindow(self.hwnd) / 96
        x, y = round(x * scale), round(y * scale)
        packed = (y << 16) | (x & 65535)
        win32gui.PostMessage(self.hwnd, win32con.WM_MOUSEMOVE, 0, packed)
        start = time.perf_counter_ns()
        win32gui.PostMessage(self.hwnd, win32con.WM_LBUTTONDOWN, 1, packed)
        win32gui.PostMessage(self.hwnd, win32con.WM_LBUTTONUP, 0, packed)
        return start, time.perf_counter_ns()

    def key(self, key):
        win32gui.PostMessage(self.hwnd, win32con.WM_KEYDOWN, key, 0)
        win32gui.PostMessage(self.hwnd, win32con.WM_KEYUP, key, 0)

    def minimize(self, minimized):
        win32gui.ShowWindow(self.hwnd, win32con.SW_MINIMIZE if minimized else win32con.SW_RESTORE)

    def capture(self):
        _, _, width, height = win32gui.GetClientRect(self.hwnd)
        dc = win32gui.GetDC(self.hwnd)
        source = win32ui.CreateDCFromHandle(dc)
        target = source.CreateCompatibleDC()
        bitmap = win32ui.CreateBitmap()
        bitmap.CreateCompatibleBitmap(source, width, height)
        previous = target.SelectObject(bitmap)
        try:
            start = time.perf_counter_ns()
            ok = user.PrintWindow(self.hwnd, target.GetSafeHdc(), 3)
            end = time.perf_counter_ns()
            image = Image.frombuffer(
                "RGB", (width, height), bitmap.GetBitmapBits(True), "raw", "BGRX", 0, 1
            ).copy()
            if not ok or sum(ImageStat.Stat(image).stddev) < 5:
                raise RuntimeError("PrintWindow failed or returned an empty image")
            return image, start, end
        finally:
            target.SelectObject(previous)
            win32gui.DeleteObject(bitmap.GetHandle())
            target.DeleteDC()
            source.DeleteDC()
            win32gui.ReleaseDC(self.hwnd, dc)

    def close(self):
        if self.process.poll() is None and win32gui.IsWindow(self.hwnd):
            win32gui.PostMessage(self.hwnd, win32con.WM_CLOSE, 0, 0)
