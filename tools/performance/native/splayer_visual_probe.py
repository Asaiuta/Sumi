"""Capture SPlayer-Next surfaces and record per-scenario coverage."""

import argparse
from collections import Counter
from contextlib import contextmanager
import hashlib
import json
from mimetypes import guess_type
from pathlib import Path
import re
import time
from urllib.parse import unquote, urlsplit

from project_paths import ROOT, fresh_output, same_project_drive

HERE = Path(__file__).resolve().parent
CATALOG = HERE / "splayer_visual_scenarios.json"
VISUAL_FIXTURES = HERE / "splayer_visual_fixtures"
ORIGIN = "http://127.0.0.1:18765"
ACCOUNTS = ("signed-out", "signed-in")
PROXY = "http://127.0.0.1:9"
CONTRIBUTORS = [
    {
        "login": f"visual-fixture-dev-{index:02}",
        "html_url": f"https://example.invalid/visual-fixture-dev-{index:02}",
        "avatar_url": f"{ORIGIN}/__visual_probe/covers/avatar.svg",
        "contributions": 10 - index,
    }
    for index in range(1, 8)
]
OFFLINE_ARGS = (
    f"--proxy-server={PROXY}",
    "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost",
    "--disable-background-networking",
    "--disable-component-update",
)
WINDOWS = {
    "desktop-lyric": "toggleDesktopLyric",
    "dynamic-island": "toggleDynamicIsland",
    "taskbar-lyric": "toggleTaskbarLyric",
}
WINDOW_VIEWPORTS = {
    "desktop-lyric": {"width": 800, "height": 200},
    "dynamic-island": {"width": 420, "height": 60},
    "taskbar-lyric": {"width": 480, "height": 56},
}
ACCOUNT_STATE = """() => {
    const app = document.querySelector('#app')?.__vue_app__;
    return app?.config.globalProperties.$pinia?._s.get('user')?.isLoggedIn ?? null;
}"""
ROUTE_STATE = """() => {
    const route = document.querySelector('#app')?.__vue_app__?.config.globalProperties.$route;
    return route ? {path: route.path, name: route.name ?? null} : null;
}"""
FRAME_STATE = """() => {
    const images = Array.from(document.images);
    for (const image of images) {
        if (image.loading === 'lazy') image.loading = 'eager';
    }
    return {
        shell: !document.querySelector('#app-loading') && Boolean(document.querySelector('#app')?.innerText.trim()),
        images: images.every(image => {
            if (!image.getAttribute('src') && !image.getAttribute('srcset')) return true;
            if (image.getAttribute('src') === '/icons/logo.svg') return true;
            return image.complete && image.naturalWidth > 0;
        }),
        fonts: document.fonts.status === 'loaded',
        fixtureIdle: window.fixtureDataManifest == null ? null : (
            window.fixturePendingCount === 0 && performance.now() - window.fixtureLastSettledAt >= 350
        ),
        fixtureErrors: window.fixtureErrors ?? [],
    };
}"""


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write_manifest(out, manifest):
    temporary = out / "manifest.tmp"
    temporary.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    temporary.replace(out / "manifest.json")


