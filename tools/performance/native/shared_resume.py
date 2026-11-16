"""Own and time-bound the headless shared_resume_probe process; never activate a UI."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import time

from capture import sha256, write_json


def supervise(command, directory, run, limits):
    """Return only after the owned process exits or is reaped after a deadline."""
    started = time.monotonic()
    phase, phase_start = "startup", started
    timed_out = None
    child = None
    with (directory / "process.log").open("wb") as output:
        try:
            child = subprocess.Popen(command, cwd=directory, stdin=subprocess.DEVNULL,
                                     stdout=output, stderr=subprocess.STDOUT,
                                     creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            while child.poll() is None:
                now = time.monotonic()
                observed = ("shutdown" if (run / "run-result.json").is_file()
                            else "measurement" if (run / "started.json").is_file()
                            else "startup")
                if observed != phase:
                    phase, phase_start = observed, now
                if now - phase_start > limits[phase]:
                    timed_out = phase
                    write_json(directory / "timeout.json", dict(phase=phase, limit_seconds=limits[phase],
                               elapsed_seconds=now-started, pid=child.pid, normal_shutdown=False))
                    break
                time.sleep(.05)
        finally:
            if child is not None and child.poll() is None:
                child.kill()
                child.wait(timeout=10)
    return dict(exit_code=child.returncode, timed_out_phase=timed_out,
                elapsed_seconds=time.monotonic()-started)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("binary", "audio", "out"):
        parser.add_argument("--" + flag, type=Path, required=True)
    parser.add_argument("--source-commit", required=True, help="production source commit; probe source is embedded and hashed")
    parser.add_argument("--window-mib", type=int, choices=(64, 128), required=True)
    parser.add_argument("--cycles", type=int, default=200)
    parser.add_argument("--hold-ms", type=int, default=100)
    parser.add_argument("--paused-seek", action="store_true")
    args = parser.parse_args()
    if not 1 <= args.cycles <= 1000 or not 1 <= args.hold_ms <= 30000:
        parser.error("cycles 1..1000 and hold-ms 1..30000 required")
    if not re.fullmatch(r"[0-9a-f]{40}", args.source_commit):
        parser.error("source-commit must be the full production Git commit")
    for name in ("binary", "audio"):
        value = getattr(args, name).resolve()
        if not value.is_file():
            parser.error(f"{name} is not a regular file")
        setattr(args, name, value)
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    binary_dir = out / "bin"
    binary_dir.mkdir()
    frozen = binary_dir / args.binary.name
    before = sha256(args.binary)
    shutil.copy2(args.binary, frozen)
    if before != sha256(frozen) or before != sha256(args.binary):
        raise RuntimeError("Executable changed while freezing")
    dlls = {}
    for dll in args.binary.parent.glob("*.dll"):
        shutil.copy2(dll, binary_dir / dll.name)
        dlls[dll.name] = sha256(binary_dir / dll.name)
    run = out / "run"
    command = [str(frozen), str(run), str(args.audio), str(args.window_mib), str(args.cycles), str(args.hold_ms)]
    if args.paused_seek:
        command.append("--paused-seek")
    limits = dict(startup=30, shutdown=30,
                  measurement=30 + args.cycles * (args.hold_ms/1000 + 16 + (10 if args.paused_seek else 0)))
    report = dict(status="running", source_commit=args.source_commit, binary_sha256=before,
                  audio_sha256=sha256(args.audio), runtime_dlls=dlls, command=command, limits=limits)
    shutil.copy2(__file__, out / "collector.py")
    write_json(out / "collector.json", report)
    try:
        report.update(supervise(command, out, run, limits))
        result = json.loads((run / "result.json").read_text(encoding="utf-8")) if (run / "result.json").is_file() else None
        report["probe_result"] = result
        report["identity_unchanged"] = before == sha256(frozen) and report["audio_sha256"] == sha256(args.audio)
        report["status"] = ("scoped_pass" if report["exit_code"] == 0
                            and report["timed_out_phase"] is None and report["identity_unchanged"]
                            and result and result["status"] == "scoped_pass"
                            and result["completed_cycles"] == args.cycles else "failed")
    except BaseException as error:
        report.update(status="failed", collector_error=repr(error))
        raise
    finally:
        write_json(out / "collector.json", report)
    print(json.dumps(report, ensure_ascii=False), flush=True)
    return 0 if report["status"] == "scoped_pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
