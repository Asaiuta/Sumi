"""Reproducible Windows native performance suite. See README.md for metric limits."""

import argparse
import importlib.metadata
import json
import math
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import time
import traceback

from metrics import distribution

SCENARIOS = (
    "paused-library",
    "playing-library",
    "playing-minimized",
    "paused-full",
    "playing-normal-full",
    "playing-timed-full",
)
DSP_FORMAT_RATES = (44100, 48000, 96000)


def positive(value):
    parsed = float(value)
    if not math.isfinite(parsed) or parsed <= 0:
        raise argparse.ArgumentTypeError("must be finite and greater than zero")
    return parsed


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("audio", "dsp-format-matrix"), default="audio")
    parser.add_argument("--binary", type=Path, required=True, help="native GPUI exe; copied before execution")
    parser.add_argument(
        "--library-root",
        type=Path,
        help="optional local library root for an isolated scan; the path is omitted from saved output",
    )
    parser.add_argument(
        "--library-scan-timeout",
        type=positive,
        default=600,
        help="seconds allowed for an optional local library scan",
    )
    parser.add_argument("--presentmon", type=Path, help="official PresentMon 2.6.0 x64 executable")
    parser.add_argument(
        "--out", type=Path, required=True, help="fresh output directory; existing paths refused"
    )
    parser.add_argument("--seconds", type=positive, default=30, help="seconds per scenario/repetition")
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument(
        "--interval", type=positive, default=0.5, help="process/GPU sample seconds; diagnostics >=1s"
    )
    parser.add_argument("--settle", type=positive, default=3)
    parser.add_argument(
        "--input-trials", type=int, default=20, help="0 disables the separate input-capture probe"
    )
    parser.add_argument("--scenarios", nargs="+", choices=SCENARIOS, default=list(SCENARIOS))
    parser.add_argument("--no-gpu", action="store_true", help="disable PDH for an observer-control run")
    parser.add_argument(
        "--enforce-audio-health",
        action="store_true",
        help="exit 3 for positive error deltas or unverifiable real audio health",
    )
    parser.add_argument(
        "--source-manifest",
        type=Path,
        help="optional existing binary build-source manifest; preserved verbatim",
    )
    parser.add_argument(
        "--require",
        nargs="*",
        choices=("frames", "gpu", "input", "audio", "dsp_formats"),
        default=[],
        help="exit 2 when any required collector lacks valid evidence",
    )
    args = parser.parse_args()
    if args.mode == "dsp-format-matrix" and not 0.5 <= args.seconds <= 10:
        parser.error("dsp-format-matrix requires --seconds between 0.5 and 10")
    if args.library_root:
        try:
            args.library_root = args.library_root.resolve(strict=True)
        except OSError:
            parser.error("--library-root must name an accessible local directory")
        if not args.library_root.is_dir():
            parser.error("--library-root must name an accessible local directory")
        if args.mode != "audio":
            parser.error("--library-root is supported only with --mode audio")
    if args.repeat < 1 or args.input_trials < 0 or args.interval < 0.1:
        parser.error("repeat >= 1, input-trials >= 0 and interval >= 0.1 are required")
    for key in ("binary", "presentmon", "source_manifest"):
        value = getattr(args, key)
        if value and not value.is_file():
            parser.error(f"{key} is not a file: {value}")
    if os.name != "nt":
        parser.error("native collection requires 64-bit Windows; metric tests are portable")
    return args


def format_matrix_runs():
    runs = []
    for rate_index, initial_rate in enumerate(DSP_FORMAT_RATES):
        for initial_channels in (1, 2):
            next_rate = DSP_FORMAT_RATES[(rate_index + 1) % len(DSP_FORMAT_RATES)]
            runs.append(
                {
                    "name": f"cold-{initial_rate}-{initial_channels}ch",
                    "steps": (
                        (initial_rate, initial_channels),
                        (next_rate, 3 - initial_channels),
                        (initial_rate, initial_channels),
                    ),
                }
            )
    return runs


