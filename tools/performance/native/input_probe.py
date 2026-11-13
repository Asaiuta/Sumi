"""Message injection -> client capture feedback. Not physical input-to-photon."""

import time

from PIL import ImageChops

from capture import write_json
from metrics import distribution


def masked_error(image, reference, mask):
    differences = ImageChops.difference(image.convert("L"), reference.convert("L"))
    pixels = [
        value
        for value, selected in zip(differences.get_flattened_data(), mask.get_flattened_data())
        if selected
    ]
    return sum(pixels) / len(pixels) if pixels else float("inf")


def run_input_probe(window, endpoint, directory, trials, full=False):
    directory.mkdir(exist_ok=False)
    meta = window.metadata()
    scale = meta["dpi"] / 96
    width, height = meta["client"][2:]
    # Standard wide layout, central icon only. Background/ripple rings are excluded.
    point = (width / scale / 2, height / scale - (52 if full else 40))
    cx, cy, radius = round(point[0] * scale), round(point[1] * scale), round(11 * scale)
    roi = (cx - radius, cy - radius, cx + radius, cy + radius)
    references = {}
    endpoint.request("/domain/playback/pause", {})
    window.click(*point)  # settle hover and ripple before calibration
    time.sleep(1)
    for playing in (False, True):
        endpoint.request("/domain/playback/" + ("play" if playing else "pause"), {})
        time.sleep(1)
        image, _, _ = window.capture()
        image.save(directory / f"calibration-{playing}.png")
        references[playing] = image.crop(roi).convert("L")
    delta = ImageChops.difference(references[False], references[True])
    mask = delta.point(lambda value: 255 if value >= 40 else 0)
    mask.save(directory / "icon-mask.png")
    selected = sum(value > 0 for value in mask.get_flattened_data())
    if selected < 8:
        result = dict(
            status="invalid",
            reason="play/pause icon calibration has insufficient distinct pixels",
            mask_pixels=selected,
        )
        write_json(directory / "summary.json", result)
        return result
    contrast = masked_error(references[False], references[True], mask)
    bursts = []
    for index in range(5):
        endpoint.request("/domain/playback/pause", {})
        endpoint.request("/domain/playback/seek", {"position": 5.0})
        endpoint.request("/domain/playback/play", {})
        time.sleep(0.8)
        image, _, _ = window.capture()
        image.crop(roi).save(directory / f"burst-{index}.png")
        state = endpoint.state()
        error = masked_error(image.crop(roi), references[True], mask)
        bursts.append(
            dict(
                index=index,
                state_playing=state["is_playing"],
                icon_error=error,
                passed=state["is_playing"] and error <= contrast * 0.25,
            )
        )
    records = []
    for index in range(trials):
        initial = bool(index % 2)
        target = not initial
        endpoint.request("/domain/playback/" + ("play" if initial else "pause"), {})
        time.sleep(0.8)
        before, _, _ = window.capture()
        if masked_error(before.crop(roi), references[initial], mask) > contrast * 0.25:
            records.append(
                dict(index=index, status="invalid", reason="initial icon differs from calibration")
            )
            continue
        start, submitted = window.click(*point)
        captures, observed = [], None
        while (time.perf_counter_ns() - start) < 2_000_000_000:
            image, begin, end = window.capture()
            error = masked_error(image.crop(roi), references[target], mask)
            captures.append(dict(start_qpc_ns=begin, end_qpc_ns=end, target_error=error))
            if error <= contrast * 0.25:
                observed = end
                image.crop(roi).save(directory / f"trial-{index:03}.png")
                break
            time.sleep(0.005)
        state = endpoint.state()
        valid = observed is not None and state["is_playing"] is target
        records.append(
            dict(
                index=index,
                status="collected" if valid else "invalid",
                target_playing=target,
                state_confirmed=state["is_playing"] is target,
                injection_start_qpc_ns=start,
                injection_end_qpc_ns=submitted,
                capture_feedback_ms=(observed - start) / 1e6 if valid else None,
                successful_capture_bracket_ms=[
                    (captures[-1]["start_qpc_ns"] - start) / 1e6,
                    (captures[-1]["end_qpc_ns"] - start) / 1e6,
                ]
                if valid
                else None,
                captures=captures,
            )
        )
    endpoint.request("/domain/playback/pause", {})
    time.sleep(0.8)
    logical_width, logical_height = width / scale, height / scale
    rail_width = min(480, max(360, (logical_width - 32) * 0.35)) - 88 if full else logical_width
    rail_left = (logical_width - rail_width) / 2
    seek_point = (rail_left + rail_width * 0.25, logical_height - (18 if full else 80))
    target_position = endpoint.state()["duration"] * 0.25
    window.click(*seek_point)
    deadline = time.monotonic() + 3
    seek_passed = False
    while time.monotonic() < deadline:
        state = endpoint.state()
        if not state["is_playing"] and abs(state["current_time"] - target_position) < 1:
            seek_passed = True
            break
        time.sleep(0.02)
    window.capture()[0].save(directory / "native-seek.png")
    result = dict(
        status="collected"
        if records
        and all(r["status"] == "collected" for r in records)
        and all(b["passed"] for b in bursts)
        and seek_passed
        else "partial",
        trials=len(records),
        valid_trials=sum(r["status"] == "collected" for r in records),
        message_to_client_capture_ms=distribution(r.get("capture_feedback_ms") for r in records),
        capture_duration_ms=distribution(
            (c["end_qpc_ns"] - c["start_qpc_ns"]) / 1e6 for r in records for c in r.get("captures", [])
        ),
        mask_pixels=selected,
        calibration_contrast=contrast,
        roi=roi,
        records=records,
        rapid_transport=dict(passed=all(b["passed"] for b in bursts), trials=bursts),
        native_seek=dict(
            passed=seek_passed, point=seek_point, target_seconds=target_position, observed_state=state
        ),
        notes=[
            "PostMessage to owned HWND; excludes hardware input stack and display scanout",
            "PrintWindow can force rendering and perturbs timing; not passive input-to-display measurement",
            "Calibration masks central icon pixels; ripple/hover-only changes cannot pass",
            "Application state is confirmed after capture; its polling time is excluded from capture latency",
        ],
    )
    write_json(directory / "summary.json", result)
    return result
