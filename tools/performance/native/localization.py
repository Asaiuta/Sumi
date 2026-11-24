"""Owned offline native localization capture; all evidence stays in --out."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import time

import cv2
import numpy as np
import psutil
import win32con
import win32gui
from rapidocr_onnxruntime import RapidOCR

from capture import sha256, write_json
from embedded import EmbeddedEndpoint
from fixture import OwnedChild
from windows import NativeWindow, dpi_aware, private_working_set, user


def run(binary, out, mode):
    out.mkdir(parents=True, exist_ok=False)
    profile = out / "profile"
    profile.mkdir()
    write_json(profile / "preferences.json", dict(
        locale="zh-CN", close_action="quit", remember_close_choice=True,
        global_enabled=False, system_media_controls=False, color_mode=mode,
        reduce_motion=True,
    ))
    cv2.setNumThreads(1)
    ocr = RapidOCR(use_angle_cls=False, intra_op_num_threads=2, inter_op_num_threads=1)
    receipt = dict(binary=str(binary), sha256=sha256(binary), stages={}, exits=[])
    fixture_source = Path(__file__).resolve().parents[3] / "apps/desktop-gpui/scripts/make-visual-fixture.py"
    spec = importlib.util.spec_from_file_location("visual_fixture", fixture_source)
    fixture = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(fixture)
    music = out / "music"
    fixture.create(music)
    for launch in range(2):
        stage = out / f"run-{launch}"
        probe = stage / "probe"
        child = OwnedChild(
            binary,
            stage,
            dict(os.environ, SUMI_DATA_DIR=str(profile.resolve())),
            args=("--native-probe", str(probe), "--probe-no-activate"),
        )
        endpoint = window = None
        try:
            endpoint = EmbeddedEndpoint(child, probe)
            endpoint.ROUTES.update({"/quit": "quit", "/counts": "render_counts", "/reset": "reset_render_counts"})
            window = NativeWindow(child.process, 1200, 1000, background=True)
            scale = user.GetDpiForWindow(window.hwnd) / 96
            receipt[f"window_{launch}"] = window.metadata()

            def read(name, *expected, query=None):
                def normalize(text):
                    return text.replace("Al Integration", "AI Integration").replace(" ", "").lower()
                deadline = time.monotonic() + 12
                while True:
                    image, *_ = window.capture()
                    rows = ocr(np.asarray(image))[0] or []
                    points = {text: [round((box[0][0] + box[2][0]) / (2 * scale)),
                                     round((box[0][1] + box[2][1]) / (2 * scale))]
                              for box, text, _ in rows}
                    matches = {}
                    for word in expected:
                        exact = next((position for text, position in points.items() if normalize(word) == normalize(text)), None)
                        matches[word] = exact or next((position for text, position in points.items()
                                                       if normalize(word) in normalize(text)), None)
                    if query:
                        matches["search draft"] = next((position for text, position in points.items()
                            if normalize(query) in normalize(text) and position[0] < 350), None)
                    if all(matches.values()) or time.monotonic() >= deadline:
                        image.save(out / f"{name}.png")
                        receipt["stages"][name] = points
                        write_json(out / "result.json", receipt)
                        if not all(matches.values()):
                            raise RuntimeError(f"{name}: missing {matches}; read {list(points)}")
                        return matches
                    time.sleep(.15)

            if launch:
                read("restart-en", "Library")
                assert json.loads((profile / "preferences.json").read_text())["locale"] == "en-US"
                continue
            read("library-zh", "音乐库为空")
            window.click(999, 32)
            window.click(*read("menu-zh", "全局设置")["全局设置"])
            window.click(*read("settings-initial-zh", "常规设置")["常规设置"])
            rows = read("settings-zh", "界面语言", "简体中文")
            window.click(*rows["简体中文"])
            window.click(*read("language-options", "English")["English"])
            rows = read("settings-en", "Interface Language", "English")
            assert json.loads((profile / "preferences.json").read_text())["locale"] == "en-US"
            window.click(220, 240)
            time.sleep(.3)  # GPUI installs the focused editor's input handler during paint.
            for character in "Language":
                win32gui.PostMessage(window.hwnd, win32con.WM_CHAR, ord(character), 0)
                time.sleep(.04)
            read("settings-search-en", "Interface Language", query="Language")
            # Click the select directly: the search overlay covers the sidebar.
            window.click(960, 230)
            window.click(*read("switch-back-options", "简体中文")["简体中文"])
            read("settings-zh-preserved-query", "界面语言", query="Language")
            window.click(960, 230)
            window.click(*read("switch-forward-options", "English")["English"])
            read("settings-en-preserved-query", "Interface Language", query="Language")
            window.click(220, 240)
            time.sleep(.3)
            window.key(win32con.VK_END)
            for _ in "Language":
                window.key(win32con.VK_BACK)
            window.click(210, 295)
            for label in ("Appearance", "Player", "Lyrics", "External Lyrics", "Hotkey", "Services", "AI Integration", "Media Sources", "Downloads", "Local & Cache"):
                points = read(f"before-{label.lower().replace(' ', '-')}", label)
                # Only sidebar entries have x below 400; record every resulting pane.
                x, y = points[label]
                if x > 400:
                    raise RuntimeError(f"ambiguous sidebar label: {label} at {x},{y}")
                window.click(x, y)
                time.sleep(.35)
                read(f"settings-{label.lower().replace(' ', '-')}")
            screen_x, screen_y = win32gui.ClientToScreen(window.hwnd, (round(260 * scale), round(700 * scale)))
            win32gui.PostMessage(window.hwnd, win32con.WM_MOUSEWHEEL,
                                 (-720 & 65535) << 16, (screen_y << 16) | (screen_x & 65535))
            window.click(*read("settings-about-navigation", "About")["About"])
            time.sleep(.35)
            read("settings-about")
            window.key(27)
            time.sleep(.4)
            read("library-en", "Library")
            endpoint.request("/domain/library/scan", {"path": str(music)})
            deadline = time.monotonic() + 30
            while True:
                tracks = endpoint.request("/domain/library/track_summaries")["tracks"]
                if len(tracks) == 12:
                    break
                if time.monotonic() > deadline:
                    raise TimeoutError("local fixture scan")
                time.sleep(.2)
            read("library-populated-en", "Visual Study")
            # Owned local row menu/editor; never open online matching or account login.
            packed = (round(245 * scale) << 16) | round(470 * scale)
            win32gui.PostMessage(window.hwnd, win32con.WM_MOUSEMOVE, 0, packed)
            win32gui.PostMessage(window.hwnd, win32con.WM_RBUTTONDOWN, 2, packed)
            win32gui.PostMessage(window.hwnd, win32con.WM_RBUTTONUP, 0, packed)
            window.click(*read("local-track-menu-en", "Edit Metadata")["Edit Metadata"])
            read("metadata-editor-en", "Title", "Artist", "Album", "Genre")
            window.key(win32con.VK_ESCAPE)
            time.sleep(.3)
            window.click(594, 142)
            window.click(*read("library-more-en", "Batch manage")["Batch manage"])
            window.click(282, 245)
            read("batch-toolbar-en", "Invert", "Exit")
            window.click(*read("batch-exit-en", "Exit")["Exit"])
            endpoint.request("/domain/library/queue_from_media_ids", {
                "media_ids": [track["media_id"] for track in tracks],
                "start_media_id": tracks[0]["media_id"],
            })
            endpoint.request("/domain/playback/pause")
            endpoint.ROUTES.update({"/open-player": "open_player", "/close-player": "close_player"})
            endpoint.request("/open-player")
            time.sleep(.7)
            read("player-en", "Visual Study")
            endpoint.request("/close-player")
            time.sleep(.5)
            read("player-bar-en", "Visual Study")
            for label in ("Artists", "Albums", "Folders", "Stats", "Liked Songs", "Favorites", "My Cloud", "Media Sources", "Play History"):
                points = read("page-navigation", label)
                window.click(*points[label])
                time.sleep(.5)
                read(f"page-{label.lower().replace(' ', '-')}")
            # Idle captures use paused local fixtures, never upstream requests.
            process = psutil.Process(child.process.pid)
            endpoint.request("/reset")
            start = process.cpu_times()
            started = time.monotonic()
            samples = []
            for _ in range(10):
                memory = process.memory_info()
                samples.append(dict(rss=memory.rss, private=memory.private))
                time.sleep(.5)
            end = process.cpu_times()
            receipt["idle"] = dict(seconds=time.monotonic() - started,
                                   cpu_seconds=end.user + end.system - start.user - start.system,
                                   memory=samples, resident=private_working_set(child.process.pid),
                                   render_counts=endpoint.request("/counts"))
            # The product minimum is 960x640. Reuse the existing owned-window
            # geometry helper and retain its actual DPI/client-size evidence.
            window = NativeWindow(child.process, 960, 640, background=True)
            receipt["narrow_window"] = window.metadata()
            read("narrow-history-en")
            endpoint.request("/open-player")
            time.sleep(.5)
            read("narrow-player-en", "Visual Study")
            endpoint.request("/close-player")
            window.click(759, 32)
            window.click(*read("narrow-menu-en", "Global Settings")["Global Settings"])
            read("narrow-settings-open", "Search settings")
            screen_x, screen_y = win32gui.ClientToScreen(window.hwnd, (round(220 * scale), round(350 * scale)))
            win32gui.PostMessage(window.hwnd, win32con.WM_MOUSEMOVE, 0,
                                 (round(350 * scale) << 16) | round(220 * scale))
            win32gui.PostMessage(window.hwnd, win32con.WM_MOUSEWHEEL,
                                 720 << 16, (screen_y << 16) | (screen_x & 65535))
            window.click(*read("narrow-settings-navigation", "General")["General"])
            read("narrow-settings-en", "Interface Language")
        finally:
            child.close((lambda: endpoint.request("/quit")) if endpoint else None)
            if endpoint:
                endpoint.close()
            receipt["exits"].append(child.exit)
            write_json(out / "result.json", receipt)
        if child.exit["terminated_by_harness"] or child.exit["code"]:
            raise RuntimeError(f"unclean shutdown: {child.exit}")
    if any(exit["terminated_by_harness"] or exit["code"] for exit in receipt["exits"]):
        raise RuntimeError(f"unclean shutdown: {receipt['exits']}")
    receipt["status"] = "passed"
    write_json(out / "result.json", receipt)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--mode", default="Light", choices=("Light", "Dark"))
    args = parser.parse_args()
    dpi_aware()
    run(args.binary.resolve(), args.out.resolve(), args.mode)


if __name__ == "__main__":
    main()