def report_arguments(args):
    result = {}
    for key, value in vars(args).items():
        if key == "library_root":
            result[key] = "provided" if value else None
        elif isinstance(value, Path):
            result[key] = str(value)
        else:
            result[key] = value
    return result


def summarize_scan_task(endpoint, root, timeout, process=None):
    started_ns = time.perf_counter_ns()
    process_start_cpu = None
    process_start_rss = None
    process_peak_rss = None
    if process:
        cpu = process.cpu_times()
        process_start_cpu = cpu.user + cpu.system
        process_start_rss = process.memory_info().rss
        process_peak_rss = process_start_rss
    admitted = endpoint.command("scan", {"path": str(root)})
    task_id = admitted.get("task", {}).get("task_id")
    if not isinstance(task_id, int) or task_id <= 0:
        raise RuntimeError("Native scan did not return a task identity")

    deadline = time.monotonic() + timeout
    while True:
        task = endpoint.command("scan_status", {"task_id": task_id}).get("task", {})
        status = task.get("status")
        if status in ("success", "error", "canceled", "timeout"):
            result = task.get("result") or {}
            elapsed_ms = (time.perf_counter_ns() - started_ns) / 1e6
            summary = {
                "status": status,
                "task_id": task_id,
                "scan_to_terminal_ms": elapsed_ms,
                "scanned_files": result.get("scanned_files"),
                "indexed_files": result.get("indexed_files"),
                "removed_files": result.get("removed_files"),
            }
            if process:
                cpu = process.cpu_times()
                rss = process.memory_info().rss
                cpu_seconds = cpu.user + cpu.system - process_start_cpu
                summary["app_process"] = {
                    "cpu_seconds": cpu_seconds,
                    "cpu_percent_one_core": cpu_seconds / (elapsed_ms / 1000) * 100,
                    "rss_start_bytes": process_start_rss,
                    "rss_peak_sampled_bytes": max(process_peak_rss, rss),
                    "rss_end_bytes": rss,
                }
            if status == "success":
                catalog = endpoint.command("catalog")
                summary["catalog_track_count"] = len(catalog.get("tracks", []))
            return summary
        if time.monotonic() >= deadline:
            raise TimeoutError("Native library scan exceeded its configured time limit")
        if process:
            process_peak_rss = max(process_peak_rss, process.memory_info().rss)
        time.sleep(0.1)


def run_optional_library_scan(args, report, binary):
    from embedded import start_embedded
    import psutil

    directory = args.out / "audio" / "library-scan-probe"
    directory.mkdir()
    app, endpoint = None, None
    summary = None
    close_error = None
    try:
        app, endpoint = start_embedded(binary, directory, no_activate=True)
        summary = summarize_scan_task(
            endpoint,
            args.library_root,
            args.library_scan_timeout,
            process=psutil.Process(app.process.pid),
        )
        if summary["status"] != "success":
            raise RuntimeError("Native library scan did not complete successfully")
    except Exception as error:
        # Preserve the failure stage without persisting a path or application error text
        # that may contain a file name from the selected library.
        report["audio"]["library_scan"] = {
            "status": "failed",
            "error_type": type(error).__name__,
            "root_supplied": True,
        }
        raise RuntimeError(
            "Optional native library scan failed; private error details were omitted"
        ) from None
    finally:
        if app:
            try:
                app.close(lambda: endpoint.command("quit"))
                if summary is not None:
                    summary["app_exit"] = {
                        "code": app.exit["code"],
                        "terminated_by_harness": app.exit["terminated_by_harness"],
                    }
            except Exception as error:
                close_error = type(error).__name__
            if endpoint:
                try:
                    endpoint.close()
                except Exception as error:
                    close_error = close_error or type(error).__name__
        elif endpoint:
            try:
                endpoint.close()
            except Exception as error:
                close_error = type(error).__name__
        # This profile's task table, logs and probe exchange include the selected
        # root path. Keep only the aggregate summary in the run report.
        try:
            shutil.rmtree(directory)
        except OSError:
            raise RuntimeError(
                "Temporary private library scan artifacts could not be removed; do not share this run output"
            ) from None
    if close_error:
        report["audio"]["library_scan"] = {
            "status": "failed",
            "error_type": close_error,
            "root_supplied": True,
        }
        raise RuntimeError("Private library scan process did not close cleanly") from None
    if summary["app_exit"]["code"] != 0 or summary["app_exit"]["terminated_by_harness"]:
        report["audio"]["library_scan"] = {
            "status": "failed",
            "error_type": "ProcessExit",
            "root_supplied": True,
        }
        raise RuntimeError("Private library scan process did not close cleanly") from None
    report["audio"]["library_scan"] = {**summary, "root_supplied": True}


