"""Capture time-stamped native route and shared-player transition frames."""

import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
import time
import traceback

import gpui_visual_probe as visual
from project_paths import ROOT, fresh_output

SAMPLE_OFFSETS_MS = (0, 35, 70, 105, 140, 175, 210, 245, 290)
PLAYER_SAMPLE_OFFSETS_MS = (*SAMPLE_OFFSETS_MS, 360, 420, 500, 550)
OUTPUT_ROOT = ROOT / ".tmp"
MOTION_MODES = {
    "shared-zoom": {"seamless_transition": True, "route_transition": "zoom", "reduce_motion": False},
    "zoom-only": {"seamless_transition": False, "route_transition": "zoom", "reduce_motion": False},
    "reduced-motion": {"seamless_transition": True, "route_transition": "zoom", "reduce_motion": True},
    "transitions-off": {"seamless_transition": False, "route_transition": "none", "reduce_motion": False},
}
SCENARIOS = (
    *(f"route-{mode}" for mode in MOTION_MODES),
    *(f"player-{layout}-{mode}" for layout in ("classic", "apple") for mode in MOTION_MODES),
)
SOURCE_FILES = tuple(
    dict.fromkeys(
        (
            *visual.SOURCE_FILES,
            Path("tools/performance/native/transition_capture.py"),
            Path("tools/performance/native/gpui_visual_probe.py"),
        )
    )
)


def utc_now():
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def source_hashes():
    return {str(path): visual.sha256(ROOT / path) for path in SOURCE_FILES}


def expected_motion_preferences(settings):
    preference_fields = {
        "seamless_transition": "seamless_transition",
        "route_transition": "route_transition",
        "reduce_motion": "reduce_motion_preference",
        "player_layout": "player_layout",
    }
    return {preference_fields[key]: settings[key] for key in preference_fields if key in settings}


def write_json(path, value):
    temporary = path.with_name(path.name + ".tmp")
    temporary.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    temporary.replace(path)


def process_snapshot(pid):
    import psutil

    try:
        root = psutil.Process(pid)
        processes = [root, *root.children(recursive=True)]
    except psutil.Error:
        return []
    snapshot = []
    for process in processes:
        try:
            snapshot.append(
                {
                    "pid": process.pid,
                    "parent_pid": process.ppid(),
                    "name": process.name(),
                    "created_at": process.create_time(),
                    "status": process.status(),
                    "is_root": process.pid == pid,
                }
            )
        except psutil.Error as error:
            snapshot.append({"pid": process.pid, "observation_error": type(error).__name__})
    return snapshot


def process_identity_alive(process):
    import psutil

    try:
        current = psutil.Process(process["pid"])
        return abs(current.create_time() - process["created_at"]) < 0.01
    except psutil.Error:
        return False


def changed_pixel_fraction(reference, image):
    from PIL import ImageChops

    if reference.size != image.size:
        return None
    difference = ImageChops.difference(reference, image).convert("L")
    changed = sum(difference.histogram()[1:])
    return changed / (image.width * image.height)


def sleep_until(deadline_ns):
    remaining = deadline_ns - time.monotonic_ns()
    if remaining > 0:
        time.sleep(remaining / 1_000_000_000)


def capture_stable_image(window):
    image, stable_frames, samples = visual.capture_stable(window)
    if stable_frames < 3:
        raise RuntimeError("starting route did not produce three stable PrintWindow captures")
    return image, stable_frames, samples


