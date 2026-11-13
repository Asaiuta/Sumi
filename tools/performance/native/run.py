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


def positive(value):
    parsed = float(value)
    if not math.isfinite(parsed) or parsed <= 0:
        raise argparse.ArgumentTypeError("must be finite and greater than zero")
    return parsed


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--architecture", choices=("sidecar", "embedded"), default="embedded")
    parser.add_argument("--mode", choices=("ui", "audio", "all"), default="audio")
    parser.add_argument("--binary", type=Path, required=True, help="native GPUI exe; copied before execution")
    parser.add_argument("--server", type=Path, help="audio_server.exe, required for audio/all")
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
        "--soak-seconds", type=float, default=0, help="additional uninterrupted timed-lyric UI interval"
    )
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
        choices=("frames", "gpu", "input", "audio"),
        default=[],
        help="exit 2 when any required collector lacks valid evidence",
    )
    args = parser.parse_args()
    if args.architecture == "embedded" and args.mode != "audio":
        parser.error("embedded measures real audio; synthetic ui/all are frozen-sidecar tooling only")
    if args.architecture == "embedded" and args.server:
        parser.error("--server is only valid for --architecture sidecar")
    if args.architecture == "sidecar" and args.mode in ("audio", "all") and not args.server:
        parser.error("--server is required in audio/all mode")
    if args.enforce_audio_health and args.mode == "ui":
        parser.error("--enforce-audio-health requires audio or all mode")
    if args.repeat < 1 or args.input_trials < 0 or args.interval < 0.1:
        parser.error("repeat >= 1, input-trials >= 0 and interval >= 0.1 are required")
    if not math.isfinite(args.soak_seconds) or args.soak_seconds < 0:
        parser.error("soak-seconds must be finite and nonnegative")
    if args.mode == "audio" and args.soak_seconds:
        parser.error("audio soak uses --seconds with --scenarios playing-timed-full")
    for key in ("binary", "server", "presentmon", "source_manifest"):
        value = getattr(args, key)
        if value and not value.is_file():
            parser.error(f"{key} is not a file: {value}")
    if os.name != "nt":
        parser.error("native collection requires 64-bit Windows; metric tests are portable")
    return args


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
            response = endpoint.request("/domain/playback/" + action, payload)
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


def run_ui(args, report, binary, presentmon):
    from capture import measure, write_json
    from fixture import UiFixture, start_app
    from input_probe import run_input_probe
    from windows import NativeWindow

    directory = args.out / "ui"
    directory.mkdir()
    fixture, app, window = UiFixture(), None, None
    results = report["ui"] = dict(workload="synthetic UI clock; no audio output", scenarios=[])
    try:
        app = start_app(binary, directory / "app", fixture.endpoint)
        window = NativeWindow(app.process)
        time.sleep(args.settle)
        full = False
        for scenario in args.scenarios:
            want_full = scenario.endswith("full")
            window.minimize(False)
            fixture.change(
                track=100 if scenario == "playing-timed-full" else 0, playing=scenario.startswith("playing")
            )
            if full != want_full:
                if want_full:
                    meta = window.metadata()
                    window.click(40, meta["client"][3] / (meta["dpi"] / 96) - 40)
                else:
                    window.key(27)
                full = want_full
            time.sleep(args.settle)
            image, _, _ = window.capture()
            image.save(directory / f"{scenario}.png")
            if scenario == "playing-minimized":
                window.minimize(True)
                time.sleep(args.settle)
            for repetition in range(args.repeat):
                print(f"UI {scenario} {repetition + 1}/{args.repeat}", flush=True)
                result = measure(
                    directory / f"{scenario}-{repetition + 1}",
                    {"ui": app.process.pid},
                    window,
                    args.seconds,
                    args.interval,
                    presentmon=presentmon,
                    continuous=scenario == "playing-timed-full",
                    gpu_enabled=not args.no_gpu,
                )
                result.update(scenario=scenario, repetition=repetition + 1)
                results["scenarios"].append(result)
                write_json(args.out / "report.partial.json", report)
        window.minimize(False)
        if args.soak_seconds:
            fixture.change(track=100, playing=True)
            if not full:
                meta = window.metadata()
                window.click(40, meta["client"][3] / (meta["dpi"] / 96) - 40)
                full = True
            time.sleep(args.settle)
            print(f"UI uninterrupted soak {args.soak_seconds}s", flush=True)
            result = measure(
                directory / "soak",
                {"ui": app.process.pid},
                window,
                args.soak_seconds,
                args.interval,
                presentmon=presentmon,
                continuous=True,
                gpu_enabled=not args.no_gpu,
            )
            result.update(scenario="playing-timed-soak", repetition=1)
            results["scenarios"].append(result)
        if args.input_trials:
            if full:
                window.key(27)
            fixture.change(track=0, playing=False)
            time.sleep(args.settle)
            print(f"Input feedback {args.input_trials} trials", flush=True)
            results["input"] = run_input_probe(
                window, fixture.endpoint, directory / "input", args.input_trials
            )
        else:
            results["input"] = dict(status="unavailable", reason="--input-trials=0")
    finally:
        if app:
            app.close(window.close if window else None)
            results["app_exit"] = app.exit
        fixture.close()
        results["requests"] = dict(fixture.requests)
    if app.exit["code"] != 0 or app.exit["terminated_by_harness"]:
        raise RuntimeError(f"Native UI did not close cleanly: {app.exit}")