def freeze(path, destination):
    from capture import sha256

    source = path.resolve()
    before = sha256(source)
    shutil.copy2(source, destination)
    after, copied = sha256(source), sha256(destination)
    if before != after or before != copied:
        raise RuntimeError(f"binary changed while copying: {source}")
    return dict(original_path=str(source), executed_path=str(destination), sha256=copied)


def audio_commands(endpoint, directory, count):
    from capture import write_json

    records = []
    for cycle in range(count):
        for action in ("pause", "seek", "play"):
            before = endpoint.state()
            target = 5.0 + cycle * 3
            payload = {"position": target} if action == "seek" else {}
            start = time.perf_counter_ns()
            response = endpoint.command(action, payload)
            acknowledged = time.perf_counter_ns()
            polls, valid = [], False
            while time.perf_counter_ns() - start < 5_000_000_000:
                poll_start = time.perf_counter_ns()
                state = endpoint.state()
                stamp = time.perf_counter_ns()
                polls.append(dict(start_qpc_ns=poll_start, end_qpc_ns=stamp, state=state))
                if action == "pause":
                    valid = state["is_playing"] is False
                elif action == "seek":
                    valid = not state["is_playing"] and abs(state["current_time"] - target) <= 0.15
                else:
                    valid = state["is_playing"] and state["current_time"] > before["current_time"] + 0.02
                if valid:
                    break
                time.sleep(0.01)
            records.append(
                dict(
                    cycle=cycle,
                    action=action,
                    status="collected" if valid else "invalid",
                    request_start_qpc_ns=start,
                    response_end_qpc_ns=acknowledged,
                    command_ack_ms=(acknowledged - start) / 1e6,
                    observed_state_ms=(stamp - start) / 1e6 if valid else None,
                    response=response,
                    polls=polls,
                )
            )
    result = dict(
        status="collected" if all(r["status"] == "collected" for r in records) else "invalid",
        actions={
            action: dict(
                command_ack_ms=distribution(r["command_ack_ms"] for r in records if r["action"] == action),
                observed_state_ms=distribution(
                    r["observed_state_ms"] for r in records if r["action"] == action
                ),
            )
            for action in ("pause", "seek", "play")
        },
        records=records,
        notes=[
            "State-observation proxy, not DAC latency or first audible callback",
            "pause: is_playing=false; paused seek: target within 150ms; play: clock advances by >20ms",
            "Observation includes the selected control transport and polling; retain raw brackets",
        ],
    )
    write_json(directory / "transport.json", result)
    return result