def load_catalog(extra):
    scenes = {}
    for path in (CATALOG, *extra):
        for item in json.loads(same_project_drive(path).read_text(encoding="utf-8")):
            name = item["id"]
            if not re.fullmatch(r"[a-z0-9][a-z0-9-]*", name) or name in scenes:
                raise ValueError(f"invalid or duplicate scenario id: {name}")
            route = item.get("route", "/")
            if not isinstance(route, str) or not route.startswith("/") or route.startswith("//"):
                raise ValueError(f"{name}: route must be an application hash path")
            if set(item.get("accounts", ACCOUNTS)) - set(ACCOUNTS):
                raise ValueError(f"{name}: invalid account state")
            if "window" in item and item["window"] not in WINDOWS:
                raise ValueError(f"{name}: unknown auxiliary window")
            ready = item.get("ready", {})
            if (
                not isinstance(ready, dict)
                or set(ready) - set(item.get("accounts", ACCOUNTS))
                or not all(is_text(value) and value.strip() for value in ready.values())
            ):
                raise ValueError(f"{name}: ready text must match supported account states")
            if item.get("fixture_state", "default") not in ("default", "playback"):
                raise ValueError(f"{name}: unsupported fixture state")
            actions = (
                "click",
                "click-account-button",
                "expect",
                "hover",
                "key",
                "open-settings",
                "scroll",
                "fill",
            )
            for step in item.get("steps", []):
                if len(step) != 1 or next(iter(step)) not in actions:
                    raise ValueError(f"{name}: invalid step {step}")
                action, value = next(iter(step.items()))
                if action == "fill":
                    if not isinstance(value, list) or len(value) != 2 or not all(map(is_text, value)):
                        raise ValueError(f"{name}: fill requires a selector and value")
                elif not is_text(value):
                    raise ValueError(f"{name}: {action} requires a string")
            scenes[name] = item
    return scenes


def is_text(value):
    return isinstance(value, str)


def record_page_error(session, error):
    session["page_errors"].append(
        {
            "message": str(error),
            "stack": getattr(error, "stack", None),
        }
    )


def page_diagnostics(page):
    try:
        return page.evaluate(
            """() => ({
              url: location.href,
              hash: location.hash,
              appLoading: Boolean(document.querySelector('#app-loading')),
              appText: document.body?.innerText?.slice(0, 2400) ?? '',
              vueRoute: (() => { const app = document.querySelector('#app')?.__vue_app__; const route = app?.config.globalProperties.$route; return route ? {path: route.path, name: route.name ?? null} : null; })(),
              fixturePending: window.fixturePendingCount ?? null,
              fixtureQuietMs: performance.now() - (window.fixtureLastSettledAt ?? performance.now()),
              fixtureSeeded: window.fixtureDataManifest ?? null,
              signedIn: (() => { const app = document.querySelector('#app')?.__vue_app__; return app?.config.globalProperties.$pinia?._s.get('user')?.isLoggedIn ?? null; })(),
              fixtureErrors: window.fixtureErrors ?? [],
              images: Array.from(document.images).map(image => ({
                src: image.currentSrc || image.src,
                complete: image.complete,
                width: image.naturalWidth
              })).slice(0, 24),
              fixtureCalls: (window.fixtureCalls ?? []).slice(-24).map(call => ({
                channel: call.channel,
                method: call.args?.[1] ?? call.args?.[0] ?? null
              }))
            })"""
        )
    except Exception as error:
        return {"diagnostic_error": str(error)}


def wait_for_fixture_idle(page, timeout):
    if page.evaluate("() => window.fixturePendingCount") is None:
        return
    page.wait_for_function(
        "quietMs => window.fixturePendingCount === 0 && performance.now() - window.fixtureLastSettledAt >= quietMs",
        arg=350,
        timeout=timeout * 1000,
    )


def run_ready_stage(name, operation):
    try:
        return operation()
    except Exception as error:
        raise RuntimeError(f"{name} did not complete: {error}") from error


