"""Bounded collectors and raw evidence persistence."""

import hashlib
import json
import math
import os
from pathlib import Path
import subprocess
import time
import uuid
from contextlib import ExitStack

from metrics import audio_summary, distribution, parse_presentmon
from windows import GpuCounters, host_load, private_working_set, process_sample


def write_json(path, value):
    Path(path).write_text(json.dumps(value, indent=2, ensure_ascii=False, allow_nan=False), encoding="utf-8")


def sha256(path):
    with open(path, "rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


class PresentMon:
    def __init__(self, binary, pid, directory, seconds):
        self.binary, self.pid, self.directory = binary, pid, Path(directory)
        self.session = "LynePerf-" + uuid.uuid4().hex
        self.process = None
        self.log = None
        self.record = dict(status="unavailable", reason="--presentmon was not supplied")
        if not binary:
            return
        self.log = open(self.directory / "presentmon.log", "wb")
        self.command = [
            str(binary),
            "--process_id",
            str(pid),
            "--session_name",
            self.session,
            "--output_file",
            str(self.directory / "presents.csv"),
            "--qpc_time_ms",
            "--timed",
            str(math.ceil(seconds + 3)),
            "--terminate_after_timed",
            "--terminate_on_proc_exit",
            "--no_console_stats",
            "--no_track_input",
        ]
        self.record = dict(command=self.command, session=self.session, binary_sha256=sha256(binary))
        try:
            self.process = subprocess.Popen(
                self.command, stdout=self.log, stderr=self.log, creationflags=subprocess.CREATE_NO_WINDOW
            )
            time.sleep(1)  # startup outside the measured interval
        except OSError as error:
            self.record.update(status="unavailable", reason=str(error))
            self.log.close()
            self.log = None
        except BaseException:
            self.stop()
            raise

    def finish(self, start_ms, end_ms, refresh_hz, continuous):
        timed_out = False
        try:
            if self.process:
                try:
                    self.process.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    timed_out = True
                    self.stop()
                    self.record.update(
                        status="invalid", reason="PresentMon did not finish its bounded capture"
                    )
                self.record["exit_code"] = self.process.poll()
                if self.process.returncode != 0:
                    self.record.update(status="unavailable", reason="PresentMon failed; see presentmon.log")
                path = self.directory / "presents.csv"
                if path.exists() and self.process.returncode == 0 and not timed_out:
                    parsed = parse_presentmon(path, self.pid, start_ms, end_ms, refresh_hz, continuous)
                    self.record.update(parsed)
                elif "status" not in self.record:
                    self.record.update(status="unavailable", reason="PresentMon produced no CSV")
                if self.log:
                    self.log.flush()
                raw_log = (self.directory / "presentmon.log").read_bytes()
                encoding = "utf-16" if raw_log.startswith((b"\xff\xfe", b"\xfe\xff")) else "utf-8"
                log = raw_log.decode(encoding, errors="replace")
                self.record["log"] = log
                if "access denied" in log.lower():
                    self.record["reason"] = (
                        "ETW access denied: administrator or Performance Log Users membership required"
                    )
                if "events were lost" in log.lower() or "lost events" in log.lower():
                    self.record.update(
                        status="invalid", reason="ETW reports lost events; retain CSV for diagnosis only"
                    )
            return self.record
        finally:
            self.stop()

    def stop(self):
        if self.process and self.process.poll() is None:
            # This UUID is created by this object. Never terminate a global/default session.
            try:
                subprocess.run(
                    [str(self.binary), "--session_name", self.session, "--terminate_existing_session"],
                    stdout=self.log,
                    stderr=self.log,
                    creationflags=subprocess.CREATE_NO_WINDOW,
                    timeout=5,
                    check=False,
                )
                self.process.wait(timeout=5)
            except (OSError, subprocess.TimeoutExpired):
                self.process.terminate()
                self.process.wait(timeout=5)
        if self.log:
            self.log.close()
            self.log = None


def gpu_summary(samples):
    result = {}
    for key in GpuCounters.PATHS:
        names = sorted(
            {name for sample in samples for name in sample.get("gpu", {}).get(key, {}).get("instances", {})}
        )
        result[key] = {
            name: distribution(
                sample.get("gpu", {}).get(key, {}).get("instances", {}).get(name) for sample in samples
            )
            for name in names
        }
        if not names:
            result[key] = dict(
                status="unavailable", reason="no valid target-PID instances; inspect raw samples"
            )
    result["notes"] = [
        "Each engine and adapter instance is separate; summing engine percentages is not whole-GPU utilization",
        "PDH GPU memory counters describe process allocations, not proven physical VRAM residency",
    ]
    return result


def measure(
    directory,
    pids,
    window,
    seconds,
    interval,
    presentmon=None,
    endpoint=None,
    expect_playing=True,
    continuous=False,
    min_available_bytes=2 * 1024**3,
    gpu_enabled=True,
):
    directory = Path(directory)
    directory.mkdir(exist_ok=False)
    samples, diagnostics = [], []
    metadata = window.metadata()
    gpu = None
    gpu_error = "disabled for observer comparison"
    if gpu_enabled:
        try:
            gpu = GpuCounters(pids["ui"])
        except OSError as error:
            gpu_error = str(error)
    with ExitStack() as cleanup:
        if gpu:
            cleanup.callback(gpu.close)
        trace = PresentMon(presentmon, pids["ui"], directory, seconds)
        cleanup.callback(trace.stop)
        before_ws = {role: private_working_set(pid) for role, pid in pids.items()}
        observer_start = process_sample(os.getpid())
        start = time.perf_counter()
        deadline, next_sample, next_diagnostic = start + seconds, start, start
        with (
            open(directory / "samples.jsonl", "w", encoding="utf-8") as raw,
            open(directory / "audio.jsonl", "w", encoding="utf-8") as audio,
        ):
            while True:
                tick = time.perf_counter()
                sample = dict(qpc_seconds=tick, wall_time_ns=time.time_ns(), processes={}, host=host_load())
                sample["window"] = window.metadata()
                for role, pid in pids.items():
                    sample["processes"][role] = {**process_sample(pid), "qpc_seconds": time.perf_counter()}
                sample["gpu"] = gpu.sample() if gpu else dict(status="unavailable", reason=gpu_error)
                # Slow full diagnostics are one-second snapshots, not callback-thread instrumentation.
                if endpoint and (tick >= next_diagnostic or tick >= deadline):
                    request_start = time.perf_counter_ns()
                    try:
                        value = endpoint.request("/diagnostics/runtime")
                    except Exception as error:
                        value = dict(error=str(error))
                    value.update(
                        request_start_qpc_ns=request_start, response_end_qpc_ns=time.perf_counter_ns()
                    )
                    diagnostics.append(value)
                    audio.write(json.dumps(value, allow_nan=False) + "\n")
                    audio.flush()
                    next_diagnostic = tick + 1
                sample["collector_wall_ms"] = (time.perf_counter() - tick) * 1000
                samples.append(sample)
                raw.write(json.dumps(sample, allow_nan=False) + "\n")
                raw.flush()
                if tick >= deadline:
                    break
                next_sample += interval
                time.sleep(max(0, next_sample - time.perf_counter()))
        end = time.perf_counter()
        observer_end = process_sample(os.getpid())
        after_ws = {role: private_working_set(pid) for role, pid in pids.items()}
        frames = trace.finish(start * 1000, end * 1000, metadata["nominal_refresh_hz"], continuous)
    process_results = {}
    for role in pids:
        values = [sample["processes"][role] for sample in samples]
        first, last = values[0], values[-1]
        elapsed = last["qpc_seconds"] - first["qpc_seconds"]
        cpu = last["cpu_seconds"] - first["cpu_seconds"]
        process_results[role] = dict(
            sample_count=len(values),
            seconds=elapsed,
            cpu_seconds=cpu,
            one_core_percent=cpu / elapsed * 100,
            rss_bytes=distribution(v["rss_bytes"] for v in values),
            private_bytes=distribution(v["private_bytes"] for v in values),
            rss_first_bytes=first["rss_bytes"],
            rss_last_bytes=last["rss_bytes"],
            rss_retained_delta_bytes=last["rss_bytes"] - first["rss_bytes"],
            rss_endpoint_slope_bytes_per_second=(last["rss_bytes"] - first["rss_bytes"]) / elapsed,
            working_set_before=before_ws[role],
            working_set_after=after_ws[role],
        )
    aggregate = dict(
        cpu_seconds=sum(p["cpu_seconds"] for p in process_results.values()),
        private_bytes=distribution(
            sum(p["private_bytes"] for p in sample["processes"].values()) for sample in samples
        ),
        private_working_set_before_bytes=sum(p["private_working_set_bytes"] for p in before_ws.values()),
        private_working_set_after_bytes=sum(p["private_working_set_bytes"] for p in after_ws.values()),
        rss_sum_last_bytes=sum(p["rss_last_bytes"] for p in process_results.values()),
        rss_note="sum of per-process RSS can double-count shared pages",
    )
    interference = [
        i
        for i, sample in enumerate(samples)
        if sample["host"]["build_processes"] or sample["host"]["available_bytes"] < min_available_bytes
    ]
    presentation_changes = [
        index
        for index, sample in enumerate(samples)
        if any(
            sample["window"][key] != metadata[key]
            for key in (
                "foreground",
                "minimized",
                "client",
                "window_rect",
                "dpi",
                "nominal_refresh_hz",
                "monitor",
                "cursor",
            )
        )
    ]
    result = dict(
        status="collected",
        start_qpc_seconds=start,
        end_qpc_seconds=end,
        window=metadata,
        processes=process_results,
        aggregate=aggregate,
        frames=frames,
        gpu=gpu_summary(samples),
        audio=audio_summary(diagnostics, expect_playing=expect_playing)
        if endpoint
        else dict(status="not_applicable", reason="synthetic UI clock; no audio"),
        comparison_eligible=not interference and not presentation_changes,
        interference_sample_indices=interference,
        presentation_change_sample_indices=presentation_changes,
        min_available_bytes_rule=min_available_bytes,
        host_sampling_interval_seconds=interval,
        observer=dict(
            collector_wall_ms=distribution(s["collector_wall_ms"] for s in samples),
            sample_start_interval_ms=distribution(
                (b["qpc_seconds"] - a["qpc_seconds"]) * 1000 for a, b in zip(samples, samples[1:])
            ),
            cpu_seconds=observer_end["cpu_seconds"] - observer_start["cpu_seconds"],
            note="observer includes fixture HTTP threads; excludes separate PresentMon process overhead",
        ),
    )
    write_json(directory / "summary.json", result)
    return result