def run_audio(args, report, binary, presentmon):
    from capture import measure, sha256, write_json
    from embedded import start_embedded
    from fixture import generate_audio_workload
    from input_probe import run_input_probe
    from windows import NativeWindow

    directory = args.out / "audio"
    directory.mkdir()
    results = report["audio"] = dict(
        workload="real 48kHz mono PCM16; two tracks with plain LRC and 1000-line word-timed YRC",
        architecture="embedded_gpui",
        scenarios=[],
    )
    if args.library_root:
        run_optional_library_scan(args, report, binary)
    app, window, endpoint = None, None, None
    try:
        app, endpoint = start_embedded(binary, directory / "app")
        window = NativeWindow(app.process)
        plain, timed = generate_audio_workload(directory / "music", max(180, math.ceil(args.seconds + 60)))
        results["fixture_sha256"] = {p.name: sha256(p) for p in plain.parent.iterdir()}
        import psutil

        process = psutil.Process(app.process.pid)
        children = [child.pid for child in process.children(recursive=True)]
        listeners = [
            str(conn.laddr) for conn in process.net_connections(kind="inet") if conn.status == "LISTEN"
        ]
        results["embedded_process_check"] = dict(children=children, listeners=listeners)
        if children or listeners:
            raise RuntimeError("Embedded desktop unexpectedly owns children or listeners")
        fixture_scan = summarize_scan_task(endpoint, plain.parent, 30)
        results["fixture_scan"] = fixture_scan
        if fixture_scan["status"] != "success":
            raise RuntimeError("Generated audio fixture scan did not complete successfully")
        library = endpoint.command("catalog")
        if len(library.get("tracks", [])) != 2:
            raise RuntimeError("Generated audio fixture scan did not produce two tracks")
        tracks = {track["file_name"]: track["media_id"] for track in library["tracks"]}
        # Exercise the native catalog refresh action after the scan so the
        # visible rows correspond to the newly indexed fixture.
        window.click(399, 142)
        time.sleep(args.settle)
        window.capture()[0].save(directory / "catalog-ready.png")
        pids = {"ui": app.process.pid}
        results["accounted_pids"] = pids
        full = False
        for scenario in args.scenarios:
            window.minimize(False)
            want_timed = scenario == "playing-timed-full"
            media_id = tracks[timed.name if want_timed else plain.name]
            endpoint.command(
                "queue",
                {"media_ids": list(tracks.values()), "start_media_id": media_id},
            )
            deadline = time.monotonic() + 30
            while True:
                state = endpoint.state()
                if state["media_id"] == media_id and state["is_playing"] and not state.get("is_loading"):
                    break
                if time.monotonic() >= deadline:
                    raise TimeoutError("Selected audio track did not become active")
                time.sleep(0.05)
            lyrics = endpoint.command("lyrics")["lyrics"]
            if not lyrics or bool(lyrics[0].get("words")) != want_timed:
                raise RuntimeError("Actual lyric workload does not match scenario")
            if not state.get("saturation_enabled") or not state.get("dynamic_loudness_enabled"):
                raise RuntimeError("Fresh application DSP defaults differ from the frozen workload")
            want_full = scenario.endswith("full")
            if full != want_full:
                if want_full:
                    meta = window.metadata()
                    window.click(40, meta["client"][3] / (meta["dpi"] / 96) - 40)
                else:
                    window.key(27)
                full = want_full
            for repetition in range(args.repeat):
                window.minimize(False)
                endpoint.command("pause")
                endpoint.command("seek", {"position": 0.0})
                if scenario.startswith("playing"):
                    endpoint.command("play")
                time.sleep(args.settle)
                window.capture()[0].save(directory / f"{scenario}-{repetition + 1}.png")
                if scenario == "playing-minimized":
                    window.minimize(True)
                    time.sleep(args.settle)
                playback_state = endpoint.state()
                print(f"embedded {scenario} {repetition + 1}/{args.repeat}", flush=True)
                result = measure(
                    directory / f"{scenario}-{repetition + 1}",
                    pids,
                    window,
                    args.seconds,
                    args.interval,
                    presentmon=presentmon,
                    continuous=want_timed,
                    endpoint=endpoint,
                    expect_playing=scenario.startswith("playing"),
                    gpu_enabled=not args.no_gpu,
                )
                result.update(scenario=scenario, repetition=repetition + 1)
                result["playback_state_before_measurement"] = playback_state
                results["scenarios"].append(result)
                write_json(args.out / "report.partial.json", report)
        window.minimize(False)
        if full:
            window.key(27)
            time.sleep(args.settle)
        results["transport"] = audio_commands(endpoint, directory, min(args.repeat, 5))
        if args.input_trials:
            results["input"] = run_input_probe(window, endpoint, directory / "input", args.input_trials)
            meta = window.metadata()
            window.click(40, meta["client"][3] / (meta["dpi"] / 96) - 40)
            time.sleep(args.settle)
            results["input_full"] = run_input_probe(
                window, endpoint, directory / "input-full", args.input_trials, full=True
            )
        else:
            results["input"] = dict(status="unavailable", reason="--input-trials=0")
        results["final_diagnostics"] = endpoint.command("diagnostics")
    finally:
        if app:
            app.close(window.close if window else None)
            results["app_exit"] = app.exit
        if endpoint:
            endpoint.close()
    if "app_exit" in results and (
        results["app_exit"]["code"] != 0 or results["app_exit"]["terminated_by_harness"]
    ):
        raise RuntimeError(f"Owned process did not close cleanly: {results['app_exit']}")


