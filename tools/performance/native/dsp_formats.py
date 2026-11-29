"""Cold-start DSP format regression using owned services and silent local WAVs."""

import argparse
import json
from pathlib import Path
import time
import wave

from capture import sha256, write_json
from fixture import start_audio
from metrics import audio_summary, counter_delta
from run import freeze


RATES = (44100, 48000, 96000)


def measure(endpoint, path, rate, channels, seconds):
    before = endpoint.request("/diagnostics/runtime")
    previous = (before["snapshot"]["playback"]["windowed_streaming"] or {}).get("generation", 0)
    endpoint.request("/domain/playback/load", dict(path=str(path), autoplay=True))
    deadline = time.perf_counter() + 20
    while True:
        start = endpoint.request("/diagnostics/runtime")
        p = start["snapshot"]["playback"]
        if (
            (p["windowed_streaming"] or {}).get("generation", 0) > previous
            and p["is_playing"]
            and p["active_stream_matches_current"]
            and p["sample_rate"] == rate
            and p["channels"] == channels
            and p["current_time_secs"] > 0.2
        ):
            break
        if time.perf_counter() >= deadline:
            raise TimeoutError(f"no matching active playback: {rate} Hz, {channels} channels")
        time.sleep(0.05)
    time.sleep(seconds)
    after = endpoint.request("/diagnostics/runtime")
    health = audio_summary([start, after])
    # Include loading and the very first callbacks: a steady-only sample could
    # miss a startup error that ceased before the observation window.
    total = [snapshot["snapshot"]["playback"] for snapshot in (before, start, after)]
    dsp = counter_delta(total, "dsp_stage_error_count")
    callbacks = counter_delta(total, "output_callback_activity_count")
    passed = (
        health["health"]["status"] == "no_reported_errors"
        and dsp.get("delta") == 0
        and dsp["status"] == "collected"
        and callbacks.get("delta", 0) > 0
        and callbacks["status"] == "collected"
    )
    return dict(
        rate=rate,
        channels=channels,
        passed=passed,
        before_load=before,
        start=start,
        after=after,
        health=health,
        including_startup_dsp=dsp,
        including_startup_callbacks=callbacks,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--seconds", type=float, default=2)
    args = parser.parse_args()
    if not 0.5 <= args.seconds <= 10:
        parser.error("--seconds must be between 0.5 and 10")
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    binary = out / "server.exe"
    report = dict(schema_version=1, binary=freeze(args.server, binary), runs=[], passed=False)
    sources = out / "runner-source"
    sources.mkdir()
    report["runner_sources"] = {}
    for source in Path(__file__).parent.glob("*.py"):
        copied = sources / source.name
        copied.write_bytes(source.read_bytes())
        report["runner_sources"][source.name] = sha256(copied)
    report["note"] = "Real callback health only; silent PCM, no acoustic or DAC-latency proof."
    try:
        fixtures = {}
        for rate in RATES:
            for channels in (1, 2):
                path = out / f"silence-{rate}-{channels}ch.wav"
                with wave.open(str(path), "wb") as stream:
                    stream.setnchannels(channels)
                    stream.setsampwidth(2)
                    stream.setframerate(rate)
                    for _ in range(30):
                        stream.writeframesraw(bytes(rate * channels * 2))
                fixtures[rate, channels] = path
        for rate_index, first_rate in enumerate(RATES):
            for first_channels in (1, 2):
                name = f"cold-{first_rate}-{first_channels}ch"
                run = dict(name=name, cases=[])
                report["runs"].append(run)
                child, endpoint = start_audio(binary, out / name)
                try:
                    # Every source format starts cold, changes both dimensions,
                    # and returns to its initial format on a warm service.
                    formats = (
                        (first_rate, first_channels),
                        (RATES[(rate_index + 1) % len(RATES)], 3 - first_channels),
                        (first_rate, first_channels),
                    )
                    for step, (rate, channels) in enumerate(formats):
                        result = measure(endpoint, fixtures[rate, channels], rate, channels, args.seconds)
                        result["step"] = step
                        run["cases"].append(result)
                        print(
                            json.dumps(
                                dict(
                                    run=name,
                                    step=step,
                                    passed=result["passed"],
                                    dsp=result["including_startup_dsp"],
                                    callbacks=result["including_startup_callbacks"],
                                )
                            ),
                            flush=True,
                        )
                finally:
                    child.close(lambda: endpoint.request("/shutdown", {}))
                    run["exit"] = child.exit
                    write_json(out / "report.json", report)
        cases = [case for run in report["runs"] for case in run["cases"]]
        report["passed"] = (
            len(cases) == 18
            and all(case["passed"] for case in cases)
            and all(
                run["exit"]["code"] == 0 and not run["exit"]["terminated_by_harness"]
                for run in report["runs"]
            )
        )
        report["case_count"] = len(cases)
        return 0 if report["passed"] else 3
    except Exception as error:
        report["error"] = f"{type(error).__name__}: {error}"
        return 2
    finally:
        write_json(out / "report.json", report)


if __name__ == "__main__":
    raise SystemExit(main())
