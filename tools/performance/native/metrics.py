"""Portable reductions. Missing evidence is never a zero or a successful gate."""

import csv
import math
import statistics
from collections import defaultdict


def number(value):
    try:
        result = float(value)
        return result if math.isfinite(result) else None
    except (TypeError, ValueError):
        return None


def distribution(values):
    values = sorted(n for value in values if (n := number(value)) is not None)
    if not values:
        return {"status": "unavailable", "count": 0, "reason": "no finite samples"}

    def percentile(p):
        index = (len(values) - 1) * p
        lo, hi = math.floor(index), math.ceil(index)
        return values[lo] + (values[hi] - values[lo]) * (index - lo)

    return dict(
        status="collected",
        count=len(values),
        min=values[0],
        max=values[-1],
        mean=statistics.mean(values),
        p50=percentile(0.5),
        p95=percentile(0.95),
        p99=percentile(0.99),
        stddev=statistics.pstdev(values),
    )


def counter_delta(snapshots, key):
    values = [number(sample.get(key)) for sample in snapshots]
    if len(values) < 2 or any(value is None for value in values):
        return dict(status="unavailable", reason="missing counter or fewer than two snapshots")
    if any(b < a for a, b in zip(values, values[1:])):
        return dict(status="invalid", reason="counter reset during interval", values=values)
    return dict(status="collected", start=values[0], end=values[-1], delta=values[-1] - values[0])


STAMP_COLUMNS = ("CPUStartQPCTime", "CPUStartQPCTimeInMs")
DISPLAYED_COLUMNS = ("DisplayedTime", "MsUntilDisplayed")


def parse_presentmon(path, pid, start_ms=None, end_ms=None, refresh_hz=None, continuous=False):
    """2.6 default schema and 2.x CSV. Keep swapchains and display outcomes separate.

    The QPC timestamp column is QPC milliseconds (runner passes --qpc_time_ms).
    PresentMon 2.6 renamed CPUStartQPCTime to CPUStartQPCTimeInMs, DisplayLatency
    to MsUntilDisplayed and dropped DisplayedTime; both schemas are accepted.
    NA display outcomes mean not displayed only when display tracking was enabled,
    which this runner always does. Blank/garbled values remain unknown.
    """
    with open(path, encoding="utf-8-sig", newline="") as stream:
        reader = csv.DictReader(stream)
        fields = reader.fieldnames or []
        stamp_key = next((key for key in STAMP_COLUMNS if key in fields), None)
        displayed_key = next((key for key in DISPLAYED_COLUMNS if key in fields), None)
        if not {"ProcessID", "SwapChainAddress"} <= set(fields) or stamp_key is None:
            return dict(status="unavailable", reason="unsupported PresentMon CSV schema", columns=fields)
        groups = defaultdict(list)
        excluded = defaultdict(int)
        for row in reader:
            if number(row.get("ProcessID")) != pid:
                excluded["other_pid"] += 1
                continue
            stamp = number(row.get(stamp_key))
            if stamp is None:
                excluded["missing_timestamp"] += 1
                continue
            if (start_ms is not None and stamp < start_ms) or (end_ms is not None and stamp >= end_ms):
                excluded["outside_interval"] += 1
                continue
            groups[row["SwapChainAddress"]].append(row)
    chains = []
    for chain, rows in groups.items():
        rows.sort(key=lambda r: float(r[stamp_key]))
        columns = {
            "present_interval_ms": ("MsBetweenPresents",),
            "cpu_frame_interval_ms": ("CPUFrameTime", "MsBetweenAppStart"),
            "cpu_busy_proxy_ms": ("MsCPUBusy", "CPUBusy"),
            "gpu_execution_ms": ("MsGPUBusy", "GPUBusy"),
            "gpu_elapsed_ms": ("MsGPUTime", "GPUTime"),
            "display_latency_ms": ("DisplayLatency", "MsUntilDisplayed"),
            "displayed_duration_ms": ("DisplayedTime",),
        }
        measures = {}
        for name, aliases in columns.items():
            key = next((key for key in aliases if key in fields), None)
            measures[name] = distribution(row.get(key) for row in rows)
            measures[name]["source_column"] = key
        # Reconstruct display instants rather than treating CPU intervals as displays.
        display_stamps = [
            float(row[stamp_key]) + latency
            for row in rows
            if (latency := number(row.get(measures["display_latency_ms"]["source_column"]))) is not None
            and displayed_key is not None
            and number(row.get(displayed_key)) is not None
        ]
        display_stamps = sorted(set(display_stamps))
        intervals = [b - a for a, b in zip(display_stamps, display_stamps[1:]) if b > a]
        measures["display_change_interval_ms"] = distribution(intervals)
        outcomes = {"displayed": 0, "not_displayed": 0, "unknown": 0}
        for row in rows:
            value = (row.get(displayed_key) or "").strip() if displayed_key else ""
            if value.upper() == "NA":
                outcomes["not_displayed"] += 1
            elif number(value) is not None and number(value) >= 0:
                outcomes["displayed"] += 1
            else:
                outcomes["unknown"] += 1
        known = outcomes["displayed"] + outcomes["not_displayed"]
        outcomes["known_denominator"] = known
        outcomes["not_displayed_fraction"] = outcomes["not_displayed"] / known if known else None
        gap_rule = dict(status="not_applicable", reason="not declared continuous or refresh unavailable")
        if continuous and refresh_hz and intervals:
            budget = 1000 / refresh_hz
            gap_rule = dict(
                status="collected",
                refresh_budget_ms=budget,
                threshold_ms=1.5 * budget,
                denominator=len(intervals),
                intervals_over_1_5_refresh=sum(x > 1.5 * budget for x in intervals),
                note="cadence gaps, not a physical dropped-frame count",
            )
        chains.append(
            dict(
                swapchain=chain,
                rows=len(rows),
                measures=measures,
                display_outcomes=outcomes,
                continuous_cadence=gap_rule,
            )
        )
    return dict(
        status="collected" if chains else "unavailable",
        reason=None if chains else "no matching rows in measurement interval",
        columns=fields,
        schema=dict(stamp=stamp_key, displayed=displayed_key),
        excluded=dict(excluded),
        swapchains=chains,
        notes=[
            "CPU busy is a PresentMon proxy, not instrumented GPUI layout/paint time",
            "NA display outcomes are presents not displayed, not missing monitor refreshes",
            "Tail percentiles are descriptive; check counts and duration before inference",
        ],
    )