def generate_format_fixtures(directory, seconds=31):
    import wave

    directory = Path(directory)
    directory.mkdir(exist_ok=False)
    fixtures = {}
    for rate in DSP_FORMAT_RATES:
        for channels in (1, 2):
            path = directory / f"format-{rate}-{channels}ch.wav"
            with wave.open(str(path), "wb") as stream:
                stream.setnchannels(channels)
                stream.setsampwidth(2)
                stream.setframerate(rate)
                silence = bytes(rate * channels * 2)
                for _ in range(seconds):
                    stream.writeframesraw(silence)
            fixtures[rate, channels] = path
    return fixtures


def current_stream_generation(playback):
    streaming = playback.get("windowed_streaming") or {}
    return streaming.get("generation", 0)


def run_format_case(endpoint, media_ids, media_id, expected_rate, expected_channels, seconds):
    from metrics import audio_summary, counter_delta

    before = endpoint.command("diagnostics")
    previous_generation = current_stream_generation(before["snapshot"]["playback"])
    endpoint.command(
        "queue",
        {"media_ids": media_ids, "start_media_id": media_id},
    )
    endpoint.command("play")

    deadline = time.monotonic() + 20
    while True:
        start = endpoint.command("diagnostics")
        playback = start["snapshot"]["playback"]
        if (
            current_stream_generation(playback) > previous_generation
            and playback.get("is_playing") is True
            and playback.get("active_stream_matches_current") is True
            and playback.get("active_stream_source_sample_rate") == expected_rate
            and playback.get("active_stream_source_channels") == expected_channels
            and playback.get("current_time_secs", 0) > 0.2
        ):
            break
        if time.monotonic() >= deadline:
            raise TimeoutError("Expected GPUI source format did not become active")
        time.sleep(0.05)

    time.sleep(seconds)
    after = endpoint.command("diagnostics")
    health = audio_summary([start, after])
    startup_dsp = counter_delta(
        [before["snapshot"]["playback"], start["snapshot"]["playback"], after["snapshot"]["playback"]],
        "dsp_stage_error_count",
    )
    startup_callbacks = counter_delta(
        [before["snapshot"]["playback"], start["snapshot"]["playback"], after["snapshot"]["playback"]],
        "output_callback_activity_count",
    )
    passed = (
        health["health"]["status"] == "no_reported_errors"
        and startup_dsp.get("delta") == 0
        and startup_dsp["status"] == "collected"
        and startup_callbacks.get("delta", 0) > 0
        and startup_callbacks["status"] == "collected"
    )
    return {
        "source_rate": expected_rate,
        "source_channels": expected_channels,
        "passed": passed,
        "start": start,
        "after": after,
        "health": health,
        "including_startup_dsp": startup_dsp,
        "including_startup_callbacks": startup_callbacks,
    }