def screenshot(page, out, name, required_text, timeout, require_fixture):
    content = None
    if required_text:
        content = page.get_by_text(required_text).and_(page.locator(":visible")).first
        run_ready_stage("required scene content", lambda: content.wait_for(state="visible"))
    if require_fixture and not page.evaluate("() => window.fixtureDataManifest != null"):
        raise RuntimeError("visual fixture is missing")
    page.add_style_tag(
        content=(
            "*, *::before, *::after { animation: none !important; transition: none !important; "
            "scroll-behavior: auto !important; caret-color: transparent !important; }"
        )
    )
    path = out / f"{name}.png"
    previous = None
    stable_samples = 0
    deadline = time.monotonic() + timeout
    pending = []
    while time.monotonic() < deadline:
        png = page.screenshot(animations="disabled", timeout=timeout * 1000)
        state = page.evaluate(FRAME_STATE)
        if state["fixtureErrors"]:
            raise RuntimeError(f"renderer fixture errors: {state['fixtureErrors']}")
        pending = [check for check in ("shell", "images", "fonts", "fixtureIdle") if state[check] is False]
        if content is not None and not content.is_visible():
            pending.append("required scene content")
        if pending:
            stable_samples = 0
            previous = None
        else:
            current = hashlib.sha256(png).hexdigest()
            stable_samples = stable_samples + 1 if current == previous else 1
            previous = current
            if stable_samples == 3:
                geometry = page.evaluate("() => ({viewport: [innerWidth, innerHeight], scale: devicePixelRatio})")
                fixture_data = page.evaluate("() => window.fixtureDataManifest ?? null")
                path.write_bytes(png)
                return dict(
                    file=path.name, sha256=current, url=page.url, fixture_data=fixture_data,
                    stable_frames=stable_samples,
                    readiness={"fixture_idle": state["fixtureIdle"], "required_text": required_text},
                    **geometry,
                )
        page.wait_for_timeout(200)
    raise TimeoutError(f"visual frame did not stabilize after {timeout} seconds; pending: {pending}")


def navigate(page, base, scene):
    route = scene.get("route", "/")
    page.goto(base + "#" + route, wait_until="domcontentloaded")
    run_ready_stage(
        "application shell",
        lambda: page.wait_for_function(
            "!document.querySelector('#app-loading') && document.querySelector('#app')?.innerText.trim()",
        ),
    )
    run_ready_stage(
        "route registration",
        lambda: page.wait_for_function(
            f"expected => ({ROUTE_STATE})()?.path === expected",
            arg=route.partition("?")[0],
        ),
    )
    state = page.evaluate(ROUTE_STATE)
    if not state["name"]:
        raise RuntimeError(f"unmatched application route: {route}")
    return state


def run_step(page, step, mode):
    action, value = next(iter(step.items()))
    if action == "key":
        page.keyboard.press(value)
        return
    if action == "open-settings":
        if mode == "renderer":
            page.evaluate(
                "category => window.fixtureEmit('system:openSettings', {category})", value
            )
        else:
            page.evaluate("category => window.api.system.openSettings(category)", value)
        return
    if action == "click-account-button":
        header = page.locator(".app-drag-region").first
        right_side = header.locator(":scope > div").nth(2)
        right_side.locator("button").first.click()
        return
    if action == "fill":
        selector, text = value
        page.locator(selector).first.fill(text)
        return
    locator = page.locator(value).first
    if action == "expect":
        locator.wait_for(state="visible")
    elif action == "scroll":
        locator.scroll_into_view_if_needed()
    else:
        getattr(locator, action)()


def local_asset(route, renderer, html, bridge, denied):
    url = urlsplit(route.request.url)
    if f"{url.scheme}://{url.netloc}" != ORIGIN:
        if (
            url.scheme == "https"
            and url.netloc == "api.github.com"
            and url.path == "/repos/SPlayer-Dev/SPlayer-Next/contributors"
        ):
            route.fulfill(
                status=200,
                body=json.dumps(CONTRIBUTORS),
                content_type="application/json; charset=utf-8",
                headers={"access-control-allow-origin": ORIGIN},
            )
            return
        denied.add(f"{url.scheme}://{url.netloc}{url.path}")
        route.abort()
        return
    if url.path in ("/", "/index.html"):
        route.fulfill(body=html, content_type="text/html; charset=utf-8")
    elif url.path == "/__splayer_probe_fixture.js":
        route.fulfill(body=bridge, content_type="text/javascript; charset=utf-8")
    elif url.path.startswith("/__visual_probe/covers/"):
        covers = VISUAL_FIXTURES / "covers"
        path = (covers / unquote(url.path.removeprefix("/__visual_probe/covers/"))).resolve()
        if path.parent == covers and path.is_file():
            route.fulfill(path=path, content_type="image/svg+xml")
        else:
            route.fulfill(status=404, body="")
    else:
        path = (renderer / unquote(url.path).lstrip("/")).resolve()
        if path.is_relative_to(renderer) and path.is_file():
            if path.suffix.casefold() == ".html":
                route.fulfill(
                    body=instrument_renderer_html(path.read_text(encoding="utf-8")),
                    content_type="text/html; charset=utf-8",
                )
                return
            mime = "text/javascript" if path.suffix == ".js" else guess_type(path)[0]
            route.fulfill(path=path, content_type=mime)
        else:
            route.fulfill(status=404, body="")


