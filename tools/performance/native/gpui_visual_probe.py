"""Capture GPUI client, external-window, and taskbar visual scenarios."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time
import traceback

from project_paths import ROOT, fresh_output, same_project_drive

HERE = Path(__file__).resolve().parent
CATALOG = HERE / "gpui_visual_scenarios.json"
FIXTURE_GENERATOR = ROOT / "apps" / "desktop-gpui" / "scripts" / "make-visual-fixture.py"
ROUTES = {
    "home",
    "daily",
    "library",
    "artists",
    "albums",
    "folders",
    "statistics",
    "liked",
    "favorites",
    "cloud",
    "downloads",
    "media_sources",
    "recent",
    "fixture_artist",
    "fixture_artist_albums",
    "fixture_album",
    "search",
    "online_artist",
    "online_playlist",
    "online_album",
}
PROBE_ROUTES = ROUTES
ACCOUNTS = {"signed-out", "signed-in"}
OPERATIONS = {
    "navigate",
    "settings",
    "account",
    "navigate_and_upload",
    "desktop_lyrics",
    "dynamic_island",
    "taskbar_lyrics",
    "queue",
    "full_player",
    "playlist",
}
SOURCE_FILES = (
    # Include every native implementation and gated adapter. A hand-maintained
    # view list silently omitted moved probe implementations from provenance.
    *sorted(path.relative_to(ROOT) for path in (ROOT / "apps/desktop-gpui/src").rglob("*.rs")),
    Path("crates/sumi-application/src/application/catalog/types.rs"),
    Path("crates/sumi-application/src/application/ncm/native_operations.rs"),
    Path("apps/desktop-gpui/scripts/make-visual-fixture.py"),
    Path("apps/desktop-gpui/scripts/visual-fixtures/night-journal.png"),
    Path("apps/desktop-gpui/scripts/visual-fixtures/coastal-signal.png"),
    Path("apps/desktop-gpui/scripts/visual-fixtures/after-the-rain.png"),
    Path("apps/desktop-gpui/scripts/visual-fixtures/autumn-notes.png"),
    Path("tools/performance/native/embedded.py"),
    Path("tools/performance/native/fixture.py"),
    Path("tools/performance/native/windows.py"),
    Path("tools/performance/native/gpui_visual_probe.py"),
    Path("tools/performance/native/gpui_visual_scenarios.json"),
    Path("tools/performance/native/project_paths.py"),
)


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write_json(path, value):
    temporary = path.with_name(path.name + ".tmp")
    temporary.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    for attempt in range(20):
        try:
            temporary.replace(path)
            return
        except PermissionError:
            if attempt == 19:
                raise
            time.sleep(min(0.05 * (attempt + 1), 0.25))


def load_catalog(path=CATALOG):
    source = same_project_drive(Path(path))
    if not source.is_relative_to(ROOT):
        raise ValueError("scenario catalog must remain inside AudioPlayer")
    value = json.loads(source.read_text(encoding="utf-8"))
    if not isinstance(value, dict) or value.get("schema_version") != 2:
        raise ValueError("visual scenario catalog must use schema_version 2")
    scenarios = value.get("scenarios")
    if not isinstance(scenarios, list) or not scenarios:
        raise ValueError("visual scenario catalog must contain scenarios")

    reference_path = same_project_drive(ROOT / value.get("reference_catalog", ""))
    if not reference_path.is_relative_to(ROOT):
        raise ValueError("reference catalog must remain inside AudioPlayer")
    reference = json.loads(reference_path.read_text(encoding="utf-8"))
    reference_scenarios = reference if isinstance(reference, list) else reference.get("scenarios", [])
    reference_ids = {item["id"] for item in reference_scenarios}
    reference_manifest_name = value.get("reference_manifest")
    if not isinstance(reference_manifest_name, str) or not reference_manifest_name:
        raise ValueError("reference manifest path is required")
    reference_manifest = (ROOT / reference_manifest_name).resolve()
    if not reference_manifest.is_relative_to(ROOT):
        raise ValueError("reference manifest must remain inside AudioPlayer")
    seen = set()
    for scenario in scenarios:
        if not isinstance(scenario, dict):
            raise ValueError("each visual scenario must be an object")
        scenario_id = scenario.get("id")
        if not isinstance(scenario_id, str) or not re.fullmatch(r"[a-z0-9][a-z0-9-]*", scenario_id):
            raise ValueError(f"invalid visual scenario id: {scenario_id!r}")
        if scenario_id in seen:
            raise ValueError(f"duplicate visual scenario id: {scenario_id}")
        seen.add(scenario_id)
        if scenario.get("reference_id") not in reference_ids:
            raise ValueError(f"{scenario_id}: unknown SPlayer-Next reference id")
        accounts = scenario.get("accounts")
        if not isinstance(accounts, list) or not accounts or set(accounts) - ACCOUNTS:
            raise ValueError(f"{scenario_id}: invalid account-state matrix")
        if scenario.get("support", "supported") == "unsupported":
            if not isinstance(scenario.get("reason"), str) or not scenario["reason"]:
                raise ValueError(f"{scenario_id}: unsupported scenes require a reason")
            continue
        operation = scenario.get("operation")
        if operation not in OPERATIONS:
            raise ValueError(f"{scenario_id}: unsupported operation {operation!r}")
        if "fixture_artwork" in scenario:
            action = scenario.get("action")
            if (
                scenario["fixture_artwork"] != "matching_local_tracks"
                or not isinstance(action, dict)
                or action.get("kind") != "search_results_fixture"
                or not isinstance(action.get("artwork_titles"), list)
                or not action["artwork_titles"]
                or not all(isinstance(title, str) and title for title in action["artwork_titles"])
                or len(set(action["artwork_titles"])) != len(action["artwork_titles"])
            ):
                raise ValueError(
                    f"{scenario_id}: matching fixture artwork requires search result titles"
                )
        if operation in {"navigate", "navigate_and_upload"} and scenario.get("route", "cloud") not in ROUTES:
            raise ValueError(f"{scenario_id}: unsupported route {scenario.get('route')!r}")
        if operation == "navigate" and scenario.get("route") not in PROBE_ROUTES:
            raise ValueError(f"{scenario_id}: unsupported native route {scenario.get('route')!r}")
        if operation == "settings":
            category = scenario.get("category")
            if isinstance(category, bool) or not isinstance(category, int) or not 0 <= category < 14:
                raise ValueError(f"{scenario_id}: settings category must be between 0 and 13")
        if "requires_track" in scenario and not isinstance(scenario["requires_track"], bool):
            raise ValueError(f"{scenario_id}: requires_track must be boolean")
    native_only = value.get("native_only", [])
    if not isinstance(native_only, list):
        raise ValueError("native_only must be a list")
    for scenario in native_only:
        if scenario.get("operation") not in {"navigate", "queue", "full_player", "playlist"}:
            raise ValueError(f"{scenario.get('id')}: invalid native-only operation")
        if scenario.get("operation") == "navigate" and scenario.get("route") not in ROUTES:
            raise ValueError(f"{scenario.get('id')}: unsupported native-only route")
    return {
        "scenarios": scenarios,
        "native_only": native_only,
        "reference_catalog": value["reference_catalog"],
        "reference_manifest": value["reference_manifest"],
    }


def selected_scenarios(scenarios, names):
    all_scenarios = scenarios["scenarios"] + scenarios["native_only"]
    by_id = {scenario["id"]: scenario for scenario in all_scenarios}
    if names is None:
        return all_scenarios
    if len(names) != len(set(names)):
        raise ValueError("scenario ids must not be repeated")
    missing = [name for name in names if name not in by_id]
    if missing:
        raise ValueError(f"unknown scenario ids: {', '.join(missing)}")
    return [by_id[name] for name in names]


def freeze_binary(source, destination):
    source = same_project_drive(Path(source))
    if not source.is_file() or not source.is_relative_to(ROOT):
        raise ValueError("binary must be an existing file inside AudioPlayer")
    before = sha256(source)
    shutil.copy2(source, destination)
    after = sha256(source)
    copied = sha256(destination)
    if before != after or before != copied:
        raise RuntimeError("binary changed while it was copied")
    return dict(original_path=str(source), executed_path=str(destination), sha256=copied)


def write_fixture(directory):
    subprocess.run(
        [sys.executable, str(FIXTURE_GENERATOR), str(directory)],
        cwd=ROOT,
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    return sorted(directory.rglob("*.wav"))


def seed_library(endpoint, music, expected_tracks):
    endpoint.command("scan", {"path": str(music)}, timeout=15)
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        catalog = endpoint.command("catalog", timeout=10)
        tracks = catalog.get("tracks", [])
        if len(tracks) >= expected_tracks:
            return tracks
        time.sleep(0.2)
    raise TimeoutError(f"local visual fixture scan produced fewer than {expected_tracks} tracks")


def prepare_track(endpoint, tracks):
    media_ids = [track["media_id"] for track in tracks]
    target = media_ids[0]
    endpoint.command(
        "queue",
        {"media_ids": media_ids, "start_media_id": target},
        timeout=15,
    )
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        state = endpoint.state()
        if state.get("media_id") == target and not state.get("is_loading"):
            endpoint.command("pause", timeout=10)
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                lyrics = endpoint.command("lyrics", timeout=10)
                if any("路灯" in line.get("text", "") for line in lyrics.get("lyrics", [])):
                    return endpoint.state()
                time.sleep(0.1)
            raise TimeoutError("visual fixture did not publish the required lyric line")
        time.sleep(0.1)
    raise TimeoutError("visual fixture track did not become active")


def visual_action(endpoint, action):
    return endpoint.command("visual", {"action": action}, timeout=10)


def inspect_scene(endpoint, route=None):
    action = {"kind": "inspect"}
    if route is not None:
        action["route"] = route
    return visual_action(endpoint, action)


def wait_for_route(endpoint, route, timeout=20):
    deadline = time.monotonic() + timeout
    last_state = None
    while time.monotonic() < deadline:
        last_state = inspect_scene(endpoint, route)
        if last_state.get("route_matches"):
            return last_state
        time.sleep(0.05)
    raise TimeoutError(f"route did not settle before the next UI action: {route}; state={last_state}")


def activate_scene(endpoint, window, scenario, tracks=None):
    operation = scenario["operation"]
    if operation in {"navigate", "navigate_and_upload"}:
        route = scenario.get("route", "cloud")
        visual_action(endpoint, {"kind": "navigate", "route": route})
        wait_for_route(endpoint, route)
        if operation == "navigate_and_upload":
            visual_action(endpoint, {"kind": "cloud_upload", "open": True})
    elif operation in {"settings", "account", "desktop_lyrics", "dynamic_island", "taskbar_lyrics", "queue", "full_player"}:
        visual_action(endpoint, {"kind": "navigate", "route": "home"})
        wait_for_route(endpoint, "home")
        if operation == "settings":
            visual_action(endpoint, {"kind": "settings", "category": scenario["category"]})
        elif operation == "account":
            visual_action(endpoint, {"kind": "account", "open": scenario["open"]})
        elif operation == "desktop_lyrics":
            visual_action(endpoint, {"kind": "desktop_lyrics", "open": True})
        elif operation == "dynamic_island":
            visual_action(endpoint, {"kind": "dynamic_island", "open": True})
        elif operation == "taskbar_lyrics":
            action = {
                "kind": "taskbar_lyrics",
                "open": True,
                "motion_fixture": scenario.get("motion_fixture", True),
            }
            action.update(scenario.get("taskbar_settings", {}))
            visual_action(endpoint, action)
        elif operation == "queue":
            visual_action(endpoint, {"kind": "queue", "open": True})
        elif operation == "full_player":
            visual_action(endpoint, {"kind": "full_player", "open": True})
    elif operation == "playlist":
        endpoint.command("visual_playlist")
        visual_action(endpoint, {"kind": "navigate_playlist"})
    action = scenario.get("action")
    if action is not None:
        action = dict(action)
        if scenario.get("fixture_artwork") == "matching_local_tracks":
            tracks_by_title = {track["title"]: track["media_id"] for track in tracks or []}
            titles = action.pop("artwork_titles")
            missing_titles = [title for title in titles if title not in tracks_by_title]
            if missing_titles:
                raise ValueError(
                    f"{scenario['id']}: local artwork tracks are missing {missing_titles}"
                )
            action["artwork_cache_keys"] = {
                title: tracks_by_title[title] for title in titles
            }
        visual_action(endpoint, action)


def readiness_state(endpoint, window, scenario, account, timeout=20):
    operation = scenario["operation"]
    route = scenario.get("route", "cloud" if operation == "navigate_and_upload" else None)
    if operation == "desktop_lyrics":
        route = "home"
    if operation in {"settings", "account", "dynamic_island", "taskbar_lyrics"} or operation in {"queue", "full_player"}:
        route = "home"
    deadline = time.monotonic() + timeout
    last_state = None
    while time.monotonic() < deadline:
        state = inspect_scene(endpoint, route)
        last_state = state
        ready = state.get("route_matches", False)
        if state.get("content") == "loading":
            ready = False
        if operation == "desktop_lyrics" and state.get("content") is not None:
            ready = ready and state.get("content") != "loading"
        if operation == "settings":
            ready = (
                ready
                and state.get("settings_open") is True
                and state.get("settings_category") == scenario["category"]
            )
        elif operation == "account":
            key = "login_dialog" if account == "signed-out" else "account_menu"
            ready = ready and state.get(key) is True
        elif operation == "navigate_and_upload":
            ready = ready and state.get("cloud_upload_dialog") is True
        elif scenario.get("action", {}).get("kind") == "liked_online":
            ready = ready and state.get("liked_online") is True
        elif operation == "queue":
            ready = ready and state.get("queue", state.get("queue_open")) is True
        elif operation == "full_player":
            ready = ready and state.get("full_player", state.get("full_player_open")) is True
        elif operation == "playlist":
            ready = (
                ready
                and "Playlist(" in state.get("route", "")
                and state.get("content") == "populated"
            )
        elif operation == "desktop_lyrics":
            playback = endpoint.state()
            lyrics = endpoint.command("lyrics", timeout=10)
            state["playback_position"] = playback.get("current_time")
            state["lyrics_ready"] = any(
                "路灯" in line.get("text", "") for line in lyrics.get("lyrics", [])
            )
            ready = (
                ready
                and isinstance(state.get("desktop_lyrics_hwnd"), int)
                and state["lyrics_ready"]
            )
        elif operation == "dynamic_island":
            island = state.get("dynamic_island") or {}
            rows = island.get("projected_rows", [])
            state["lyrics_ready"] = any("路灯" in row for row in rows)
            ready = (
                ready
                and island.get("enabled") is True
                and island.get("visible") is True
                and isinstance(state.get("dynamic_island_hwnd"), int)
                and state["lyrics_ready"]
            )
        elif operation == "taskbar_lyrics":
            taskbar = state.get("taskbar_lyrics") or {}
            ready = (
                ready
                and taskbar.get("status") == "visible"
                and isinstance(taskbar.get("hwnd"), int)
            )
        if ready:
            return state
        time.sleep(0.1)
    raise TimeoutError(
        f"scene did not reach its requested UI state: {scenario['id']}; last state={last_state}"
    )


def wait_for_taskbar_paint(endpoint, window, scenario, account, timeout=5):
    deadline = time.monotonic() + timeout
    last_state = None
    while time.monotonic() < deadline:
        state = readiness_state(endpoint, window, scenario, account, timeout=1)
        last_state = state
        taskbar = state.get("taskbar_lyrics") or {}
        view = taskbar.get("view") or {}
        rows = [row for row in view.get("row_geometry", []) if not row.get("exiting")]
        row_has_fixture_lyric = any("路灯" in row.get("text", "") for row in rows)
        lyrics = endpoint.command("lyrics", timeout=10)
        lyrics_ready = any(
            "路灯" in line.get("text", "") for line in lyrics.get("lyrics", [])
        )
        if (
            taskbar.get("status") == "visible"
            and isinstance(taskbar.get("hwnd"), int)
            and lyrics_ready
            and row_has_fixture_lyric
            and view.get("painted_rows", 0) > 0
            and rows
            and all(float(row.get("opacity", 0)) >= 0.99 for row in rows)
        ):
            return state
        time.sleep(0.1)
    raise TimeoutError(
        f"taskbar lyric window did not finish painting: {scenario['id']}; last state={last_state}"
    )


def capture_stable(window, *, attempts=10, threshold=0.002):
    from PIL import ImageChops

    previous = None
    stable_frames = 0
    image = None
    samples = 0
    while samples < attempts and stable_frames < 3:
        image, _, _ = window.capture()
        samples += 1
        if previous is None:
            stable_frames = 1
        else:
            difference = ImageChops.difference(previous, image).convert("L")
            changed = sum(difference.histogram()[9:])
            stable_frames = stable_frames + 1 if changed / (image.width * image.height) <= threshold else 1
        previous = image
        if stable_frames < 3:
            time.sleep(0.15)
    return image, stable_frames, samples


def close_scene(endpoint, window, scenario):
    operation = scenario["operation"]
    if operation == "settings":
        window.key(27)
    elif operation == "account":
        visual_action(endpoint, {"kind": "account", "open": False})
    elif operation == "navigate_and_upload":
        visual_action(endpoint, {"kind": "cloud_upload", "open": False})
    elif operation == "queue":
        visual_action(endpoint, {"kind": "queue", "open": False})
    elif operation == "full_player":
        visual_action(endpoint, {"kind": "full_player", "open": False})
    elif operation == "desktop_lyrics":
        visual_action(endpoint, {"kind": "desktop_lyrics", "open": False})
    elif operation == "dynamic_island":
        visual_action(endpoint, {"kind": "dynamic_island", "open": False})
    elif operation == "taskbar_lyrics":
        visual_action(
            endpoint,
            {
                "kind": "taskbar_lyrics",
                "open": False,
                "motion_fixture": scenario.get("motion_fixture", True),
            },
        )
    time.sleep(0.25)


def parser():
    root = argparse.ArgumentParser(description=__doc__)
    commands = root.add_subparsers(dest="command", required=True)
    listing = commands.add_parser("list", help="print the visual scenario catalog")
    listing.add_argument("--catalog", type=Path, default=CATALOG)
    capture = commands.add_parser("capture", help="capture the AudioPlayer GPUI pages")
    capture.add_argument("--binary", type=Path, required=True)
    capture.add_argument("--out", type=Path, required=True)
    capture.add_argument("--catalog", type=Path, default=CATALOG)
    capture.add_argument("--scenarios", nargs="+")
    capture.add_argument(
        "--allow-missing-reference-manifest",
        action="store_true",
        help="capture implementation output without claiming paired SPlayer evidence",
    )
    capture.add_argument("--empty-library", action="store_true")
    capture.add_argument("--width", type=int, default=1280)
    capture.add_argument("--height", type=int, default=800)
    capture.add_argument("--settle", type=float, default=1.0)
    return root


def capture(args):
    if args.width < 960 or args.height < 640 or args.settle < 0:
        raise ValueError("viewport must be at least 960x640 and settle must be nonnegative")
    from windows import dpi_aware

    dpi_aware()
    catalog = load_catalog(args.catalog)
    reference_manifest_path = (ROOT / catalog["reference_manifest"]).resolve()
    if not reference_manifest_path.is_relative_to(ROOT):
        raise ValueError("reference manifest must remain inside AudioPlayer")
    if reference_manifest_path.is_file():
        reference_manifest = json.loads(reference_manifest_path.read_text(encoding="utf-8"))
    elif args.allow_missing_reference_manifest:
        reference_manifest = None
    else:
        raise FileNotFoundError(
            f"SPlayer-Next reference manifest is missing: {reference_manifest_path}; "
            "use --allow-missing-reference-manifest for a non-paired implementation capture"
        )
    scenarios = selected_scenarios(catalog, args.scenarios)
    if args.empty_library and any(scenario.get("requires_track") for scenario in scenarios):
        raise ValueError("--empty-library cannot capture scenarios that require a track")
    out = fresh_output(args.out)
    images = out / "screenshots"
    images.mkdir()
    binary_copy = out / "sumi-desktop-gpui.exe"
    binary = freeze_binary(args.binary, binary_copy)
    source_hashes = {str(path): sha256(ROOT / path) for path in SOURCE_FILES}
    reference_data = json.loads((ROOT / catalog["reference_catalog"]).read_text(encoding="utf-8"))
    reference_items = reference_data if isinstance(reference_data, list) else reference_data["scenarios"]
    reference_scenarios = {item["id"]: item for item in reference_items}
    manifest_scenarios = []
    for scenario in scenarios:
        accounts = scenario.get("accounts", ["signed-out"])
        for account in accounts:
            reference_id = scenario.get("reference_id")
            reference = reference_scenarios.get(reference_id, {})
            readiness = reference.get("ready", {}).get(account)
            status = "unsupported" if scenario.get("support") == "unsupported" else "pending"
            item = dict(
                id=scenario["id"],
                account=account,
                status=status,
                reference_id=reference_id,
                reference_readiness=readiness,
            )
            if status == "unsupported":
                item["reason"] = scenario["reason"]
            manifest_scenarios.append(item)
    manifest = dict(
        schema_version=2,
        probe="audioplayer-gpui-visual",
        status="running",
        capture_area="full_native_client_area",
        network_policy={"proxy": "http://127.0.0.1:9", "bypass": "disabled"},
        started_at=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        binary=binary,
        source_sha256=source_hashes,
        reference_catalog={
            "path": str(ROOT / catalog["reference_catalog"]),
            "sha256": sha256(ROOT / catalog["reference_catalog"]),
        },
        reference_manifest=(
            {
                "path": str(reference_manifest_path),
                "sha256": sha256(reference_manifest_path),
                "catalog_sha256": reference_manifest.get("catalog_sha256"),
                "fixture": reference_manifest.get("results", [{}])[0].get("fixture_data"),
            }
            if reference_manifest is not None
            else {"status": "missing", "path": str(reference_manifest_path)}
        ),
        requested_viewport=[args.width, args.height],
        fixture={"status": "pending"},
        scenarios=manifest_scenarios,
        notes=[
            "Screenshots contain the complete native client area at the requested viewport.",
            "Every captured scene is checked against the active GPUI route, account, dialog, or owned overlay window.",
            "Three settled captures with bounded pixel changes are required for stable_frames=3.",
            "SPlayer-Next-only surfaces remain explicit unsupported entries and do not produce fabricated screenshots.",
            *(
                []
                if reference_manifest is not None
                else ["No SPlayer-Next capture manifest was available; this run is implementation-only, not paired visual evidence."]
            ),
            "The application uses a fresh data directory and local generated media. Provider requests use an unreachable loopback proxy with bypass disabled.",
        ],
    )
    write_json(out / "manifest.json", manifest)

    from embedded import start_embedded
    from capture import sha256 as fixture_sha256
    from windows import NativeWindow, VisibleWindowRegion

    app = endpoint = window = None
    app_directory = out / "app"
    fixture_directory = out / "fixture"
    try:
        fixture_directory.mkdir()
        music = fixture_directory / "AudioPlayer Fixture"
        fixture_files = [] if args.empty_library else write_fixture(music)
        manifest["fixture"] = dict(
            status="empty" if args.empty_library else "generated",
            track_count=len(fixture_files),
            artist_count=0 if args.empty_library else 3,
            album_count=0 if args.empty_library else 4,
            files={path.name: fixture_sha256(path) for path in fixture_files},
        )
        write_json(out / "manifest.json", manifest)

        app, endpoint = start_embedded(binary_copy, app_directory, no_activate=True, offline_network=True)
        window = NativeWindow(app.process, args.width, args.height, background=True)
        manifest["window"] = window.metadata()

        if args.empty_library:
            tracks = []
            manifest["fixture"].update(status="ready", indexed_tracks=0)
        else:
            try:
                tracks = seed_library(endpoint, music, len(fixture_files))
                manifest["fixture"].update(status="ready", indexed_tracks=len(tracks))
            except Exception as error:
                manifest["fixture"].update(status="failed", error=f"{type(error).__name__}: {error}")
                raise
        manifest["fixture"]["playback"] = "not_started"
        result_positions = {
            (item["id"], item["account"]): index
            for index, item in enumerate(manifest["scenarios"])
        }
        for account in ("signed-out", "signed-in"):
            if not any(
                scenario.get("accounts", ["signed-out"]) == [account]
                or account in scenario.get("accounts", ["signed-out"])
                for scenario in scenarios
            ):
                continue
            endpoint.command("visual_account", {"signed_in": account == "signed-in"}, timeout=20)
            account_deadline = time.monotonic() + 20
            while time.monotonic() < account_deadline:
                account_state = inspect_scene(endpoint, "home")
                if account_state.get("account_id") == (None if account == "signed-out" else 7):
                    break
                time.sleep(0.1)
            else:
                raise TimeoutError(f"application did not settle into {account} state")
            for scenario in scenarios:
                if scenario.get("accounts", ["signed-out"]) != [account] and account not in scenario.get("accounts", ["signed-out"]):
                    continue
                if scenario.get("support") == "unsupported":
                    continue
                key = (scenario["id"], account)
                index = result_positions[key]
                result = manifest["scenarios"][index]
                try:
                    if scenario.get("requires_track"):
                        playback = prepare_track(endpoint, tracks)
                        manifest["fixture"]["playback"] = "paused_local_track"
                        result["playback_state"] = playback
                    activate_scene(endpoint, window, scenario, tracks)
                    state = readiness_state(endpoint, window, scenario, account)
                    capture_window = window
                    if scenario["operation"] == "desktop_lyrics":
                        capture_window = NativeWindow.from_owned_handle(
                            app.process, state["desktop_lyrics_hwnd"]
                        )
                    elif scenario["operation"] == "dynamic_island":
                        capture_window = NativeWindow.from_owned_handle(
                            app.process, state["dynamic_island_hwnd"]
                        )
                    elif scenario["operation"] == "taskbar_lyrics":
                        capture_window = VisibleWindowRegion.from_owned_handle(
                            app.process, state["taskbar_lyrics"]["hwnd"]
                        )
                    time.sleep(max(args.settle, 0.6))
                    if scenario["operation"] == "taskbar_lyrics":
                        state = wait_for_taskbar_paint(endpoint, window, scenario, account)
                        capture_window = VisibleWindowRegion.from_owned_handle(
                            app.process, state["taskbar_lyrics"]["hwnd"]
                        )
                    image, stable_frames, samples = capture_stable(capture_window)
                    filename = f"{scenario['id']}--{account}.png"
                    path = images / filename
                    image.save(path)
                    result.update(
                        status="captured" if stable_frames >= 3 else "unstable",
                        operation=scenario["operation"],
                        screenshot=str(path.relative_to(out)),
                        sha256=sha256(path),
                        dimensions=list(image.size),
                        stable_frames=stable_frames,
                        stability_samples=samples,
                        readiness={
                            "route": state.get("route"),
                            "route_matches": state.get("route_matches"),
                            "account_id": state.get("account_id"),
                            "content_state": state.get("content"),
                            "playback_position": state.get(
                                "playback_position",
                                state.get("playback_state", {}).get("current_time"),
                            ),
                            "settings_category": state.get("settings_category"),
                            "login_dialog": state.get("login_dialog"),
                            "account_menu": state.get("account_menu"),
                            "cloud_upload_dialog": state.get("cloud_upload_dialog"),
                            "liked_online": state.get("liked_online"),
                            "desktop_lyrics_hwnd": state.get("desktop_lyrics_hwnd"),
                            "dynamic_island_hwnd": state.get("dynamic_island_hwnd"),
                            "dynamic_island": state.get("dynamic_island"),
                            "taskbar_lyrics": state.get("taskbar_lyrics"),
                            "lyrics_ready": state.get("lyrics_ready"),
                            "full_player_open": state.get("full_player", state.get("full_player_open")),
                            "queue_open": state.get("queue", state.get("queue_open")),
                        },
                    )
                    if stable_frames < 3:
                        result["reason"] = "client pixels did not settle within the capture window"
                except Exception as error:
                    result.update(status="failed", error=f"{type(error).__name__}: {error}")
                finally:
                    if app.process.poll() is None:
                        try:
                            close_scene(endpoint, window, scenario)
                        except Exception as error:
                            result["close_error"] = f"{type(error).__name__}: {error}"
                if app.process.poll() is None:
                    try:
                        manifest["window"] = window.metadata()
                    except Exception as error:
                        manifest["window_metadata_error"] = f"{type(error).__name__}: {error}"
                else:
                    for pending in manifest["scenarios"]:
                        if pending["status"] == "pending":
                            pending.update(
                                status="failed",
                                error="owned application exited before the scene could be captured",
                            )
                    break
                write_json(out / "manifest.json", manifest)

        statuses = [scene["status"] for scene in manifest["scenarios"]]
        manifest["counts"] = {
            status: statuses.count(status)
            for status in ("captured", "unsupported", "failed", "unstable")
        }
        manifest["status"] = (
            "complete"
            if all(status in {"captured", "unsupported"} for status in statuses)
            else "partial"
        )
        manifest["finished_at"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    except Exception as error:
        manifest["status"] = "failed"
        manifest["error"] = f"{type(error).__name__}: {error}"
        manifest["traceback"] = traceback.format_exc()
    finally:
        if app is not None:
            try:
                app.close(lambda: endpoint.command("quit", timeout=10))
                manifest["app_exit"] = app.exit
            except Exception as error:
                manifest["app_exit_error"] = f"{type(error).__name__}: {error}"
            if endpoint is not None:
                endpoint.close()
        write_json(out / "manifest.json", manifest)

    print(
        json.dumps(
            {"status": manifest["status"], "out": str(out), "manifest": str(out / "manifest.json")}, indent=2
        )
    )
    return 0 if manifest["status"] == "complete" and manifest.get("app_exit", {}).get("code") == 0 else 2


def main(argv=None):
    args = parser().parse_args(argv)
    if args.command == "list":
        print(json.dumps(load_catalog(args.catalog), indent=2, ensure_ascii=False))
        return 0
    return capture(args)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as error:
        print(f"gpui_visual_probe: {type(error).__name__}: {error}", file=sys.stderr)
        raise SystemExit(1) from error
