"""Collect the cache usage settings page from an owned native or reference install."""

import argparse
import json
import os
from pathlib import Path
import time

import psutil

from capture import sha256, write_json
from fixture import OwnedChild
from embedded import EmbeddedEndpoint
from windows import NativeWindow, dpi_aware, require_isolated_desktop, user


def native(binary, out, env):
    import cv2
    import numpy as np
    from rapidocr_onnxruntime import RapidOCR

    profile = out / "profile"
    profile.mkdir()
    write_json(
        profile / "preferences.json",
        dict(
            close_action="quit",
            remember_close_choice=True,
            global_enabled=False,
            system_media_controls=False,
            color_mode="Light",
        ),
    )
    cache = profile / "cache"
    for filename, size in (
        ("ncm-audio/track.flac", 1024),
        ("qq-audio/song.part", 1024),
        ("online-lyrics/song.json", 512),
        ("pcm.bin", 1536),
    ):
        path = cache / filename
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(bytes(size))
    cv2.setNumThreads(1)
    ocr = RapidOCR(use_angle_cls=False, intra_op_num_threads=2, inter_op_num_threads=1)
    background = os.environ.get("CODEX_ACCEPTANCE_BACKGROUND") == "1"
    probe = out / "probe"
    args = ("--native-probe", str(probe), "--probe-no-activate")
    child = OwnedChild(
        binary,
        out / "child",
        dict(env, SUMI_DATA_DIR=str(profile.resolve())),
        args=args,
    )
    window = None
    try:
        EmbeddedEndpoint(child, probe).close()
        if json.loads((probe / "ready.json").read_text())["no_activate"] is not True:
            raise RuntimeError("native probe did not acknowledge non-activating startup")
        window = NativeWindow(child.process, 1200, 1040, background=background)
        scale = user.GetDpiForWindow(window.hwnd) / 96

        def read(stage, *labels):
            deadline = time.monotonic() + 12
            while True:
                image, *_ = window.capture()
                rows = ocr(np.asarray(image))[0] or []
                points = {
                    normalize_label(text): (
                        round((box[0][0] + box[2][0]) / (2 * scale)),
                        round((box[0][1] + box[2][1]) / (2 * scale)),
                    )
                    for box, text, _ in rows
                }
                if all(label in points for label in labels):
                    image.save(out / f"{stage}.png")
                    return points
                if time.monotonic() >= deadline:
                    image.save(out / f"{stage}-failed.png")
                    raise RuntimeError(f"{stage}: expected {labels}, read {list(points)}")
                time.sleep(0.15)

        read("library", "音乐库为空")
        window.click(999, 32)
        window.click(*read("menu", "全局设置")["全局设置"])
        category = read("settings", "本地与缓存")["本地与缓存"]
        window.click(*category)
        track = cache / "ncm-audio/track.flac"
        stages = {}
        for index, stage in enumerate(("usage", "refresh", "reentry")):
            total = f"合计：{index + 4}.0KB"
            sizes = {"歌曲文件": f"{index + 2}.0KB", "歌词缓存": "512B", "重采样缓存": "1.5KB"}
            rows = read(stage, "缓存目录", "占用情况", total, *sizes, *sizes.values())
            if rows["占用情况"][1] - rows["缓存目录"][1] > 100:
                raise RuntimeError(f"{stage}: cache directory card expanded past one path line")
            for category_name, size in sizes.items():
                left, top = rows[category_name]
                right, baseline = rows[size]
                if right <= left or abs(baseline - top) > 24:
                    raise RuntimeError(f"{stage}: {size} does not belong to row {category_name}")
            stages[stage] = rows
            if stage == "usage":
                track.write_bytes(bytes(2048))
                horizontal, vertical = rows[total]
                window.click(horizontal + 55, vertical)
            if stage == "refresh":
                window.click(*rows["常规设置"])
                read("general", "界面语言")
                track.write_bytes(bytes(3072))
                window.click(*category)
        horizontal, vertical = stages["reentry"]["512B"]
        window.click(horizontal + 45, vertical)
        cancel = read("clear-category", "取消", "确认")
        window.click(*cancel["取消"])
        read("cancelled", "合计：6.0KB")
        if not (cache / "online-lyrics/song.json").is_file():
            raise RuntimeError("cancel removed the lyric fixture")
        window.click(horizontal + 45, vertical)
        window.click(*read("confirm-lyric", "确认")["确认"])
        stages["cleared-lyric"] = read("cleared-lyric", "合计：5.5KB", "0B")
        if (cache / "online-lyrics/song.json").exists() or not track.is_file():
            raise RuntimeError("category clear did not match the selected directory")
        window.click(*read("all-action", "清空全部")["清空全部"])
        cancel_x, cancel_y = read("clear-all", "取消")["取消"]
        # OCR misses the red primary action in the dimmed confirmation dialog.
        window.click(cancel_x + 64, cancel_y)
        stages["cleared-all"] = read("cleared-all", "合计：0B")
        if any(path.is_file() for path in cache.rglob("*")):
            raise RuntimeError("clear all left fixture files on disk")
    finally:

        def quit_window():
            window.key(27)
            time.sleep(0.4)
            window.click(1168, 32)

        child.close(quit_window if window else None)
    if child.exit["terminated_by_harness"] or child.exit["code"] != 0:
        raise RuntimeError(f"native shutdown failed: {child.exit}")
    return dict(stages=stages, dpi=scale * 96, background=background)