def instrument_renderer_html(source):
    if "<head>" not in source:
        raise ValueError("renderer page has no <head> for the fixture module")
    entry = re.search(
        r'<script\b(?=[^>]*\btype="module")(?=[^>]*\bsrc="([^"]+)")[^>]*></script>',
        source,
    )
    if not entry:
        raise ValueError("renderer page has no module entry script")
    source = source.replace(
        entry.group(0),
        '<script type="module">await window.fixtureSeedReady; await import('
        + json.dumps(entry.group(1))
        + ");</script>",
        1,
    )
    return source.replace(
        "<head>",
        '<head>\n<script type="module" src="/__splayer_probe_fixture.js"></script>',
        1,
    )


@contextmanager
def renderers(driver, args, account, session):
    html = instrument_renderer_html((args.renderer / "index.html").read_text(encoding="utf-8"))
    bridge = args.fixture.read_text(encoding="utf-8")
    adapter = (HERE / "splayer_visual_fixture.js").read_text(encoding="utf-8")
    bridge += "\nconst probeAccount = " + json.dumps(account) + ";\n" + adapter
    denied = set()
    browser = driver.chromium.launch(executable_path=args.browser, headless=True, args=list(OFFLINE_ARGS))
    try:
        context = browser.new_context(
            viewport={"width": args.width, "height": args.height},
            device_scale_factor=args.scale,
            service_workers="block",
        )
        context.route("**/*", lambda route: local_asset(route, args.renderer, html, bridge, denied))
        yield context, ORIGIN + "/", None
    finally:
        browser.close()
        session["blocked_requests"] = sorted(denied)


@contextmanager
def installed(driver, args, account, session, out):
    import psutil

    from fixture import OwnedChild
    from windows import NativeWindow, dpi_aware, require_isolated_desktop, user

    require_isolated_desktop()
    dpi_aware()
    profile = out / "profile"
    data = profile / "UserData"
    config = data / "app-data" / "config"
    config.mkdir(parents=True)
    settings = {"system": {"onboardingCompleted": True, "agreedAgreementVersion": args.agreement_version}}
    (config / "settings.json").write_text(json.dumps(settings), encoding="utf-8")
    env = dict.fromkeys(("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"), PROXY)
    env.update(PORTABLE_EXECUTABLE_DIR=str(profile), APPDATA=str(profile), LOCALAPPDATA=str(profile))
    child = OwnedChild(
        args.binary, out / "child", env,
        args=(f"--user-data-dir={data}", "--remote-debugging-port=0",
              "--remote-debugging-address=127.0.0.1", *OFFLINE_ARGS),
    )
    try:
        window = NativeWindow(child.process, args.width, args.height)
        port_file = data / "DevToolsActivePort"
        deadline = time.monotonic() + 15
        while not port_file.is_file():
            if time.monotonic() >= deadline or child.process.poll() is not None:
                raise RuntimeError("owned Electron debugger did not become available")
            time.sleep(0.1)
        port = int(port_file.read_text(encoding="utf-8").splitlines()[0])
        sockets = psutil.Process(child.process.pid).net_connections(kind="tcp")
        if not any(s.status == psutil.CONN_LISTEN and s.laddr == ("127.0.0.1", port) for s in sockets):
            raise RuntimeError("debugger is not an owned loopback listener")
        browser = driver.chromium.connect_over_cdp(f"http://127.0.0.1:{port}", timeout=8000)
        context = browser.contexts[0]
        page = next(p for p in context.pages if urlsplit(p.url).path.endswith("/renderer/index.html"))
        base = page.url.partition("#")[0]
        try:
            yield page, base, user.GetDpiForWindow(window.hwnd)
        finally:
            child.close(lambda: page.evaluate("window.api.window.quit()"))
    finally:
        child.close()
        session["exit"] = child.exit
    if child.exit["terminated_by_harness"] or child.exit["code"] != 0:
        raise RuntimeError(f"SPlayer-Next shutdown failed: {child.exit}")