def capture_transition(
    endpoint,
    window,
    *,
    phase,
    target_route,
    output_dir,
    before_image,
    manifest,
    manifest_path,
    action=None,
    sample_offsets_ms=SAMPLE_OFFSETS_MS,
    expected_full_player=None,
    expected_full_player_motion_duration_ms=None,
    expected_motion_settings=None,
    shared_cover_active_duration_ms=None,
    player_shared_cover_active_duration_ms=None,
    expected_route_scale=None,
):
    action = action or {"kind": "navigate", "route": target_route}
    phase_result = {
        "status": "running",
        "phase": phase,
        "target_route": target_route,
        "action": action,
        "expected_full_player": expected_full_player,
        "expected_full_player_motion_duration_ms": expected_full_player_motion_duration_ms,
        "expected_motion_settings": expected_motion_settings,
        "shared_cover_active_duration_ms": shared_cover_active_duration_ms,
        "player_shared_cover_active_duration_ms": player_shared_cover_active_duration_ms,
        "expected_route_scale": expected_route_scale,
        "requested_offsets_ms": list(sample_offsets_ms),
        "frames": [],
    }
    manifest["phases"].append(phase_result)
    write_json(manifest_path, manifest)
    action_started_utc = utc_now()
    action_started_ns = time.monotonic_ns()
    phase_result["action_started_utc"] = action_started_utc
    phase_result["action_started_monotonic_ns"] = action_started_ns
    write_json(manifest_path, manifest)
    visual.visual_action(endpoint, action)
    acknowledged_utc = utc_now()
    acknowledged_ns = time.monotonic_ns()
    phase_result["action_acknowledged_utc"] = acknowledged_utc
    phase_result["action_acknowledged_monotonic_ns"] = acknowledged_ns
    write_json(manifest_path, manifest)
    sampled_images = []
    offsets_ms = list(sample_offsets_ms)
    shared_capture_limit_ms = (
        1_000 + shared_cover_active_duration_ms + 70 if shared_cover_active_duration_ms else 0
    )
    player_capture_limit_ms = (
        1_000 + player_shared_cover_active_duration_ms + 70 if player_shared_cover_active_duration_ms else 0
    )

    sample_index = 0
    while sample_index < len(offsets_ms):
        offset_ms = offsets_ms[sample_index]
        deadline_ns = acknowledged_ns + offset_ms * 1_000_000
        sleep_until(deadline_ns)
        capture_requested_utc = utc_now()
        capture_requested_ns = time.monotonic_ns()
        image, print_window_started_ns, print_window_finished_ns = window.capture()
        capture_finished_utc = utc_now()
        capture_finished_ns = time.monotonic_ns()
        filename = f"{phase}-{offset_ms:03d}ms.png"
        image_path = output_dir / filename
        sampled_images.append((image_path, image))

        inspect_started_utc = utc_now()
        inspect_started_ns = time.monotonic_ns()
        inspect_error = None
        try:
            route_state = visual.inspect_scene(endpoint, target_route)
        except Exception as error:
            route_state = {}
            inspect_error = f"{type(error).__name__}: {error}"
        inspect_finished_utc = utc_now()
        inspect_finished_ns = time.monotonic_ns()

        phase_result["frames"].append(
            {
                "requested_offset_ms_from_action_ack": offset_ms,
                "action_started_utc": action_started_utc,
                "action_started_monotonic_ns": action_started_ns,
                "action_acknowledged_utc": acknowledged_utc,
                "action_acknowledged_monotonic_ns": acknowledged_ns,
                "capture_requested_utc": capture_requested_utc,
                "capture_requested_monotonic_ns": capture_requested_ns,
                "actual_offset_ms_from_action_ack": round(
                    (capture_requested_ns - acknowledged_ns) / 1_000_000, 3
                ),
                "print_window_started_monotonic_ns": print_window_started_ns,
                "print_window_finished_monotonic_ns": print_window_finished_ns,
                "capture_finished_utc": capture_finished_utc,
                "capture_finished_monotonic_ns": capture_finished_ns,
                "capture_duration_ms": round((capture_finished_ns - capture_requested_ns) / 1_000_000, 3),
                "screenshot": str(image_path.relative_to(ROOT)),
                "dimensions": list(image.size),
                "route_inspect": {
                    "started_utc": inspect_started_utc,
                    "started_monotonic_ns": inspect_started_ns,
                    "finished_utc": inspect_finished_utc,
                    "finished_monotonic_ns": inspect_finished_ns,
                    "duration_ms": round((inspect_finished_ns - inspect_started_ns) / 1_000_000, 3),
                    "requested_route": target_route,
                    "observed_route": route_state.get("route"),
                    "route_matches": route_state.get("route_matches"),
                    "motion_preferences": route_state.get("motion_preferences"),
                    "route_motion": route_state.get("route_motion"),
                    "shared_cover": route_state.get("shared_cover"),
                    "player_shared_cover": route_state.get("player_shared_cover"),
                    "player_shared_cover_active": route_state.get("player_shared_cover_active"),
                    "full_player": route_state.get("full_player"),
                    "full_player_motion": route_state.get("full_player_motion"),
                    "state_matches": bool(route_state.get("route_matches")),
                    "content_state": route_state.get("content"),
                    "error": inspect_error,
                    "state": route_state,
                },
            }
        )
        waiting_or_moving = False
        inspected_shared = route_state.get("shared_cover")
        if shared_cover_active_duration_ms and isinstance(inspected_shared, dict):
            elapsed = inspected_shared.get("elapsed_ms")
            waiting_or_moving = (
                inspected_shared.get("waiting_for_target") is True
                or inspected_shared.get("phase") == "ready"
                or (isinstance(elapsed, (int, float)) and inspected_shared.get("moving") is True)
            )
        inspected_player = route_state.get("player_shared_cover")
        if player_shared_cover_active_duration_ms and isinstance(inspected_player, dict):
            elapsed = inspected_player.get("elapsed_ms")
            waiting_or_moving |= (
                inspected_player.get("waiting_for_target") is True
                or inspected_player.get("phase") == "ready"
                or (isinstance(elapsed, (int, float)) and inspected_player.get("moving") is True)
            )
        capture_limit_ms = max(shared_capture_limit_ms, player_capture_limit_ms, max(sample_offsets_ms))
        if sample_index == len(offsets_ms) - 1 and waiting_or_moving and offset_ms < capture_limit_ms:
            offsets_ms.append(min(offset_ms + 35, capture_limit_ms))
        sample_index += 1

    previous_image = before_image
    for frame, (image_path, image) in zip(phase_result["frames"], sampled_images, strict=True):
        image.save(image_path)
        frame["sha256"] = visual.sha256(image_path)
        frame["changed_pixel_fraction_from_before"] = changed_pixel_fraction(before_image, image)
        frame["changed_pixel_fraction_from_previous_sample"] = changed_pixel_fraction(previous_image, image)
        previous_image = image
        write_json(manifest_path, manifest)

    active_route_frames = 0
    active_shared_frames = 0
    active_player_shared_frames = 0
    active_full_player_frames = 0
    shared_target_wait_ms = None
    player_target_wait_ms = None
    for frame in phase_result["frames"]:
        observed = frame["route_inspect"]
        matches = True
        observed["route_state_matches"] = bool(observed["route_matches"])
        if expected_full_player is not None:
            matches &= observed["full_player"] == expected_full_player
        if expected_full_player_motion_duration_ms is not None:
            motion = observed["full_player_motion"]
            if not isinstance(motion, dict):
                matches = False
            else:
                progress = motion.get("progress")
                elapsed_ms = motion.get("elapsed_ms")
                moving = motion.get("moving") is True
                expected_phase = "Entering" if expected_full_player else "Exiting"
                expected_terminal_phase = "Present" if expected_full_player else "Absent"
                target_progress = 1.0 if expected_full_player else 0.0
                if moving:
                    active_full_player_frames += 1
                    matches &= motion.get("phase") == expected_phase
                    matches &= isinstance(elapsed_ms, (int, float))
                    matches &= isinstance(progress, (int, float)) and 0.0 <= progress <= 1.0
                else:
                    matches &= motion.get("phase") == expected_terminal_phase
                    matches &= isinstance(elapsed_ms, (int, float))
                    matches &= elapsed_ms >= expected_full_player_motion_duration_ms
                    matches &= isinstance(progress, (int, float)) and abs(progress - target_progress) <= 0.001
        if expected_motion_settings is not None:
            preferences = observed["motion_preferences"] or {}
            matches &= all(preferences.get(key) == value for key, value in expected_motion_settings.items())
        if shared_cover_active_duration_ms is not None:
            shared = observed["shared_cover"]
            route_motion = observed["route_motion"] or {}
            route_elapsed_ms = route_motion.get("elapsed_ms")
            if isinstance(shared, dict):
                wait_ms = shared.get("target_wait_elapsed_ms")
                if isinstance(shared.get("elapsed_ms"), (int, float)) and isinstance(wait_ms, (int, float)):
                    shared_target_wait_ms = wait_ms
            waiting = isinstance(shared, dict) and shared.get("waiting_for_target") is True
            ready = isinstance(shared, dict) and shared.get("phase") == "ready"
            elapsed_ms = shared.get("elapsed_ms") if isinstance(shared, dict) else None
            if (
                not isinstance(elapsed_ms, (int, float))
                and isinstance(route_elapsed_ms, (int, float))
                and isinstance(shared_target_wait_ms, (int, float))
            ):
                elapsed_ms = max(0.0, route_elapsed_ms - shared_target_wait_ms)
                observed["shared_cover_elapsed_from_route_ms"] = elapsed_ms
            active = isinstance(elapsed_ms, (int, float)) and elapsed_ms < shared_cover_active_duration_ms
            active_shared_frames += int(active)
            if waiting or ready:
                matches &= elapsed_ms is None and shared.get("moving") is False
            elif shared_cover_active_duration_ms > 0:
                if isinstance(shared, dict):
                    matches &= elapsed_ms is not None
                    matches &= shared.get("moving") is active
                else:
                    matches &= isinstance(elapsed_ms, (int, float)) and not active
            else:
                matches &= shared is None or (elapsed_ms is None and not shared.get("moving"))
        if player_shared_cover_active_duration_ms is not None:
            player_shared = observed["player_shared_cover"]
            full_player_motion = observed["full_player_motion"] or {}
            full_player_elapsed_ms = full_player_motion.get("elapsed_ms")
            if isinstance(player_shared, dict):
                wait_ms = player_shared.get("target_wait_elapsed_ms")
                if isinstance(player_shared.get("elapsed_ms"), (int, float)) and isinstance(
                    wait_ms, (int, float)
                ):
                    player_target_wait_ms = wait_ms
            waiting = isinstance(player_shared, dict) and player_shared.get("waiting_for_target") is True
            ready = isinstance(player_shared, dict) and player_shared.get("phase") == "ready"
            elapsed_ms = player_shared.get("elapsed_ms") if isinstance(player_shared, dict) else None
            if (
                not isinstance(elapsed_ms, (int, float))
                and isinstance(full_player_elapsed_ms, (int, float))
                and isinstance(player_target_wait_ms, (int, float))
            ):
                elapsed_ms = max(0.0, full_player_elapsed_ms - player_target_wait_ms)
                observed["player_shared_cover_elapsed_from_presence_ms"] = elapsed_ms
            active = (
                isinstance(elapsed_ms, (int, float)) and elapsed_ms < player_shared_cover_active_duration_ms
            )
            active_player_shared_frames += int(active)
            if waiting or ready:
                matches &= elapsed_ms is None and player_shared.get("moving") is False
            elif player_shared_cover_active_duration_ms > 0 and isinstance(player_shared, dict):
                matches &= elapsed_ms is not None and player_shared.get("moving") is active
            elif player_shared_cover_active_duration_ms > 0:
                matches &= isinstance(elapsed_ms, (int, float)) and not active
            else:
                matches &= player_shared is None or not player_shared.get("moving")
        if expected_route_scale is not None:
            route_motion = observed["route_motion"] or {}
            scale = route_motion.get("scale", 1.0)
            observed["route_scale"] = scale
            elapsed_ms = route_motion.get("elapsed_ms")
            moving = route_motion.get("moving") is True
            leaving = route_motion.get("leaving") is True
            duration_ms = expected_route_scale.get(
                "leaving_duration_ms" if leaving else "entering_duration_ms"
            )
            if duration_ms is None:
                duration_ms = expected_route_scale.get("duration_ms", 0)
            active_range = expected_route_scale.get(
                "leaving_active_range" if leaving else "entering_active_range",
                expected_route_scale.get("active_range", (1.0, 1.0)),
            )
            if duration_ms > 0 and elapsed_ms is None:
                matches = False
            elif duration_ms > 0 and elapsed_ms < duration_ms:
                low, high = active_range
                active_route_frames += int(moving)
                matches &= moving and low <= scale <= high
            else:
                matches &= not moving
                if duration_ms > 0 and leaving:
                    matches &= abs(scale - 1.02) <= 0.001
                    matches &= abs(route_motion.get("opacity", 1.0)) <= 0.001
                else:
                    matches &= abs(scale - 1.0) <= 0.001
                    matches &= abs(route_motion.get("opacity", 1.0) - 1.0) <= 0.001
        observed["state_matches"] = bool(matches)

    mismatched_offsets = [
        frame["requested_offset_ms_from_action_ack"]
        for frame in phase_result["frames"]
        if not frame["route_inspect"]["state_matches"]
    ]
    if not phase_result["frames"][-1]["route_inspect"]["route_state_matches"]:
        phase_result["status"] = "failed"
        phase_result["error"] = f"final route did not settle for {phase}"
        phase_result["route_state_mismatch_offsets_ms"] = [
            frame["requested_offset_ms_from_action_ack"]
            for frame in phase_result["frames"]
            if not frame["route_inspect"]["route_state_matches"]
        ]
        write_json(manifest_path, manifest)
        raise RuntimeError(phase_result["error"])
    if mismatched_offsets:
        phase_result["status"] = "failed"
        phase_result["state_mismatch_offsets_ms"] = mismatched_offsets
        phase_result["error"] = f"motion state did not match expectations for {phase}"
        write_json(manifest_path, manifest)
        raise RuntimeError(phase_result["error"])
    if expected_full_player_motion_duration_ms and active_full_player_frames == 0:
        phase_result["status"] = "failed"
        phase_result["error"] = f"full-player Presence motion was never observed for {phase}"
        write_json(manifest_path, manifest)
        raise RuntimeError(phase_result["error"])
    route_motion_expected = expected_route_scale is not None and any(
        expected_route_scale.get(key, expected_route_scale.get("duration_ms", 0)) > 0
        for key in ("leaving_duration_ms", "entering_duration_ms", "duration_ms")
    )
    if route_motion_expected and active_route_frames == 0:
        phase_result["status"] = "failed"
        phase_result["error"] = f"route scale motion was never observed for {phase}"
        write_json(manifest_path, manifest)
        raise RuntimeError(phase_result["error"])
    if shared_cover_active_duration_ms and active_shared_frames == 0:
        phase_result["status"] = "failed"
        phase_result["error"] = f"shared cover motion was never observed for {phase}"
        write_json(manifest_path, manifest)
        raise RuntimeError(phase_result["error"])
    if player_shared_cover_active_duration_ms and active_player_shared_frames == 0:
        phase_result["status"] = "failed"
        phase_result["error"] = f"player shared cover motion was never observed for {phase}"
        write_json(manifest_path, manifest)
        raise RuntimeError(phase_result["error"])
    last_inspect = phase_result["frames"][-1]["route_inspect"]
    for duration_ms, field, label in (
        (shared_cover_active_duration_ms, "shared_cover", "shared cover"),
        (player_shared_cover_active_duration_ms, "player_shared_cover", "player shared cover"),
    ):
        if not duration_ms:
            continue
        motion = last_inspect[field]
        elapsed_ms = motion.get("elapsed_ms") if isinstance(motion, dict) else None
        if field == "shared_cover" and not isinstance(elapsed_ms, (int, float)):
            route_motion = last_inspect["route_motion"] or {}
            route_elapsed_ms = route_motion.get("elapsed_ms")
            if isinstance(route_elapsed_ms, (int, float)) and isinstance(shared_target_wait_ms, (int, float)):
                elapsed_ms = max(0.0, route_elapsed_ms - shared_target_wait_ms)
        if field == "player_shared_cover" and not isinstance(elapsed_ms, (int, float)):
            presence = last_inspect["full_player_motion"] or {}
            presence_elapsed_ms = presence.get("elapsed_ms")
            if isinstance(presence_elapsed_ms, (int, float)) and isinstance(
                player_target_wait_ms, (int, float)
            ):
                elapsed_ms = max(0.0, presence_elapsed_ms - player_target_wait_ms)
        if isinstance(motion, dict) and (
            motion.get("waiting_for_target") or motion.get("phase") == "ready" or motion.get("moving")
        ):
            phase_result["status"] = "failed"
            phase_result["error"] = f"{label} motion had not completed for {phase}"
            write_json(manifest_path, manifest)
            raise RuntimeError(phase_result["error"])
        if isinstance(elapsed_ms, (int, float)) and elapsed_ms < duration_ms:
            phase_result["status"] = "failed"
            phase_result["error"] = f"{label} motion elapsed time was incomplete for {phase}"
            write_json(manifest_path, manifest)
            raise RuntimeError(phase_result["error"])
    phase_result["status"] = "captured"
    write_json(manifest_path, manifest)
    return phase_result