AUDIO_COUNTERS = (
    "underrun_count",
    "underrun_silence_frames",
    "dsp_stage_error_count",
    "audio_buffer_output_shortfall_count",
    "audio_buffer_output_shortfall_frames",
    "streaming_output_shortfall_count",
    "streaming_output_shortfall_frames",
    "playback_recovery_count",
    "load_error_count",
    "output_callback_activity_count",
    "output_callback_silenced_inactive_count",
    "output_callback_silenced_loading_count",
    "output_callback_silenced_stream_mismatch_count",
)


def audio_summary(samples, expect_playing=True):
    playback = [sample.get("snapshot", {}).get("playback", {}) for sample in samples]
    deltas = {key: counter_delta(playback, key) for key in AUDIO_COUNTERS}
    progress = deltas["output_callback_activity_count"]
    stream_fields = (
        "stream_play_generation",
        "active_stream_output_sample_rate",
        "active_stream_channels",
        "active_stream_device_id",
    )
    stable_stream = bool(playback) and all(
        playback[0].get(key) is not None and all(p.get(key) == playback[0][key] for p in playback)
        for key in stream_fields
    )
    frame_progress = counter_delta(playback, "position_frames")
    active = (
        len(playback) >= 2
        and stable_stream
        and all(
            p.get("is_playing") is True
            and p.get("active_stream_running") is True
            and p.get("active_stream_matches_current") is True
            and p.get("is_loading") is False
            for p in playback
        )
        and progress.get("delta", 0) > 0
        and frame_progress.get("delta", 0) > 0
        and number(playback[-1].get("current_time_secs")) is not None
        and number(playback[0].get("current_time_secs")) is not None
        and playback[-1]["current_time_secs"] > playback[0]["current_time_secs"]
    )
    paused = len(playback) >= 2 and all(
        p.get("is_playing") is False and p.get("is_loading") is False for p in playback
    )
    workload_verified = active if expect_playing else paused
    complete = all(delta["status"] == "collected" for delta in deltas.values())
    error_counters = (
        "underrun_count",
        "dsp_stage_error_count",
        "audio_buffer_output_shortfall_count",
        "streaming_output_shortfall_count",
        "playback_recovery_count",
        "load_error_count",
    )
    errors = {key: deltas[key]["delta"] for key in error_counters if deltas[key].get("delta", 0) > 0}
    return dict(
        status=("collected" if complete else "partial") if workload_verified else "invalid",
        active_playback_verified=active,
        expected_playing=expect_playing,
        workload_verified=workload_verified,
        stable_stream_identity=stable_stream,
        position_frames=frame_progress,
        snapshots=len(playback),
        counters=deltas,
        health=dict(
            status="errors_observed"
            if errors
            else "no_reported_errors"
            if workload_verified and complete
            else "unverified",
            nonzero_error_deltas=errors,
            note="collection success is not audio-health acceptance; zero counters do not prove absence of audible glitches",
        ),
        callback_execution_and_deadline_histogram=dict(
            status="unavailable", reason="service diagnostics do not expose this histogram"
        ),
        note="silent local PCM through actual output stream; no DAC or acoustic measurement",
    )
