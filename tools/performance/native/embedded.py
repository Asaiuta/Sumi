"""Explicit native-probe build controller. No listener or fake audio runtime."""

import json
import math
from pathlib import Path
import threading
import time

from fixture import OwnedChild


class ApplicationError(RuntimeError):
    """A valid request rejected by the application without a protocol failure."""


def read_json(path, limit):
    with open(path, "rb") as stream:
        raw = stream.read(limit + 1)
    if len(raw) > limit:
        raise ValueError(f"Probe response exceeds {limit} bytes")
    return json.loads(raw)


def validate_ready(value, pid):
    if value.get("protocol") != 1 or value.get("pid") != pid:
        raise ValueError("Probe protocol or owned process identity mismatch")
    for key, prefix in (("request_event", "Request"), ("response_event", "Response")):
        name = value.get(key, "")
        expected = f"Local\\SumiProbe{prefix}-{pid}-"
        if not isinstance(name, str) or not name.startswith(expected) or not name[len(expected) :].isdigit():
            raise ValueError("Invalid owned probe event name")
    return value


def validate_response(value, request_id):
    if not isinstance(value, dict) or value.get("id") != request_id:
        raise ValueError("Stale or invalid probe response identity")
    if set(value) == {"id", "error"}:
        raise ApplicationError(f"Application operation failed: {value['error']}")
    if set(value) != {"id", "result"} or not isinstance(value["result"], dict):
        raise ValueError("Invalid probe completion envelope")
    return value["result"]


class EmbeddedEndpoint:
    """Single in-flight request, bounded wait; a timeout poisons this session.

    The collector sends the same stable operation names the native worker decodes.
    """

    OPERATIONS = frozenset(
        {
            "state",
            "settings",
            "dpi_event",
            "audio_settings",
            "download_settings",
            "download_enqueue",
            "download_page",
            "download_action",
            "download_clear",
            "download_progress",
            "diagnostics",
            "catalog",
            "catalog_resolve_stream",
            "catalog_lyrics",
            "library_roots",
            "webdav_source",
            "scan_settings",
            "rescan",
            "cancel_scan",
            "remove_root",
            "lyrics",
            "scan",
            "scan_status",
            "queue",
            "visual",
            "visual_account",
            "visual_download_settings",
            "visual_playlist",
            "queue_fixture",
            "queue_snapshot",
            "start_queue_frame_measure",
            "stop_queue_frame_measure",
            "play",
            "pause",
            "seek",
            "speed",
            "ab_loop",
            "next",
            "render_counts",
            "reset_render_counts",
            "open_player",
            "close_player",
            "hide",
            "quit",
        }
    )

    def __init__(self, child, directory, timeout=30):
        import win32con
        import win32event

        self.events = win32event
        self.child, self.directory = child, Path(directory)
        self.lock = threading.Lock()
        self.request_id = 0
        self.failed = False
        self.handles = []
        deadline = time.monotonic() + timeout
        while True:
            if child.process.poll() is not None:
                raise RuntimeError(f"Native startup exited {child.process.returncode}; see stderr.log")
            try:
                ready = read_json(self.directory / "ready.json", 4096)
                break
            except (FileNotFoundError, json.JSONDecodeError):
                if time.monotonic() >= deadline:
                    raise TimeoutError("Embedded probe readiness") from None
                time.sleep(0.05)
        ready = validate_ready(ready, child.process.pid)
        try:
            for key in ("request_event", "response_event"):
                self.handles.append(win32event.OpenEvent(win32con.SYNCHRONIZE | 2, False, ready[key]))
        except BaseException:
            self.close()
            raise

    def command(self, operation, body=None, timeout=5):
        if operation not in self.OPERATIONS:
            raise ValueError(f"Unsupported native-probe operation: {operation}")
        if not math.isfinite(timeout) or timeout <= 0:
            raise ValueError("Probe timeout must be finite and positive")
        command = dict(body or {})
        command["operation"] = operation
        with self.lock:
            if self.failed or len(self.handles) != 2:
                raise RuntimeError("Probe session is closed or failed")
            self.request_id += 1
            raw = json.dumps(dict(id=self.request_id, command=command), allow_nan=False).encode()
            if len(raw) > 65536:
                raise ValueError("Probe command exceeds 64 KiB")
            try:
                (self.directory / "request.json").write_bytes(raw)
                self.events.SetEvent(self.handles[0])
                result = self.events.WaitForSingleObject(self.handles[1], math.ceil(timeout * 1000))
                if result != self.events.WAIT_OBJECT_0:
                    raise TimeoutError("Embedded operation completion")
                value = validate_response(
                    read_json(self.directory / "response.json", 32 * 1024 * 1024), self.request_id
                )
            except ApplicationError:
                raise
            except BaseException:
                self.failed = True
                raise
        if operation == "diagnostics":
            value = {"snapshot": value["diagnostics"]}
        return value

    def state(self):
        return self.command("state")["state"]

    def close(self):
        with self.lock:
            for handle in self.handles:
                handle.Close()
            self.handles.clear()


def start_embedded(binary, directory, *, no_activate=False, offline_network=False):
    directory = Path(directory)
    probe = directory / "probe"
    environment = {"SUMI_DATA_DIR": str((directory / "data").resolve())}
    if offline_network:
        blocked_proxy = "http://127.0.0.1:9"
        for name in ("HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"):
            environment[name] = blocked_proxy
        environment.update(NO_PROXY="", no_proxy="")
    child = OwnedChild(
        binary,
        directory,
        env=environment,
        args=("--native-probe", str(probe)) + (("--probe-no-activate",) if no_activate else ()),
    )
    try:
        return child, EmbeddedEndpoint(child, probe)
    except BaseException:
        child.close()
        raise