def stable_snapshot(endpoint, window, *, out, name, route, expected_full_player=None):
    state = visual.wait_for_route(endpoint, route)
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        content_ready = state.get("content") != "loading"
        player_ready = expected_full_player is None or state.get("full_player") == expected_full_player
        if content_ready and player_ready:
            break
        time.sleep(0.1)
        state = visual.inspect_scene(endpoint, route)
    else:
        raise TimeoutError(f"requested starting state did not settle for {name}")
    if state.get("content") in {"failed", "empty"} and route.startswith("fixture_"):
        raise RuntimeError(f"local collection fixture did not populate for {name}")
    image, stable_frames, samples = capture_stable_image(window)
    path = out / "frames" / f"{name}.png"
    image.save(path)
    return image, {
        "observed_at_utc": utc_now(),
        "observed_at_monotonic_ns": time.monotonic_ns(),
        "route_inspect": state,
        "screenshot": str(path.relative_to(ROOT)),
        "sha256": visual.sha256(path),
        "dimensions": list(image.size),
        "stable_frames": stable_frames,
        "stability_samples": samples,
    }


def capture_route_scenario(endpoint, window, *, scenario_id, settings, out, manifest):
    scenario = {"id": scenario_id, "status": "running", "motion_settings": settings, "snapshots": {}}
    manifest["scenarios"].append(scenario)
    visual.visual_action(endpoint, settings)
    visual.visual_action(endpoint, {"kind": "navigate", "route": "fixture_artist_albums"})
    before_image, snapshot = stable_snapshot(
        endpoint, window, out=out, name=f"{scenario_id}-before", route="fixture_artist_albums"
    )
    scenario["snapshots"]["before"] = snapshot
    reduced = settings["reduce_motion"]
    route_zoom = settings["route_transition"] == "zoom" and not reduced
    expected_settings = expected_motion_preferences(settings)

    def capture_route_phase(phase, target, directory, source_image):
        leaving_duration_ms = 100 if route_zoom else 0
        entering_duration_ms = 150 if route_zoom else 0
        capture_transition(
            endpoint,
            window,
            phase=phase,
            target_route=target,
            output_dir=directory,
            before_image=source_image,
            manifest=manifest,
            manifest_path=out / "manifest.json",
            expected_motion_settings=expected_settings,
            shared_cover_active_duration_ms=(260 if settings["seamless_transition"] and not reduced else 0),
            expected_route_scale={
                "leaving_duration_ms": leaving_duration_ms,
                "entering_duration_ms": entering_duration_ms,
                "leaving_active_range": (1.0, 1.021),
                "entering_active_range": (0.969, 1.001),
            },
        )

    forward_dir = out / "frames" / f"{scenario_id}-forward"
    forward_dir.mkdir()
    capture_route_phase(f"{scenario_id}-forward", "fixture_album", forward_dir, before_image)
    after_image, snapshot = stable_snapshot(
        endpoint, window, out=out, name=f"{scenario_id}-after-forward", route="fixture_album"
    )
    scenario["snapshots"]["after_forward"] = snapshot
    reverse_dir = out / "frames" / f"{scenario_id}-reverse"
    reverse_dir.mkdir()
    capture_route_phase(f"{scenario_id}-reverse", "fixture_artist_albums", reverse_dir, after_image)
    _, snapshot = stable_snapshot(
        endpoint, window, out=out, name=f"{scenario_id}-after-reverse", route="fixture_artist_albums"
    )
    scenario["snapshots"]["after_reverse"] = snapshot
    scenario["status"] = "captured"