def collect(page, base, dpi, scene, account, out, mode, timeout, session):
    if mode == "renderer":
        page.add_init_script(
            "window.__visualProbeFixtureState = "
            + json.dumps(scene.get("fixture_state", "default"))
            + ";"
        )
    if page.url != "about:blank":
        page.reload(wait_until="domcontentloaded")
    state = run_ready_stage("route navigation", lambda: navigate(page, base, scene))
    route = state["path"]
    if route not in ("/onboarding", "/agreement-update"):
        run_ready_stage(
            "account fixture state",
            lambda: page.wait_for_function(
                f"expected => ({ACCOUNT_STATE})() === expected",
                arg=account == "signed-in",
                timeout=timeout * 1000,
            ),
        )
    run_ready_stage("initial fixture requests", lambda: wait_for_fixture_idle(page, timeout))
    for step in scene.get("steps", []):
        run_step(page, step, mode)
    required_text = scene.get("ready", {}).get(account)
    shot_page = page
    if target := scene.get("window"):
        suffix = f"/windows/{target}/index.html"
        method = WINDOWS[target]
        if mode == "renderer":
            shot_page = page.context.new_page()
            shot_page.set_default_timeout(timeout * 1000)
            shot_page.set_default_navigation_timeout(timeout * 1000)
            shot_page.on("pageerror", lambda error: record_page_error(session, error))
            shot_page.add_init_script(
                "window.__visualProbeFixtureState = "
                + json.dumps(scene.get("fixture_state", "default"))
                + ";"
            )
            shot_page.goto(ORIGIN + suffix, wait_until="domcontentloaded")
        else:
            existing = [
                candidate for candidate in page.context.pages if urlsplit(candidate.url).path.endswith(suffix)
            ]
            if existing:
                shot_page = existing[0]
            else:
                with page.context.expect_page() as event:
                    page.evaluate("method => window.api.window[method]()", method)
                shot_page = event.value
                shot_page.wait_for_url(f"**{suffix}*", wait_until="domcontentloaded")
        shot_page.locator("#app").wait_for(state="attached")
        if mode == "renderer":
            shot_page.set_viewport_size(WINDOW_VIEWPORTS[target])
            shot_page.add_style_tag(content="html, body { background: #20313d !important; }")
    try:
        frame = screenshot(shot_page, out, scene["id"], required_text, timeout, mode == "renderer")
    except Exception as error:
        if shot_page is not page and mode == "renderer":
            raise RuntimeError(f"auxiliary renderer capture failed: {error}; diagnostics={page_diagnostics(shot_page)}") from error
        raise
    result = dict(
        route=state,
        dpi=dpi,
        **frame,
    )
    if note := scene.get("note"):
        result["note"] = note
    return result


def blocked(scene, mode, account):
    if account not in scene.get("accounts", ACCOUNTS):
        return "not_applicable", "scenario belongs to a different account state"
    if reason := scene.get("manual"):
        return "manual", reason
    if mode == "installed" and (reason := scene.get("manual_installed")):
        return "unavailable", reason
    if mode == "installed" and scene.get("ready") and scene.get("fixture_only", True):
        return "unavailable", "requires the deterministic visual fixture dataset"
    if mode == "installed" and account == "signed-in":
        return "unavailable", "fresh offline installation has no account session; use renderer or capture-window"
    return None