def run_dsp_format_matrix(args, report, binary):
    from capture import sha256, write_json
    from embedded import start_embedded

    matrix_dir = args.out / "dsp-format-matrix"
    matrix_dir.mkdir()
    fixtures = generate_format_fixtures(matrix_dir / "music")
    result = report["dsp_format_matrix"] = {
        "subject": "GPUI whole application with the embedded typed native-probe",
        "fixture_sha256": {path.name: sha256(path) for path in fixtures.values()},
        "runs": [],
        "notes": [
            "Each cold case starts a fresh GPUI process and isolated data profile, then measures initial, changed, and restored source formats.",
            "The subject and collection path differ from the retired audio_server benchmark. Do not compare numeric results across those reports.",
            "Silent generated PCM confirms callback and DSP health, not acoustic output or DAC latency.",
        ],
    }

    for run_spec in format_matrix_runs():
        run_dir = matrix_dir / run_spec["name"]
        run_dir.mkdir()
        run = {"name": run_spec["name"], "steps": [], "fixture_scan": None}
        result["runs"].append(run)
        app, endpoint = None, None
        try:
            app, endpoint = start_embedded(binary, run_dir / "app", no_activate=True)
            import psutil

            run["fixture_scan"] = summarize_scan_task(
                endpoint,
                matrix_dir / "music",
                60,
                process=psutil.Process(app.process.pid),
            )
            if run["fixture_scan"]["status"] != "success":
                raise RuntimeError("DSP fixture scan did not complete successfully")
            catalog = endpoint.command("catalog")
            tracks = {track["file_name"]: track["media_id"] for track in catalog.get("tracks", [])}
            media_ids = list(tracks.values())
            if len(media_ids) != len(fixtures):
                raise RuntimeError("DSP fixture scan produced an unexpected catalog count")

            for index, (rate, channels) in enumerate(run_spec["steps"]):
                file_name = f"format-{rate}-{channels}ch.wav"
                case = run_format_case(
                    endpoint,
                    media_ids,
                    tracks[file_name],
                    rate,
                    channels,
                    args.seconds,
                )
                case["step"] = index
                run["steps"].append(case)
                print(
                    json.dumps(
                        dict(
                            run=run["name"],
                            step=index,
                            passed=case["passed"],
                            source_rate=rate,
                            source_channels=channels,
                        )
                    ),
                    flush=True,
                )
                write_json(args.out / "report.partial.json", report)
        except Exception as error:
            run["error_type"] = type(error).__name__
            run["status"] = "failed"
        finally:
            if app:
                try:
                    app.close(lambda: endpoint.command("quit"))
                except Exception as error:
                    run["app_close_error_type"] = type(error).__name__
                    run["status"] = "failed"
                try:
                    endpoint.close()
                except Exception as error:
                    run["probe_close_error_type"] = type(error).__name__
                    run["status"] = "failed"
                run["app_exit"] = app.exit
            elif endpoint:
                try:
                    endpoint.close()
                except Exception as error:
                    run["probe_close_error_type"] = type(error).__name__
                    run["status"] = "failed"
        run.setdefault(
            "status",
            "completed"
            if len(run["steps"]) == 3 and all(step["passed"] for step in run["steps"])
            else "incomplete",
        )
        write_json(args.out / "report.partial.json", report)

    cases = [case for run in result["runs"] for case in run["steps"]]
    result["case_count"] = len(cases)
    result["passed_case_count"] = sum(case["passed"] for case in cases)
    result["status"] = (
        "completed"
        if len(cases) == 18
        and result["passed_case_count"] == 18
        and all(
            run.get("status") == "completed"
            and run.get("app_exit", {}).get("code") == 0
            and not run.get("app_exit", {}).get("terminated_by_harness")
            for run in result["runs"]
        )
        else "incomplete"
    )