def capture_player_scenario(endpoint, window, *, scenario_id, settings, out, manifest):
    scenario = {
        "id": scenario_id,
        "status": "running",
        "motion_settings": settings,
        "shared_cover_entry_duration_ms": 360,
        "shared_cover_exit_duration_ms": 340,
        "full_player_fallback_slide_duration_ms": 500,
        "snapshots": {},
    }
    manifest["scenarios"].append(scenario)
    visual.visual_action(endpoint, {"kind": "full_player", "open": False})
    visual.visual_action(endpoint, settings)
    visual.visual_action(endpoint, {"kind": "navigate", "route": "home"})
    before_image, snapshot = stable_snapshot(
        endpoint, window, out=out, name=f"{scenario_id}-before", route="home", expected_full_player=False
    )
    scenario["snapshots"]["before"] = snapshot
    for direction, open_player in (("open", True), ("close", False)):
        active_duration_ms = (
            (360 if open_player else 340)
            if settings["seamless_transition"] and not settings["reduce_motion"]
            else 0
        )
        images = out / "frames" / f"{scenario_id}-{direction}"
        images.mkdir()
        capture_transition(
            endpoint,
            window,
            phase=f"{scenario_id}-{direction}",
            target_route="home",
            output_dir=images,
            before_image=before_image,
            manifest=manifest,
            manifest_path=out / "manifest.json",
            action={"kind": "full_player", "open": open_player},
            sample_offsets_ms=PLAYER_SAMPLE_OFFSETS_MS,
            expected_full_player=open_player,
            expected_full_player_motion_duration_ms=(
                0 if settings["reduce_motion"] else active_duration_ms or 500
            ),
            expected_motion_settings=expected_motion_preferences(settings),
            player_shared_cover_active_duration_ms=active_duration_ms,
        )
        before_image, snapshot = stable_snapshot(
            endpoint,
            window,
            out=out,
            name=f"{scenario_id}-after-{direction}",
            route="home",
            expected_full_player=open_player,
        )
        scenario["snapshots"][f"after_{direction}"] = snapshot
    scenario["status"] = "captured"