def normalize_label(text):
    label = text.replace(" ", "")
    return {"OB": "0B", "合计：OB": "合计：0B"}.get(label, label)


def reference(binary, out, env):
    from playwright.sync_api import sync_playwright

    profile = out / "profile"
    data = profile / "UserData"
    config = data / "app-data/config"
    config.mkdir(parents=True)
    write_json(
        config / "settings.json", {"system": {"onboardingCompleted": True, "agreedAgreementVersion": 3}}
    )
    child = OwnedChild(
        binary,
        out / "child",
        dict(env, PORTABLE_EXECUTABLE_DIR=str(profile), APPDATA=str(profile), LOCALAPPDATA=str(profile)),
        args=(
            f"--user-data-dir={data}",
            "--remote-debugging-port=0",
            "--remote-debugging-address=127.0.0.1",
            "--proxy-server=" + env["HTTP_PROXY"],
            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost",
            "--disable-background-networking",
            "--disable-component-update",
        ),
    )
    try:
        window = NativeWindow(child.process, 1200, 1040)
        deadline = time.monotonic() + 12
        port_file = data / "DevToolsActivePort"
        while not port_file.exists() and child.process.poll() is None and time.monotonic() < deadline:
            time.sleep(0.1)
        port = int(port_file.read_text().splitlines()[0])
        sockets = psutil.Process(child.process.pid).net_connections(kind="tcp")
        if not any(
            sock.status == psutil.CONN_LISTEN and sock.laddr == ("127.0.0.1", port) for sock in sockets
        ):
            raise RuntimeError("reference does not own the loopback debugging port")
        with sync_playwright() as driver:
            browser = driver.chromium.connect_over_cdp(f"http://127.0.0.1:{port}", timeout=8000)
            page = next(
                page
                for page in browser.contexts[0].pages
                if page.url.startswith("file:")
                and "index.html" in page.url
                and "tray" not in page.url.partition("#")[2]
            )
            page.set_default_timeout(8000)
            page.wait_for_function("document.body.innerText.trim().length > 0")
            if page.url.endswith(("/agreement-update", "/onboarding")):
                raise RuntimeError(f"reference fixture opened unexpected route {page.url}")
            page.keyboard.press("Control+,")
            page.get_by_text("本地与缓存", exact=True).first.click()
            usage = page.get_by_text("占用情况", exact=True).first
            song = page.get_by_text("歌曲文件", exact=True)
            song.wait_for()
            usage.evaluate('el => el.scrollIntoView({block:"center"})')
            page.screenshot(path=out / "usage.png", animations="disabled")
            change = page.get_by_text("更改", exact=True).first
            change.click()
            page.get_by_role("heading", name="切换缓存目录？", exact=True).wait_for()
            page.screenshot(path=out / "change-directory.png", animations="disabled")
            page.get_by_text("取消", exact=True).last.click()
            evidence = dict(
                url=page.url,
                asar_sha256=sha256(binary.parent / "resources/app.asar"),
                dpi=user.GetDpiForWindow(window.hwnd),
                viewport=page.evaluate("[innerWidth, innerHeight]"),
                labels=[usage.inner_text(), song.inner_text()],
            )
            child.close(lambda: page.evaluate("window.api.window.quit()"))
            if child.exit["terminated_by_harness"] or child.exit["code"] != 0:
                raise RuntimeError(f"reference shutdown failed: {child.exit}")
            return evidence
    finally:
        child.close()


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("side", choices=("native", "reference"))
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args(argv)
    if args.side != "native" or os.environ.get("CODEX_ACCEPTANCE_BACKGROUND") != "1":
        require_isolated_desktop()
    dpi_aware()
    binary = args.binary.resolve(strict=True)
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    proxy = "http://127.0.0.1:9"
    env = dict(HTTP_PROXY=proxy, HTTPS_PROXY=proxy, ALL_PROXY=proxy, NO_PROXY="localhost,127.0.0.1")
    digest = sha256(binary)
    collect = native if args.side == "native" else reference
    evidence = collect(binary, out, env)
    write_json(out / "evidence.json", dict(binary=str(binary), sha256=digest, **evidence))


if __name__ == "__main__":
    main()