def coverage(report):
    scenarios = [s for group in ("ui", "audio") for s in report.get(group, {}).get("scenarios", [])]
    active = [s for s in scenarios if "playing" in s["scenario"] and s["scenario"] != "playing-minimized"]
    format_matrix = report.get("dsp_format_matrix", {})
    format_runs = format_matrix.get("runs", [])
    format_cases = [case for run in format_runs for case in run.get("steps", [])]
    return dict(
        frames=bool(active) and all(s["frames"].get("status") == "collected" for s in active),
        gpu=bool(scenarios)
        and all(
            "status" not in s["gpu"][key]
            for s in scenarios
            for key in ("engine_utilization_percent", "dedicated_allocation_bytes", "shared_allocation_bytes")
        ),
        input=bool(groups := [report[group] for group in ("ui", "audio") if group in report])
        and all(group.get("input", {}).get("status") == "collected" for group in groups)
        and ("audio" not in report or report["audio"].get("input_full", {}).get("status") == "collected"),
        audio=bool(report.get("audio", {}).get("scenarios"))
        and all(s["audio"].get("status") == "collected" for s in report["audio"]["scenarios"])
        and report["audio"].get("transport", {}).get("status") == "collected",
        dsp_formats=len(format_cases) == 18
        and len(format_runs) == 6
        and all(case.get("passed") is True for case in format_cases)
        and all(
            run.get("status") == "completed"
            and run.get("app_exit", {}).get("code") == 0
            and not run.get("app_exit", {}).get("terminated_by_harness")
            for run in format_runs
        ),
    )


def markdown_report(report):
    lines = [
        "# Native performance run",
        "",
        f"Run status: {report['status']}. Collector coverage: `{report.get('coverage')}`.",
        "",
        "| Scenario | UI CPU (one core %) | UI RSS last (MiB) | Private WS (MiB) | Frame rows | Comparison eligible |",
        "|---|---:|---:|---:|---:|---|",
    ]
    for group in ("ui", "audio"):
        for sample in report.get(group, {}).get("scenarios", []):
            ui = sample["processes"]["ui"]
            rows = sum(c["rows"] for c in sample["frames"].get("swapchains", []))
            lines.append(
                f"| {sample['scenario']} #{sample['repetition']} | {ui['one_core_percent']:.2f} | "
                f"{ui['rss_last_bytes'] / 2**20:.2f} | {ui['working_set_after']['private_working_set_bytes'] / 2**20:.2f} | "
                f"{rows} | {sample['comparison_eligible']} |"
            )
    lines += [
        "",
        "See report.json, each scenario/summary.json, samples.jsonl, audio.jsonl and presents.csv for raw evidence.",
        "",
        "70 MiB remains an RSS target; private WS is not a substitute. Private Bytes is commit, not residency.",
        "CPU busy proxies do not instrument GPUI layout/paint. PresentMon and capture feedback do not measure physical photons.",
        "Unavailable: GPUI layout/paint spans, GPU draw/atlas counters, physical input/DAC latency, callback deadline histogram.",
        "Comparison eligibility only screens sampled build processes/low available RAM; it is not proof of an otherwise idle host.",
        "Short smoke runs validate collection, not performance acceptance or leak freedom.",
    ]
    if report.get("error"):
        lines += ["", "Run error: " + report["error"]]
    for sample in report.get("audio", {}).get("scenarios", []):
        health = sample["audio"].get("health", {})
        lines += [
            "",
            f"Audio health #{sample['repetition']}: {health.get('status', 'unverified')}; "
            f"nonzero error deltas: `{health.get('nonzero_error_deltas', {})}`.",
        ]
    matrix = report.get("dsp_format_matrix")
    if matrix:
        lines += [
            "",
            f"DSP source-format matrix: {matrix.get('passed_case_count', 0)}/{matrix.get('case_count', 0)} cases passed.",
            "The measured subject is the embedded GPUI whole application. Retired audio_server measurements are not numerically comparable.",
        ]
    library_scan = report.get("audio", {}).get("library_scan")
    if library_scan:
        lines += [
            "",
            f"Optional local library scan: {library_scan.get('status')}; "
            f"{library_scan.get('indexed_files')} indexed files in "
            f"{library_scan.get('scan_to_terminal_ms')} ms. Root paths and track metadata are omitted.",
        ]
    return "\n".join(lines) + "\n"


