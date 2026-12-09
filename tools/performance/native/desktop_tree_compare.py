"""Process-tree comparison between the GPUI desktop app and an Electron player.

Both sides are measured the same way: recursive process tree, 0.5 s cadence, a
settle delay then a fixed sampling window, median reported. Private working set
(`PrivateWorkingSetSize`, the number Task Manager's "Memory" column shows) is
the primary memory axis; RSS is kept as a reference because it also counts pages
the process shares with system DLLs. Sumi runs from
the `native-probe` build so the same library can be scanned and played through
the owned probe channel; the Electron side receives the track as a cold-start
argument or uses its own persisted library.

Cold start is timed with the same detector for both apps: poll the process tree
for a visible top-level window (20 ms), then poll window pixels until three
consecutive grabs are identical, which means the first frame has settled. Peak
private working set covers the same 30 s startup window.

GPU counters come from `typeperf` (PDH). They are read-only and need no
elevation; `PresentMon` does need one, so presented-frame statistics are out of
scope here.

Example:

    python tools/performance/native/desktop_tree_compare.py sumi idle \
        --binary target/release/sumi-desktop-gpui.exe \
        --library-root "D:/Music" --out OUT --gpu
    python tools/performance/native/desktop_tree_compare.py electron play \
        --app-bin "%LOCALAPPDATA%/Programs/SPlayer-Next/SPlayer-Next.exe" \
        --profile real --track song.flac --out OUT --gpu

`ELECTRON_RUN_AS_NODE` is stripped from the child environment: inherited from a
Node host it turns Electron into plain Node, which then tries to execute the
audio file as a script.
"""

import argparse
import csv
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

import psutil

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(Path(__file__).resolve().parent))

WIDTH, HEIGHT = 1280, 800
SETTLE = 15.0
WINDOW = 60.0
INTERVAL = 0.5
STARTUP_SECONDS = 30.0
STARTUP_INTERVAL = 0.1
WINDOW_POLL = 0.02
BLOCKED_PROXY = "http://127.0.0.1:9"

GPU_COUNTERS = (
    r"\GPU Process Memory(*)\Dedicated Usage",
    r"\GPU Process Memory(*)\Shared Usage",
    r"\GPU Engine(*)\Utilization Percentage",
)
PID_IN_INSTANCE = re.compile(r"pid_(\d+)_")


def tree_pids(root_pid):
    try:
        root = psutil.Process(root_pid)
        return [root_pid, *[p.pid for p in root.children(recursive=True)]]
    except psutil.Error:
        return [root_pid]


def snapshot(cache, root_pid):
    """CPU is the percentage since the previous call on the same cached Process."""
    rss = private_ws = cpu = 0.0
    threads = handles = 0
    live = 0
    for pid in tree_pids(root_pid):
        proc = cache.get(pid)
        if proc is None:
            try:
                proc = cache[pid] = psutil.Process(pid)
            except psutil.Error:
                continue
        try:
            with proc.oneshot():
                info = proc.memory_full_info()
                rss += info.rss
                private_ws += getattr(info, "uss", 0)
                threads += proc.num_threads()
                handles += getattr(proc, "num_handles", lambda: 0)()
            cpu += proc.cpu_percent(None)
            live += 1
        except psutil.Error:
            cache.pop(pid, None)
    return {
        "rss": rss,
        "private_ws": private_ws,
        "cpu": cpu,
        "procs": live,
        "threads": threads,
        "handles": handles,
    }


def collect(root_pid, seconds, interval):
    cache = {}
    snapshot(cache, root_pid)  # prime cpu_percent counters
    time.sleep(interval)
    samples = []
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        samples.append(snapshot(cache, root_pid))
        time.sleep(interval)
    return samples


def summarize(samples):
    """Private working set leads: this is what Task Manager's Memory column shows."""

    def pick(key, fn):
        return fn([s[key] for s in samples])

    return {
        "samples": len(samples),
        "private_ws_mib_median": round(pick("private_ws", statistics.median) / 2**20, 1),
        "private_ws_mib_max": round(pick("private_ws", max) / 2**20, 1),
        "rss_mib_median": round(pick("rss", statistics.median) / 2**20, 1),
        "rss_mib_max": round(pick("rss", max) / 2**20, 1),
        "cpu_pct_median": round(pick("cpu", statistics.median), 1),
        "cpu_pct_max": round(pick("cpu", max), 1),
        "procs_median": pick("procs", statistics.median),
        "threads_median": pick("threads", statistics.median),
        "handles_median": pick("handles", statistics.median),
    }