def capture(args, scenes):
    from playwright.sync_api import sync_playwright

    out = fresh_output(args.out)
    manifest = dict(schema=1, mode=args.mode, catalog_sha256=digest(CATALOG), sessions=[], results=[])
    source = manifest["source"] = {}
    probe = Path(__file__).resolve()
    source["probe"] = {"path": str(probe), "sha256": digest(probe)}
    for key in ("binary", "browser", "fixture"):
        if path := getattr(args, key):
            source[key] = {"path": str(path), "sha256": digest(path)}
    if args.binary:
        source["app_asar_sha256"] = digest(same_project_drive(args.binary.parent / "resources" / "app.asar"))
    if args.renderer:
        source["renderer"] = str(args.renderer)
        source["entry_sha256"] = digest(same_project_drive(args.renderer / "index.html"))
        source["fixture_adapter_sha256"] = digest(HERE / "splayer_visual_fixture.js")
        source["fixture_assets"] = [
            {"path": str(path.relative_to(ROOT)), "sha256": digest(path)}
            for path in sorted(VISUAL_FIXTURES.rglob("*"))
            if path.is_file()
        ]
    manifest["scenario_files"] = [{"path": str(f), "sha256": digest(f)} for f in args.scenario_file]
    accounts = ACCOUNTS if args.account == "both" else (args.account,)
    backend = installed if args.mode == "installed" else renderers
    try:
        with sync_playwright() as driver:
            for account in accounts:
                entries = [dict(id=scene["id"], account=account, status="pending") for scene in scenes]
                manifest["results"].extend(entries)
                runnable = []
                for scene, entry in zip(scenes, entries):
                    if result := blocked(scene, args.mode, account):
                        entry.update(status=result[0], reason=result[1])
                    else:
                        runnable.append((scene, entry))
                if not runnable:
                    continue
                account_out = out / account
                account_out.mkdir()
                session = dict(
                    account=account,
                    data_source="deterministic local fixture" if args.mode == "renderer" else "fresh runtime profile",
                    page_errors=[],
                )
                manifest["sessions"].append(session)
                try:
                    connection = (driver, args, account, session)
                    manager = backend(*connection, account_out) if args.mode == "installed" else backend(*connection)
                    with manager as opened:
                        if args.mode == "installed":
                            page, base, dpi = opened
                            pages = [page]
                        else:
                            browser_context, base, dpi = opened
                            pages = []
                        for page in pages:
                            page.set_default_timeout(args.timeout * 1000)
                            page.set_default_navigation_timeout(args.timeout * 1000)
                            page.on("pageerror", lambda error: record_page_error(session, error))
                        for scene, entry in runnable:
                            try:
                                if args.mode == "renderer":
                                    page = browser_context.new_page()
                                    page.set_default_timeout(args.timeout * 1000)
                                    page.set_default_navigation_timeout(args.timeout * 1000)
                                    page.on("pageerror", lambda error: record_page_error(session, error))
                                    pages.append(page)
                                entry.update(
                                    collect(
                                        page,
                                        base,
                                        dpi,
                                        scene,
                                        account,
                                        account_out,
                                        args.mode,
                                        args.timeout,
                                        session,
                                    )
                                )
                                entry["file"] = f"{account}/{entry['file']}"
                                entry["status"] = "captured"
                            except Exception as error:
                                entry.update(status="failed", reason=f"{type(error).__name__}: {error}")
                                if args.mode == "renderer":
                                    entry["diagnostics"] = page_diagnostics(page)
                            finally:
                                if args.mode == "renderer":
                                    for owned_page in browser_context.pages:
                                        if not owned_page.is_closed():
                                            owned_page.close()
                            write_manifest(out, manifest)
                except Exception as error:
                    session["error"] = f"{type(error).__name__}: {error}"
                    for _, entry in runnable:
                        if entry["status"] == "pending":
                            entry.update(status="failed", reason=session["error"])
    finally:
        manifest["counts"] = dict(Counter(entry["status"] for entry in manifest["results"]))
        write_manifest(out, manifest)
    print(json.dumps(manifest["counts"], sort_keys=True))
    if manifest["counts"].get("failed") or any("error" in session for session in manifest["sessions"]):
        return 1
    return 0 if manifest["counts"].get("captured") else 2