def main():
    args = arguments()
    from capture import sha256, write_json
    from windows import dpi_aware, hardware_metadata

    dpi_aware()
    args.out = args.out.resolve()
    args.out.mkdir(parents=True, exist_ok=False)
    report = dict(
        schema_version=1,
        status="running",
        started_wall_time_ns=time.time_ns(),
        arguments=report_arguments(args),
        platform=platform.platform(),
        python=platform.python_version(),
        logical_cpus=os.cpu_count(),
        hardware=hardware_metadata(),
        dependencies={name: importlib.metadata.version(name) for name in ("Pillow", "psutil", "pywin32")},
        binaries={},
        fixture_sources={},
    )
    code = 1
    try:
        frozen = args.out / "bin"
        frozen.mkdir()
        for key in ("binary", "presentmon"):
            value = getattr(args, key)
            if value:
                record = freeze(value, frozen / (key + ".exe"))
                report["binaries"][key] = record
        sources = args.out / "fixture-source"
        sources.mkdir()
        for path in Path(__file__).parent.iterdir():
            if path.suffix in (".py", ".txt", ".md", ".toml"):
                shutil.copy2(path, sources / path.name)
                report["fixture_sources"][path.name] = sha256(sources / path.name)
        if args.source_manifest:
            shutil.copy2(args.source_manifest, args.out / "build-source-manifest.json")
            report["build_source_manifest_sha256"] = sha256(args.out / "build-source-manifest.json")
        else:
            report["build_source_manifest"] = (
                "not supplied; current working tree is not proof of executable source identity"
            )
        if args.presentmon:
            help_result = subprocess.run(
                [str(frozen / "presentmon.exe"), "--help"],
                capture_output=True,
                timeout=10,
                creationflags=subprocess.CREATE_NO_WINDOW,
            )
            (args.out / "presentmon-help.txt").write_bytes(help_result.stdout + help_result.stderr)
        presentmon = frozen / "presentmon.exe" if args.presentmon else None
        binary = frozen / "binary.exe"
        if args.mode == "audio":
            run_audio(args, report, binary, presentmon)
        else:
            run_dsp_format_matrix(args, report, binary)
        report["coverage"] = coverage(report)
        report["missing_required"] = [key for key in args.require if not report["coverage"][key]]
        health = [s["audio"]["health"]["status"] for s in report.get("audio", {}).get("scenarios", [])]
        matrix_health = [
            case["health"]["health"]["status"]
            for run in report.get("dsp_format_matrix", {}).get("runs", [])
            for case in run.get("steps", [])
        ]
        report["audio_health_gate_failed"] = args.enforce_audio_health and (
            not health
            and not matrix_health
            or any(status != "no_reported_errors" for status in health + matrix_health)
        )
        report["dsp_format_gate_failed"] = args.mode == "dsp-format-matrix" and (
            report.get("dsp_format_matrix", {}).get("status") != "completed"
        )
        report["status"] = (
            "incomplete"
            if report["missing_required"]
            or report["audio_health_gate_failed"]
            or report["dsp_format_gate_failed"]
            else "completed"
        )
        code = (
            3
            if report["audio_health_gate_failed"] or report["dsp_format_gate_failed"]
            else 2
            if report["missing_required"]
            else 0
        )
    except BaseException as error:
        report.update(status="failed", error=f"{type(error).__name__}: {error}")
        (args.out / "exception.txt").write_text(traceback.format_exc(), encoding="utf-8")
        print(report["error"], file=sys.stderr, flush=True)
    finally:
        report["ended_wall_time_ns"] = time.time_ns()
        report["exit_code"] = code
        write_json(args.out / "report.json", report)
        (args.out / "report.md").write_text(markdown_report(report), encoding="utf-8")
    print(
        json.dumps(
            dict(
                output=str(args.out), status=report["status"], coverage=report.get("coverage"), exit_code=code
            )
        ),
        flush=True,
    )
    return code


if __name__ == "__main__":
    sys.exit(main())