def top_window(pid):
    """Visible top-level window owned by the process tree, largest area first."""
    try:
        import win32gui
        import win32process
    except ImportError:
        return None
    pids = set(tree_pids(pid))
    found = []

    def enum(hwnd, _):
        owner = win32process.GetWindowThreadProcessId(hwnd)[1]
        if owner in pids and win32gui.IsWindowVisible(hwnd):
            left, top, right, bottom = win32gui.GetWindowRect(hwnd)
            if right - left > 200 and bottom - top > 200:
                found.append((hwnd, (right - left) * (bottom - top)))
        return True

    win32gui.EnumWindows(enum, None)
    if not found:
        return None
    found.sort(key=lambda item: item[1], reverse=True)
    return found[0][0]


def wait_visible(pid, deadline):
    while time.monotonic() < deadline:
        hwnd = top_window(pid)
        if hwnd:
            return hwnd
        time.sleep(WINDOW_POLL)
    return None


def frame_signature(hwnd):
    """Cheap fingerprint of the window pixels; equal values mean a still frame."""
    try:
        import win32gui
        from PIL import ImageGrab
    except ImportError:
        return None
    rect = win32gui.GetWindowRect(hwnd)
    image = ImageGrab.grab(bbox=rect).convert("L").resize((64, 40))
    return image.tobytes()


def frame_spread(data):
    mean = sum(data) / len(data)
    return (sum((value - mean) ** 2 for value in data) / len(data)) ** 0.5


def startup_report(root_pid, spawned_at, deadline):
    """Time the first visible window, the first painted frame and the settle point.

    `first_paint_ms` is the first grab whose pixels carry real content, so a
    blank window shell does not count. `settled_ms` is three consecutive grabs
    that differ by less than 1.5 grey levels; animated pages never settle and
    report `None` instead of a fake number.
    """
    visible_at = paint_at = settled_at = None
    peak_rss = peak_private_ws = peak_procs = 0
    hwnd = None
    cache = {}
    previous = None
    stable = 0
    while time.monotonic() < deadline:
        sample = snapshot(cache, root_pid)
        peak_rss = max(peak_rss, sample["rss"])
        peak_private_ws = max(peak_private_ws, sample["private_ws"])
        peak_procs = max(peak_procs, sample["procs"])
        now = time.monotonic()
        if hwnd is None:
            hwnd = top_window(root_pid)
            if hwnd:
                visible_at = now
        else:
            signature = frame_signature(hwnd)
            if signature is not None:
                if paint_at is None and frame_spread(signature) > 3:
                    paint_at = now
                if paint_at is not None:
                    if previous is not None:
                        drift = sum(
                            abs(a - b) for a, b in zip(signature, previous)
                        ) / len(signature)
                        stable = stable + 1 if drift <= 1.5 else 0
                    previous = signature
                    if stable >= 3:
                        settled_at = now
                        break
            if paint_at is not None and now > paint_at + 20:
                break
        time.sleep(STARTUP_INTERVAL)
    return {
        "window_visible_ms": round((visible_at - spawned_at) * 1000) if visible_at else None,
        "first_paint_ms": round((paint_at - spawned_at) * 1000) if paint_at else None,
        "settled_ms": round((settled_at - spawned_at) * 1000) if settled_at else None,
        "peak_rss_mib": round(peak_rss / 2**20, 1),
        "peak_private_ws_mib": round(peak_private_ws / 2**20, 1),
        "peak_procs": peak_procs,
    }


def gpu_capture(path, seconds, pids):
    """Read GPU counters for the given pids through a single typeperf run."""
    counters = list(GPU_COUNTERS)
    cmd = ["typeperf", *counters, "-si", "1", "-sc", str(int(seconds)), "-o", str(path), "-y"]
    try:
        subprocess.run(cmd, capture_output=True, timeout=seconds + 30)
    except (OSError, subprocess.TimeoutExpired):
        return None
    if not path.exists():
        return None

    rows = list(csv.reader(path.open(encoding="utf-8", errors="replace")))
    if len(rows) < 2:
        return None
    wanted = {str(pid) for pid in pids}
    index = []
    for column, header in enumerate(rows[0][1:], start=1):
        match = PID_IN_INSTANCE.search(header)
        if not match or match.group(1) not in wanted:
            continue
        # "\\host\\GPU Process Memory(pid_1_...)\\Dedicated Usage" -> last segment
        counter = header.rsplit("\\", 1)[-1].strip()
        index.append((column, counter))

    matched = len(index)
    dedicated, shared, engine = [], [], []
    for row in rows[1:]:
        per_dedicated = per_shared = per_engine = 0.0
        for column, counter in index:
            if column >= len(row):
                continue
            try:
                value = float(row[column])
            except ValueError:
                continue
            if counter == "Dedicated Usage":
                per_dedicated += value
            elif counter == "Shared Usage":
                per_shared += value
            elif counter == "Utilization Percentage":
                per_engine += value
        dedicated.append(per_dedicated)
        shared.append(per_shared)
        engine.append(per_engine)

    def median(values):
        return round(statistics.median(values), 1) if values else None

    return {
        "matched_instances": matched,
        "samples": len(dedicated),
        "dedicated_mib_median": round(median(dedicated) / 2**20, 1),
        "shared_mib_median": round(median(shared) / 2**20, 1),
        "engine_pct_median": median(engine),
        "engine_pct_max": round(max(engine), 1) if engine else None,
    }