def capture_window(args):
    from types import SimpleNamespace

    import psutil
    import win32gui
    import win32process

    from windows import NativeWindow, dpi_aware, user

    dpi_aware()
    hwnd = args.hwnd
    pid = win32process.GetWindowThreadProcessId(hwnd)[1]
    process = psutil.Process(pid)
    executable = same_project_drive(Path(process.exe()))
    if executable != args.binary or not win32gui.IsWindowVisible(hwnd) or win32gui.IsIconic(hwnd):
        raise ValueError("choose a visible, non-minimized window of the specified SPlayer-Next binary")
    out = fresh_output(args.out)
    image, _, _ = NativeWindow.capture(SimpleNamespace(hwnd=hwnd))
    if win32process.GetWindowThreadProcessId(hwnd)[1] != pid or not process.is_running():
        raise RuntimeError("window ownership changed during capture")
    path = out / "window.png"
    image.save(path)
    write_manifest(out, dict(schema=1, mode="manual-window", account=args.account,
                             account_evidence="operator supplied", pid=pid, hwnd=hwnd,
                             binary=str(executable), binary_sha256=digest(executable),
                             dpi=user.GetDpiForWindow(hwnd), viewport=list(image.size),
                             file=path.name, sha256=digest(path)))
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    listing = commands.add_parser("list", help="show scenario ids and requirements without starting an app")
    runner = commands.add_parser("capture", help="run all scenarios or selected --scenario ids")
    for command in (listing, runner):
        command.add_argument("--scenario-file", type=Path, action="append", default=[])
    runner.add_argument("--mode", choices=("renderer", "installed"), required=True)
    runner.add_argument("--account", choices=("both", *ACCOUNTS))
    runner.add_argument("--scenario", action="append", default=[])
    runner.add_argument("--out", type=Path, required=True)
    for name in ("binary", "renderer", "browser", "fixture"):
        runner.add_argument(f"--{name}", type=Path)
    runner.add_argument("--width", type=int, default=1280)
    runner.add_argument("--height", type=int, default=800)
    runner.add_argument("--scale", type=float, choices=(1.0, 1.25, 1.5, 2.0), default=1.0)
    runner.add_argument("--timeout", type=int, default=8, help="seconds per browser operation")
    runner.add_argument("--agreement-version", type=int, default=3)
    manual = commands.add_parser("capture-window", help="capture an explicitly selected Windows client area")
    manual.add_argument("--hwnd", type=lambda value: int(value, 0), required=True)
    manual.add_argument("--binary", type=Path, required=True)
    manual.add_argument("--account", choices=ACCOUNTS, required=True)
    manual.add_argument("--out", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == "capture-window":
            args.binary = same_project_drive(args.binary)
            return capture_window(args)
        args.scenario_file = [same_project_drive(path) for path in args.scenario_file]
        catalog = load_catalog(args.scenario_file)
        if args.command == "list":
            print(json.dumps(list(catalog.values()), ensure_ascii=False, indent=2))
            return 0
        if args.width <= 0 or args.height <= 0 or args.timeout <= 0:
            parser.error("viewport and timeout must be positive")
        required = ("renderer", "browser", "fixture") if args.mode == "renderer" else ("binary",)
        for name in ("binary", "renderer", "browser", "fixture"):
            value = getattr(args, name)
            if name in required and value is None:
                parser.error(f"{args.mode} requires --{name}")
            if name not in required and value is not None:
                parser.error(f"--{name} is not used in {args.mode} mode")
            if value is not None:
                setattr(args, name, same_project_drive(value))
        args.account = args.account or ("both" if args.mode == "renderer" else "signed-out")
        selected = [catalog[name] for name in dict.fromkeys(args.scenario)] if args.scenario else list(catalog.values())
        return capture(args, selected)
    except (ValueError, OSError, KeyError, ImportError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    raise SystemExit(main())