def run_audio(args, report, binary, server, presentmon):
    from capture import measure, sha256, write_json
    from embedded import start_embedded
    from fixture import generate_audio_workload, start_app, start_audio
    from input_probe import run_input_probe
    from windows import NativeWindow

    directory = args.out / "audio"
    directory.mkdir()
    results = report["audio"] = dict(
        workload="real 48kHz mono PCM16; two tracks with plain LRC and 1000-line word-timed YRC",
        architecture=args.architecture,
        scenarios=[],
    )
    service, app, window, endpoint = None, None, None, None
    try:
        if args.architecture == "embedded":
            app, endpoint = start_embedded(binary, directory / "app")
        else:
            service, endpoint = start_audio(server, directory / "service")
            app = start_app(binary, directory / "app", endpoint)
        window = NativeWindow(app.process)
        plain, timed = generate_audio_workload(
            directory / "music", max(180, math.ceil(max(args.seconds, args.soak_seconds) + 60))
        )
        results["fixture_sha256"] = {p.name: sha256(p) for p in plain.parent.iterdir()}
        if args.architecture == "embedded":
            import psutil

            process = psutil.Process(app.process.pid)
            children = [child.pid for child in process.children(recursive=True)]
            listeners = [
                str(conn.laddr) for conn in process.net_connections(kind="inet") if conn.status == "LISTEN"
            ]
            results["embedded_process_check"] = dict(children=children, listeners=listeners)
            if children or listeners:
                raise RuntimeError("Embedded desktop unexpectedly owns children or listeners")
        scan = endpoint.request("/domain/library/scan", {"path": str(plain.parent)})
        results["scan"] = scan
        deadline = time.perf_counter() + 30
        while True:
            library = endpoint.request("/domain/library/track_summaries")
            if len(library.get("tracks", [])) == 2:
                break
            if time.perf_counter() >= deadline:
                raise TimeoutError("local silent WAV scan did not produce two tracks")
            time.sleep(0.1)
        tracks = {track["file_name"]: track["media_id"] for track in library["tracks"]}
        # The frozen desktop predates catalog revision notifications. Exercise
        # its real refresh action in both architectures so visible rows match.
        window.click(399, 142)
        time.sleep(args.settle)
        window.capture()[0].save(directory / "catalog-ready.png")
        pids = {"ui": app.process.pid}
        if service:
            pids["audio_service"] = service.process.pid
            import psutil

            for role, pid in list(pids.items()):
                for index, child in enumerate(psutil.Process(pid).children(recursive=True)):
                    pids[f"{role}_child_{index}"] = child.pid
        results["accounted_pids"] = pids
        full = False
        for scenario in args.scenarios:
            window.minimize(False)
            want_timed = scenario == "playing-timed-full"
            media_id = tracks[timed.name if want_timed else plain.name]
            endpoint.request(
                "/domain/library/queue_from_media_ids",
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
            lyrics = endpoint.request("/domain/current_lyrics", {"songId": None, "lyricDirs": []})["lyrics"]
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
                endpoint.request("/domain/playback/pause", {})
                endpoint.request("/domain/playback/seek", {"position": 0.0})
                if scenario.startswith("playing"):
                    endpoint.request("/domain/playback/play", {})
                time.sleep(args.settle)
                window.capture()[0].save(directory / f"{scenario}-{repetition + 1}.png")
                if scenario == "playing-minimized":
                    window.minimize(True)
                    time.sleep(args.settle)
                playback_state = endpoint.state()
                print(f"{args.architecture} {scenario} {repetition + 1}/{args.repeat}", flush=True)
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
        results["final_diagnostics"] = endpoint.request("/diagnostics/runtime")
    finally:
        if app:
            app.close(window.close if window else None)
            results["app_exit"] = app.exit
        if args.architecture == "embedded" and endpoint:
            endpoint.close()
        if service:
            service.close(lambda: endpoint.request("/shutdown", {}))
            results["service_exit"] = service.exit
    for key in ("app_exit", "service_exit"):
        if key in results and (results[key]["code"] != 0 or results[key]["terminated_by_harness"]):
            raise RuntimeError(f"Owned process did not close cleanly: {results[key]}")


def coverage(report):
    scenarios = [s for group in ("ui", "audio") for s in report.get(group, {}).get("scenarios", [])]
    active = [s for s in scenarios if "playing" in s["scenario"] and s["scenario"] != "playing-minimized"]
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
        arguments={
            key: str(value) if isinstance(value, Path) else value for key, value in vars(args).items()
        },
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
        for key in ("binary", "server", "presentmon"):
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
        if args.mode in ("ui", "all"):
            run_ui(args, report, binary, presentmon)
        if args.mode in ("audio", "all"):
            run_audio(args, report, binary, frozen / "server.exe", presentmon)
        for group in ("ui", "audio"):
            if group in report:
                app_exit = report[group]["app_exit"]
                if app_exit["code"] != 0 or app_exit["terminated_by_harness"]:
                    raise RuntimeError(f"{group}: native UI did not exit gracefully: {app_exit}")
        report["coverage"] = coverage(report)
        report["missing_required"] = [key for key in args.require if not report["coverage"][key]]
        health = [s["audio"]["health"]["status"] for s in report.get("audio", {}).get("scenarios", [])]
        report["audio_health_gate_failed"] = args.enforce_audio_health and (
            not health or any(status != "no_reported_errors" for status in health)
        )
        report["status"] = (
            "incomplete" if report["missing_required"] or report["audio_health_gate_failed"] else "completed"
        )
        code = 3 if report["audio_health_gate_failed"] else 2 if report["missing_required"] else 0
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