def window_shot(pid, path):
    hwnd = top_window(pid)
    if not hwnd:
        return None
    try:
        import win32gui
        from PIL import ImageGrab

        ImageGrab.grab(bbox=win32gui.GetWindowRect(hwnd)).save(path)
        return list(win32gui.GetWindowRect(hwnd))
    except Exception as exc:  # noqa: BLE001
        return f"error: {exc}"


def sumi(args, out):
    from embedded import EmbeddedEndpoint
    from fixture import OwnedChild
    from gpui_visual_probe import visual_action, wait_for_route

    label = f"sumi-{args.state}" + ("-player" if args.open_player and args.state == "play" else "")
    root = out / label
    data = root / "data"
    data.mkdir(parents=True, exist_ok=False)
    (data / "preferences.json").write_text(
        json.dumps({"color_mode": "Light", "locale": "zh-CN", "theme_source": "Cover"}),
        encoding="utf-8",
    )
    env = {"SUMI_DATA_DIR": str(data.resolve()), "NO_PROXY": "", "no_proxy": ""}
    for name in ("HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"):
        env[name] = BLOCKED_PROXY
    probe = root / "probe"
    probe_args = ["--native-probe", str(probe)]
    if not args.foreground:
        probe_args.append("--probe-no-activate")
    spawned_at = time.monotonic()
    child = OwnedChild(args.binary.resolve(), root / "child", env=env, args=tuple(probe_args))
    endpoint = EmbeddedEndpoint(child, probe)
    result = {"label": label, "app": "sumi", "state": args.state, "pid": child.process.pid}
    samples = []
    try:
        result["startup"] = startup_report(
            child.process.pid, spawned_at, spawned_at + STARTUP_SECONDS
        )
        if args.library_root:
            library = args.library_root
        else:
            library = root / "library"
            library.mkdir(exist_ok=True)
            shutil.copy2(args.track, library / args.track.name)
        scan_started = time.monotonic()
        started = endpoint.command("scan", {"path": str(library)}, timeout=30).get("task", {})
        task_id = started.get("task_id")
        deadline = time.monotonic() + args.scan_timeout
        status = "unknown"
        while time.monotonic() < deadline:
            record = endpoint.command("scan_status", {"task_id": task_id}, timeout=20)
            status = (record.get("task") or {}).get("status", status)
            if status in ("success", "error", "canceled", "timeout"):
                break
            time.sleep(0.5)
        tracks = endpoint.command("catalog", timeout=30).get("tracks", [])
        result["scan"] = {
            "seconds": round(time.monotonic() - scan_started, 1),
            "status": status,
            "tracks": len(tracks),
        }
        if not tracks:
            raise RuntimeError(f"library scan produced no tracks (status {status})")
        visual_action(endpoint, {"kind": "navigate", "route": "library"})
        wait_for_route(endpoint, "library")
        if args.state == "play":
            target = args.track.name.lower() if args.track else None
            pick = next(
                (t for t in tracks if (t.get("file_name") or "").lower() == target), tracks[0]
            )
            media_ids = [pick["media_id"]]
            endpoint.command(
                "queue", {"media_ids": media_ids, "start_media_id": media_ids[0]}, timeout=15
            )
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                if endpoint.state().get("media_id") == media_ids[0]:
                    break
                time.sleep(0.2)
            endpoint.command("play", timeout=10)
        if args.open_player:
            visual_action(endpoint, {"kind": "full_player", "open": True})
        time.sleep(SETTLE)
        gpu_pids = tree_pids(child.process.pid)
        if args.gpu:
            gpu_join = _start_gpu(out / f"{label}-gpu.csv", args.seconds, gpu_pids)
        samples = collect(child.process.pid, args.seconds, INTERVAL)
        if args.gpu:
            result["gpu"] = gpu_join()
        result["state"] = endpoint.state()
        result["shot"] = window_shot(child.process.pid, out / f"{label}.png")
    finally:
        if child.exit is None:
            child.close(lambda: endpoint.command("quit", timeout=10))
        endpoint.close()
    result["summary"] = summarize(samples)
    return label, result