def parser():
    root = argparse.ArgumentParser(description=__doc__)
    capture = root.add_subparsers(dest="command", required=True).add_parser("capture")
    capture.add_argument("--binary", type=Path, required=True)
    capture.add_argument("--out", type=Path, required=True)
    capture.add_argument("--width", type=int, default=1280)
    capture.add_argument("--height", type=int, default=800)
    capture.add_argument("--scenarios", nargs="+", choices=SCENARIOS, default=list(SCENARIOS))
    return root


def capture(args):
    if args.width < 960 or args.height < 640:
        raise ValueError("viewport must be at least 960x640")
    if len(args.scenarios) != len(set(args.scenarios)):
        raise ValueError("scenario ids must not be repeated")
    output = args.out.resolve()
    if not output.is_relative_to(OUTPUT_ROOT.resolve()):
        raise ValueError("transition captures must remain under D:\\AI\\AudioPlayer\\.tmp")
    out = fresh_output(output)
    images = out / "frames"
    images.mkdir()
    binary_copy = out / "sumi-desktop-gpui.exe"
    binary = visual.freeze_binary(args.binary, binary_copy)
    manifest = {
        "schema_version": 1,
        "probe": "audioplayer-gpui-transitions",
        "purpose": "native intermediate-frame evidence for route and player transitions; not performance data",
        "status": "running",
        "started_at_utc": utc_now(),
        "clock": "UTC wall clock, Python monotonic_ns and sampled GPUI motion elapsed time; action acknowledgement offsets describe capture timing only",
        "network_policy": {"proxy": "http://127.0.0.1:9", "bypass": "disabled"},
        "transition": {
            "route_shared_cover_duration_ms": 260,
            "route_sample_offsets_ms": list(SAMPLE_OFFSETS_MS),
            "player_sample_offsets_ms": list(PLAYER_SAMPLE_OFFSETS_MS),
            "route_pair": ["fixture_artist_albums", "fixture_album"],
        },
        "capture_area": "full_native_client_area_via_PrintWindow",
        "requested_viewport": [args.width, args.height],
        "binary": binary,
        "source_sha256": source_hashes(),
        "fixture": {"status": "pending"},
        "requested_scenarios": args.scenarios,
        "scenarios": [],
        "phases": [],
        "notes": [
            "The application runs with a fresh profile and generated local WAV/tag/artwork fixtures.",
            "All provider traffic is blocked by an unreachable loopback proxy with proxy bypass disabled.",
            "Sampling and route-inspection calls perturb the short animation and are retained as capture evidence, not performance measurements.",
            "PNG encoding, hashing and changed-pixel comparisons run after each nine-frame capture sequence.",
            "Each frame records the requested offset and actual capture/inspection clocks; PrintWindow and probe IPC latency can shift actual offsets.",
        ],
    }
    write_json(out / "manifest.json", manifest)

    app = endpoint = window = None
    app_directory = out / "app"
    fixture_directory = out / "fixture"
    try:
        from embedded import start_embedded
        from windows import NativeWindow

        fixture_directory.mkdir()
        music = fixture_directory / "AudioPlayer Fixture"
        fixture_files = visual.write_fixture(music)
        manifest["fixture"] = {
            "status": "generated",
            "track_count": len(fixture_files),
            "files": {str(path.relative_to(out)): visual.sha256(path) for path in fixture_files},
        }
        write_json(out / "manifest.json", manifest)

        app, endpoint = start_embedded(binary_copy, app_directory, no_activate=True, offline_network=True)
        window = NativeWindow(app.process, args.width, args.height, background=True)
        manifest["window"] = window.metadata()
        tracks = visual.seed_library(endpoint, music, len(fixture_files))
        manifest["fixture"].update(status="ready", indexed_tracks=len(tracks))

        if any(scenario.startswith("player-") for scenario in args.scenarios):
            manifest["fixture"]["playback"] = visual.prepare_track(endpoint, tracks)
        for scenario_id in args.scenarios:
            if scenario_id.startswith("route-"):
                settings = {"kind": "motion_settings", **MOTION_MODES[scenario_id.removeprefix("route-")]}
                capture_route_scenario(
                    endpoint, window, scenario_id=scenario_id, settings=settings, out=out, manifest=manifest
                )
            else:
                _, layout, mode = scenario_id.split("-", 2)
                settings = {"kind": "motion_settings", "player_layout": layout, **MOTION_MODES[mode]}
                capture_player_scenario(
                    endpoint, window, scenario_id=scenario_id, settings=settings, out=out, manifest=manifest
                )
            write_json(out / "manifest.json", manifest)
        manifest["status"] = "complete"
    except Exception as error:
        manifest["status"] = "failed"
        manifest["error"] = f"{type(error).__name__}: {error}"
        manifest["traceback"] = traceback.format_exc()
        for scenario in manifest["scenarios"]:
            if scenario["status"] == "running":
                scenario["status"] = "failed"
                scenario["error"] = manifest["error"]
        for phase in manifest["phases"]:
            if phase["status"] == "running":
                phase["status"] = "failed"
                phase["error"] = manifest["error"]
    finally:
        if app is not None:
            manifest["process_tree_before_close"] = process_snapshot(app.process.pid)
            try:
                app.close(lambda: endpoint.command("quit", timeout=10) if endpoint is not None else None)
                manifest["app_exit"] = app.exit
            except Exception as error:
                manifest["app_exit_error"] = f"{type(error).__name__}: {error}"
                manifest["app_exit"] = app.exit
            if endpoint is not None:
                endpoint.close()
            manifest["descendant_pids_still_alive_after_close"] = [
                process["pid"]
                for process in manifest["process_tree_before_close"]
                if not process.get("is_root") and process_identity_alive(process)
            ]
            if manifest["descendant_pids_still_alive_after_close"]:
                manifest["status"] = "failed"
                manifest["process_cleanup_error"] = "owned child processes remained after application exit"
        elif (app_directory / "exit.json").is_file():
            manifest["app_exit"] = json.loads((app_directory / "exit.json").read_text(encoding="utf-8"))
            manifest["process_tree_before_close"] = []
            manifest["descendant_pids_still_alive_after_close"] = []
        if manifest.get("app_exit", {}).get("code") != 0 or manifest.get("app_exit", {}).get(
            "terminated_by_harness"
        ):
            manifest["status"] = "failed"
            manifest.setdefault("process_exit_error", "owned application did not exit normally with code 0")
        manifest["finished_at_utc"] = utc_now()
        write_json(out / "manifest.json", manifest)

    print(
        json.dumps(
            {"status": manifest["status"], "out": str(out), "manifest": str(out / "manifest.json")}, indent=2
        )
    )
    return 0 if manifest["status"] == "complete" and manifest.get("app_exit", {}).get("code") == 0 else 2


def main(argv=None):
    args = parser().parse_args(argv)
    return capture(args)


if __name__ == "__main__":
    raise SystemExit(main())