def electron(args, out):
    label = f"electron-{args.state}"
    root = out / label
    root.mkdir(parents=True, exist_ok=False)
    app_bin = args.app_bin
    cmd = [str(app_bin)]
    if args.profile == "fresh":
        cmd.append(f"--user-data-dir={root / 'profile'}")
    if args.state == "play" and args.track:
        cmd.append(str(args.track))
    env = {k: v for k, v in os.environ.items() if k != "ELECTRON_RUN_AS_NODE"}
    spawned_at = time.monotonic()
    proc = subprocess.Popen(cmd, cwd=str(app_bin.parent), env=env)
    result = {
        "label": label,
        "app": "electron",
        "state": args.state,
        "profile": args.profile,
        "pid": proc.pid,
    }
    samples = []
    try:
        result["startup"] = startup_report(proc.pid, spawned_at, spawned_at + 60)
        time.sleep(SETTLE)
        gpu_pids = tree_pids(proc.pid)
        if args.gpu:
            gpu_join = _start_gpu(out / f"{label}-gpu.csv", args.seconds, gpu_pids)
        samples = collect(proc.pid, args.seconds, INTERVAL)
        if args.gpu:
            result["gpu"] = gpu_join()
        result["shot"] = window_shot(proc.pid, out / f"{label}.png")
    finally:
        try:
            for child in psutil.Process(proc.pid).children(recursive=True):
                child.terminate()
        except psutil.Error:
            pass
        proc.terminate()
        try:
            proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            proc.kill()
    result["summary"] = summarize(samples)
    return label, result


def _start_gpu(path, seconds, pids):
    """Start the GPU capture beside the memory window; return a join that reports.

    typeperf runs in its own thread so the 1 s PDH cadence overlaps the 0.5 s
    psutil cadence instead of delaying it.
    """
    import threading

    box = {}

    def run():
        box["result"] = gpu_capture(path, seconds, pids)

    thread = threading.Thread(target=run, daemon=True)
    thread.start()

    def join():
        thread.join(timeout=seconds + 60)
        return box.get("result")

    return join


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", choices=("sumi", "electron"))
    parser.add_argument("state", choices=("idle", "play"))
    parser.add_argument("--track", type=Path, help="audio file used by both sides")
    parser.add_argument("--out", type=Path, required=True, help="fresh output directory")
    parser.add_argument("--binary", type=Path, help="Sumi native-probe executable")
    parser.add_argument("--app-bin", type=Path, help="installed Electron player executable")
    parser.add_argument(
        "--library-root",
        type=Path,
        help="Sumi scans this directory instead of copying --track into a temp library",
    )
    parser.add_argument(
        "--profile",
        choices=("real", "fresh"),
        default="fresh",
        help="electron: real reuses the persisted profile (login + library)",
    )
    parser.add_argument("--gpu", action="store_true", help="sample GPU counters via typeperf")
    parser.add_argument(
        "--open-player",
        action="store_true",
        help="sumi: open the full-screen player before sampling (heaviest page)",
    )
    parser.add_argument("--foreground", action="store_true", help="let the Sumi probe activate")
    parser.add_argument("--seconds", type=float, default=WINDOW)
    parser.add_argument("--scan-timeout", type=float, default=600.0)
    args = parser.parse_args()

    args.out = args.out.resolve()
    args.out.mkdir(parents=True, exist_ok=True)
    if args.state == "play" and not args.track:
        parser.error("--track is required for the play state")
    if args.app == "sumi" and not args.binary:
        parser.error("--binary is required for sumi")
    if args.app == "electron" and not args.app_bin:
        parser.error("--app-bin is required for electron")

    label, result = (sumi if args.app == "sumi" else electron)(args, args.out)
    path = args.out / f"{label}.json"
    path.write_text(json.dumps(result, ensure_ascii=False, default=str, indent=2), encoding="utf-8")
    print(json.dumps({"label": label, "startup": result["startup"], "summary": result["summary"]},
                     ensure_ascii=False))


if __name__ == "__main__":
    main()
